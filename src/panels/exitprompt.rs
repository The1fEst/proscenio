use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;

use crate::core::i18n::{tr, trn};
use crate::platform::system::appicon;
use crate::services::hyprland::hyprstate::HyprState;
use crate::services::session::blockers::{App, Inhibitor};
use crate::services::session::exits::{Exit, ExitCoordinator, Prompt};
use crate::ui::theme::{SharedTheme, pixel_size};
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::ripple::Look;
use crate::ui::widgets::layout::linkrow::{build_group, build_link_row};
use crate::ui::widgets::overlay::windowdialog::{
    self, PADDING, action_button, create_paragraph, spacer,
};

const NAMESPACE: &str = "proscenio:exitPrompt";
const WIDTH: i32 = 440;
const TOP_MARGIN: i32 = 64;
const LIST_MAX_HEIGHT: i32 = 420;
const SPACING: i32 = 12;
const ICON_SIZE: i32 = 32;

struct Surface {
    window: gtk4::ApplicationWindow,
    body: gtk4::Box,
    details: RefCell<Vec<gtk4::Label>>,
    shown_prompt: RefCell<Option<Prompt>>,
}

pub struct ExitPromptWindow {
    app: gtk4::Application,
    theme: SharedTheme,
    exits: Rc<ExitCoordinator>,
    hypr: HyprState,
    surface: RefCell<Option<Surface>>,
}

impl ExitPromptWindow {
    pub fn new(
        app: &gtk4::Application,
        theme: &SharedTheme,
        exits: &Rc<ExitCoordinator>,
        hypr: &HyprState,
    ) -> Rc<Self> {
        let prompt = Rc::new(ExitPromptWindow {
            app: app.clone(),
            theme: theme.clone(),
            exits: exits.clone(),
            hypr: hypr.clone(),
            surface: RefCell::new(None),
        });
        exits
            .subscribe({
                let prompt = Rc::downgrade(&prompt);
                move || {
                    if let Some(prompt) = prompt.upgrade() {
                        prompt.sync();
                    }
                }
            })
            .detach();
        if let Some(display) = gdk::Display::default() {
            display.monitors().connect_items_changed({
                let prompt = Rc::downgrade(&prompt);
                move |_, _, _, _| {
                    if let Some(prompt) = prompt.upgrade() {
                        prompt.reopen();
                    }
                }
            });
        }
        prompt
    }

    fn sync(self: &Rc<Self>) {
        let Some(prompt) = self.exits.prompt() else {
            self.close();
            return;
        };
        if self.surface.borrow().is_none() {
            self.open();
        }
        let surface = self.surface.borrow();
        let Some(surface) = surface.as_ref() else {
            return;
        };
        let is_same_layout = surface
            .shown_prompt
            .borrow()
            .as_ref()
            .is_some_and(|shown_prompt| has_same_layout(shown_prompt, &prompt));
        if is_same_layout {
            for (detail, app) in surface.details.borrow().iter().zip(&prompt.blockers.apps) {
                set_detail(detail, &build_detail(app));
            }
        } else {
            self.fill(surface, &prompt);
        }
        surface.shown_prompt.replace(Some(prompt));
    }

    fn reopen(self: &Rc<Self>) {
        if self.surface.borrow().is_none() {
            return;
        }
        self.close();
        self.sync();
    }

    fn close(&self) {
        if let Some(surface) = self.surface.take() {
            surface.window.destroy();
        }
    }

    fn open(self: &Rc<Self>) {
        let Some(display) = gdk::Display::default() else {
            self.exits.cancel();
            return;
        };
        let focused_connector = self.hypr.snapshot().monitors.as_ref().and_then(|monitors| {
            monitors
                .iter()
                .find(|monitor| monitor.get("focused").and_then(Value::as_bool) == Some(true))
                .and_then(|monitor| monitor.get("name")?.as_str().map(str::to_owned))
        });
        let monitors: Vec<gdk::Monitor> = display
            .monitors()
            .iter::<gdk::Monitor>()
            .flatten()
            .collect();
        let Some(monitor) = monitors
            .iter()
            .find(|monitor| monitor.connector().map(String::from) == focused_connector)
            .or(monitors.first())
        else {
            self.exits.cancel();
            return;
        };
        let body = gtk4::Box::new(gtk4::Orientation::Vertical, SPACING);
        let padding = PADDING as i32;
        body.set_margin_top(padding);
        body.set_margin_bottom(padding);
        body.set_margin_start(padding);
        body.set_margin_end(padding);
        let card = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        card.add_css_class("search-panel");
        card.set_size_request(WIDTH, -1);
        card.append(&body);
        let window = gtk4::ApplicationWindow::builder()
            .application(&self.app)
            .child(&card)
            .build();
        window.init_layer_shell();
        window.set_namespace(Some(NAMESPACE));
        window.set_monitor(Some(monitor));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Top, true);
        window.set_exclusive_zone(-1);
        window.set_margin(Edge::Top, TOP_MARGIN);
        window.set_keyboard_mode(KeyboardMode::OnDemand);
        let key_controller = gtk4::EventControllerKey::new();
        key_controller.set_propagation_phase(gtk4::PropagationPhase::Capture);
        key_controller.connect_key_pressed({
            let exits = self.exits.clone();
            move |_, key, _, _| {
                if key != gdk::Key::Escape {
                    return glib::Propagation::Proceed;
                }
                exits.cancel();
                glib::Propagation::Stop
            }
        });
        window.add_controller(key_controller);
        window.present();
        self.surface.replace(Some(Surface {
            window,
            body,
            details: RefCell::new(Vec::new()),
            shown_prompt: RefCell::new(None),
        }));
    }

    fn fill(&self, surface: &Surface, prompt: &Prompt) {
        while let Some(child) = surface.body.first_child() {
            surface.body.remove(&child);
        }
        surface
            .body
            .append(&windowdialog::title(&choose_heading(prompt.exit)));
        let next_line = create_paragraph(&choose_next_line(prompt.exit), "colOnSurfaceVariant");
        next_line.set_halign(gtk4::Align::Fill);
        surface.body.append(&next_line);

        let list = build_group();
        let mut details = Vec::new();
        for app in &prompt.blockers.apps {
            let (button, detail) = self.build_app_row(app);
            list.append(&button);
            details.push(detail);
        }
        for inhibitor in &prompt.blockers.inhibitors {
            list.append(&build_inhibitor_row(&self.theme, inhibitor));
        }
        let scroll = gtk4::ScrolledWindow::new();
        scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        scroll.set_propagate_natural_height(true);
        scroll.set_max_content_height(LIST_MAX_HEIGHT);
        scroll.set_child(Some(&list));
        surface.body.append(&scroll);
        surface.details.replace(details);

        let (buttons, _) = windowdialog::button_row();
        let cancel_button = windowdialog::button(&self.theme, &tr("Cancel"));
        let force_button = action_button(
            &self.theme,
            &choose_force_label(prompt.exit),
            Look {
                background: |theme| theme.colors.col_primary,
                hover: |theme| theme.colors.col_primary_hover,
                ripple: |theme| theme.colors.col_primary_active,
                ..Look::default()
            },
            "colOnPrimary",
        );
        buttons.append(&spacer());
        buttons.append(&cancel_button);
        buttons.append(&force_button);
        cancel_button.connect_clicked({
            let exits = self.exits.clone();
            move |_| exits.cancel()
        });
        force_button.connect_clicked({
            let exits = self.exits.clone();
            move |_| exits.force()
        });
        surface.body.append(&buttons);
        surface.window.set_default_size(-1, -1);
    }

    fn build_app_row(&self, app: &App) -> (gtk4::Widget, gtk4::Label) {
        let icon = build_app_icon(&app.class);
        let detail_text = build_detail(app);
        let (button, detail) = build_link_row(
            &self.theme,
            Some(&icon),
            &build_name(app),
            &detail_text,
            true,
        );
        detail.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
        if let Some(window) = app.newest_window() {
            button.connect_clicked({
                let exits = self.exits.clone();
                let address = window.address.clone();
                move |_| exits.focus(address.clone())
            });
        }
        (button.upcast(), detail)
    }
}

fn set_detail(detail: &gtk4::Label, text: &str) {
    detail.set_text(text);
    detail.set_visible(!text.is_empty());
}

fn build_inhibitor_row(theme: &SharedTheme, inhibitor: &Inhibitor) -> gtk4::Widget {
    let symbol = text::symbol("shield", pixel_size::LARGER as f64);
    text::set_color(&symbol, "colOnSecondaryContainer");
    symbol.set_size_request(ICON_SIZE, -1);
    let (button, _) = build_link_row(theme, Some(&symbol), &inhibitor.who, &inhibitor.why, false);
    button.set_can_target(false);
    button.upcast()
}

fn build_name(app: &App) -> String {
    match app.class.as_str() {
        "" => app
            .windows
            .iter()
            .map(|window| window.title.as_str())
            .find(|title| !title.is_empty())
            .unwrap_or_default()
            .to_owned(),
        class => appicon::display_name(class),
    }
}

fn build_detail(app: &App) -> String {
    let Some(first_window) = app.windows.first().filter(|_| !app.class.is_empty()) else {
        return String::new();
    };
    let other_count = app.windows.len() - 1;
    if first_window.title.is_empty() || other_count == 0 {
        return first_window.title.clone();
    }
    let others = trn(
        "and %1 more window",
        "and %1 more windows",
        other_count as u64,
    );
    format!("{} {others}", first_window.title)
}

fn has_same_layout(shown_prompt: &Prompt, next: &Prompt) -> bool {
    let addresses = |app: &App| -> Vec<String> {
        app.windows
            .iter()
            .map(|window| window.address.clone())
            .collect()
    };
    shown_prompt.exit == next.exit
        && shown_prompt.blockers.inhibitors == next.blockers.inhibitors
        && shown_prompt.blockers.apps.len() == next.blockers.apps.len()
        && shown_prompt
            .blockers
            .apps
            .iter()
            .zip(&next.blockers.apps)
            .all(|(old, new)| {
                old.class == new.class
                    && addresses(old) == addresses(new)
                    && build_name(old) == build_name(new)
            })
}

fn build_app_icon(class: &str) -> gtk4::Image {
    let image = gtk4::Image::new();
    image.set_pixel_size(ICON_SIZE);
    image.set_valign(gtk4::Align::Center);
    if let Some(display) = gdk::Display::default() {
        let icons = gtk4::IconTheme::for_display(&display);
        image.set_paintable(Some(&appicon::load_icon(
            &icons,
            &appicon::guess(&icons, class),
            "application-x-executable",
            ICON_SIZE,
            image.scale_factor().max(1),
        )));
    }
    image
}

fn choose_heading(exit: Exit) -> String {
    match exit {
        Exit::Logout => tr("Programs are keeping you from logging out"),
        Exit::Poweroff => tr("Programs are keeping you from shutting down"),
        Exit::Reboot | Exit::RebootToFirmware | Exit::RebootInto(_) => {
            tr("Programs are keeping you from restarting")
        }
    }
}

fn choose_next_line(exit: Exit) -> String {
    match exit {
        Exit::Logout => tr("You will be logged out once they close."),
        Exit::Poweroff => tr("The computer will shut down by itself once they close."),
        Exit::Reboot | Exit::RebootToFirmware | Exit::RebootInto(_) => {
            tr("The computer will restart by itself once they close.")
        }
    }
}

fn choose_force_label(exit: Exit) -> String {
    match exit {
        Exit::Logout => tr("Log out anyway"),
        Exit::Poweroff => tr("Shut down anyway"),
        Exit::Reboot | Exit::RebootToFirmware | Exit::RebootInto(_) => tr("Restart anyway"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session::blockers::{BlockerList, OpenWindow};

    fn make_prompt(exit: Exit, windows: &[(&str, &str)]) -> Prompt {
        Prompt {
            exit,
            blockers: BlockerList {
                apps: vec![App {
                    class: "kate".to_owned(),
                    windows: windows
                        .iter()
                        .map(|(address, title)| OpenWindow {
                            address: (*address).to_owned(),
                            pid: 10,
                            class: "kate".to_owned(),
                            title: (*title).to_owned(),
                        })
                        .collect(),
                }],
                inhibitors: Vec::new(),
            },
        }
    }

    #[test]
    fn a_new_title_changes_the_rows_in_place_but_a_new_window_rebuilds_them() {
        let shown_prompt = make_prompt(Exit::Poweroff, &[("0x1", "a.txt")]);
        for (next, expected) in [
            (make_prompt(Exit::Poweroff, &[("0x1", "a.txt *")]), true),
            (make_prompt(Exit::Poweroff, &[("0x1", "")]), true),
            (
                make_prompt(Exit::Poweroff, &[("0x1", "a.txt"), ("0x2", "Save?")]),
                false,
            ),
            (make_prompt(Exit::Poweroff, &[("0x2", "a.txt")]), false),
            (make_prompt(Exit::Reboot, &[("0x1", "a.txt")]), false),
        ] {
            assert_eq!(has_same_layout(&shown_prompt, &next), expected, "{next:?}");
        }
    }

    #[test]
    fn a_row_shows_the_first_title_and_counts_the_other_windows() {
        crate::core::i18n::use_language("en_US");
        for (windows, expected) in [
            (vec![("0x1", "a")], "a"),
            (vec![("0x1", "a"), ("0x2", "Save?")], "a and 1 more window"),
            (
                vec![("0x1", "a"), ("0x2", ""), ("0x3", "c")],
                "a and 2 more windows",
            ),
            (vec![("0x1", ""), ("0x2", "Save?")], ""),
        ] {
            let prompt = make_prompt(Exit::Poweroff, &windows);
            assert_eq!(build_detail(&prompt.blockers.apps[0]), expected);
        }
    }

    #[test]
    fn an_app_without_a_class_is_named_by_its_first_title_and_has_no_detail() {
        let app = App {
            class: String::new(),
            windows: ["", "untitled", "notes"]
                .iter()
                .map(|title| OpenWindow {
                    address: (*title).to_owned(),
                    pid: -1,
                    class: String::new(),
                    title: (*title).to_owned(),
                })
                .collect(),
        };
        assert_eq!(
            (build_name(&app), build_detail(&app)),
            ("untitled".to_owned(), String::new())
        );
    }
}
