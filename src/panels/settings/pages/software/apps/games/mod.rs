pub mod classlist;
pub mod osdindicators;

use gtk4::prelude::*;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

use crate::core::config::{self, CLOSE_SHORTCUT_KEPT_CLASSES};
use crate::core::i18n::{tr, trf};
use crate::panels::settings::content::{Context, Page};
use crate::panels::settings::pages::desktop::appearance::bar::add_privacy_dots_choice;
use crate::panels::settings::pages::software::notifications::monitors;
use crate::platform::hyprland::gamerules::{self, DisplayChoice, Settings};
use crate::platform::hyprland::hypr;
use crate::ui::widgets::input::controls::{ComboBox, ConfigSwitch};
use crate::ui::widgets::input::ripple::RippleButton;

const DISABLED_OPACITY: f64 = 0.4;

#[derive(Clone, Copy)]
pub enum ClassList {
    Games,
    Excluded,
    CloseShortcutKept,
}

impl ClassList {
    fn read(self) -> Vec<String> {
        match self {
            ClassList::Games => gamerules::read().game_classes,
            ClassList::Excluded => gamerules::read().excluded_classes,
            ClassList::CloseShortcutKept => config::current().close_shortcut_kept_classes.clone(),
        }
    }

    fn is_game_rule(self) -> bool {
        !matches!(self, ClassList::CloseShortcutKept)
    }

    fn tip(self) -> String {
        match self {
            ClassList::Games | ClassList::Excluded => tr(
                "The application is matched by its window class, which is what hyprctl clients calls class",
            ),
            ClassList::CloseShortcutKept => tr(
                "Only the close shortcut skips these. The dock, the overview and the title bar still close them",
            ),
        }
    }
}

#[derive(Default)]
struct Editor {
    listeners: RefCell<Vec<Box<dyn Fn()>>>,
}

impl Editor {
    fn change(&self, edit: impl FnOnce(&mut Settings)) {
        let previous_display = gamerules::read().display;
        if gamerules::update(edit).is_ok_and(|is_changed| is_changed) {
            hypr::request("reload");
            if gamerules::read().display != previous_display {
                gamerules::move_workspace_to_display();
            }
        }
        self.notify();
    }

    fn change_classes(&self, list: ClassList, edit: impl FnOnce(&mut Vec<String>)) {
        match list {
            ClassList::Games => self.change(|settings| edit(&mut settings.game_classes)),
            ClassList::Excluded => self.change(|settings| edit(&mut settings.excluded_classes)),
            ClassList::CloseShortcutKept => {
                let mut classes = list.read();
                edit(&mut classes);
                config::store_value(CLOSE_SHORTCUT_KEPT_CLASSES, Value::from(classes));
                self.notify();
            }
        }
    }

    fn notify(&self) {
        for listener in self.listeners.borrow().iter() {
            listener();
        }
    }

    fn connect_changed(&self, listener: impl Fn() + 'static) {
        self.listeners.borrow_mut().push(Box::new(listener));
    }
}

struct Rows {
    enabled_switch: Rc<ConfigSwitch>,
    workspace_switch: Rc<ConfigSwitch>,
    silent_switch: Rc<ConfigSwitch>,
    monitor_combo: Rc<ComboBox>,
    display_choices: RefCell<Vec<DisplayChoice>>,
    content_switch: Rc<ConfigSwitch>,
    bar_switch: Rc<ConfigSwitch>,
    hide_osd_switch: Rc<ConfigSwitch>,
    osd_indicators_button: RippleButton,
    hide_notifications_switch: Rc<ConfigSwitch>,
    keep_screen_on_switch: Rc<ConfigSwitch>,
    privacy_dots_section: gtk4::Box,
    class_links: [(ClassList, RippleButton, gtk4::Label); 3],
}

impl Rows {
    fn set_monitor_row_enabled(&self, is_enabled: bool) {
        let button = self.monitor_combo.button.upcast_ref::<gtk4::Widget>();
        let Some(row) = button.parent() else {
            return;
        };
        let mut child = row.first_child();
        while let Some(widget) = child {
            if &widget != button {
                widget.set_opacity(if is_enabled { 1.0 } else { DISABLED_OPACITY });
            }
            child = widget.next_sibling();
        }
        self.monitor_combo.set_enabled(is_enabled);
    }

    fn refresh(&self) {
        let settings = gamerules::read();
        let is_enabled = settings.is_enabled;
        let has_workspace = is_enabled && settings.has_own_workspace;
        self.enabled_switch.set(is_enabled);
        self.workspace_switch.set(settings.has_own_workspace);
        self.workspace_switch.set_enabled(is_enabled);
        self.silent_switch.set(settings.is_silent);
        self.silent_switch.set_enabled(has_workspace);
        self.content_switch.set(settings.is_game_content);
        self.content_switch.set_enabled(is_enabled);
        self.bar_switch.set_enabled(is_enabled);
        self.hide_osd_switch.set_enabled(is_enabled);
        self.osd_indicators_button.set_sensitive(is_enabled);
        self.osd_indicators_button
            .set_opacity(if is_enabled { 1.0 } else { DISABLED_OPACITY });
        self.hide_notifications_switch.set_enabled(is_enabled);
        self.keep_screen_on_switch.set_enabled(is_enabled);
        let root = Page::subsection_root(&self.privacy_dots_section);
        root.set_sensitive(is_enabled);
        root.set_opacity(if is_enabled { 1.0 } else { DISABLED_OPACITY });
        for (list, button, summary_label) in &self.class_links {
            let classes = list.read();
            summary_label.set_text(&if classes.is_empty() {
                tr("None")
            } else {
                classes.join(", ")
            });
            if list.is_game_rule() {
                button.set_sensitive(is_enabled);
                button.set_opacity(if is_enabled { 1.0 } else { DISABLED_OPACITY });
            }
        }
        self.set_monitor_row_enabled(has_workspace);
        let mut labels = vec![tr("Automatic"), tr("Main display")];
        let mut choices = vec![DisplayChoice::Automatic, DisplayChoice::Main];
        for (label, name) in monitors() {
            labels.push(label);
            choices.push(DisplayChoice::Named(name));
        }
        if let DisplayChoice::Named(name) = &settings.display
            && !choices.contains(&settings.display)
        {
            labels.push(trf("%1 (not connected)", &[name]));
            choices.push(settings.display.clone());
        }
        let index = choices
            .iter()
            .position(|choice| *choice == settings.display)
            .unwrap_or(0);
        self.monitor_combo.set_items(&labels, index as i32);
        self.display_choices.replace(choices);
    }
}

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);
    let editor = Rc::new(Editor::default());
    let games_section = page.section("", "");
    let on_toggle = |edit: fn(&mut Settings, bool)| {
        let editor = Rc::downgrade(&editor);
        move |is_on| {
            if let Some(editor) = editor.upgrade() {
                editor.change(|settings| edit(settings, is_on));
            }
        }
    };
    let enabled_switch = page.switch(
        &games_section,
        "sports_esports",
        &tr("Recognize games"),
        on_toggle(|settings, is_on| settings.is_enabled = is_on),
    );
    let workspace_switch = page.switch(
        &games_section,
        "workspaces",
        &tr("Send games to their own workspace"),
        on_toggle(|settings, is_on| {
            settings.has_own_workspace = is_on;
            settings.is_silent &= is_on;
        }),
    );
    let silent_switch = page.switch(
        &games_section,
        "visibility_off",
        &tr("Open in the background"),
        on_toggle(|settings, is_on| settings.is_silent = is_on),
    );
    let monitor_combo = page.combo_row(&games_section, "monitor", &tr("Display"));
    let content_switch = page.switch(
        &games_section,
        "speed",
        &tr("Game content and tearing"),
        on_toggle(|settings, is_on| settings.is_game_content = is_on),
    );
    let bar_switch = page.config_switch(
        &games_section,
        "toolbar",
        &tr("Show games in the bar"),
        "/bar/workspaces/showGames",
        false,
    );
    let hide_osd_switch = page.switch(
        &games_section,
        "volume_off",
        &tr("Hide the on-screen display over games"),
        config::set_all_osd_hidden_over_games,
    );
    hide_osd_switch.bind(config::are_all_osd_hidden_over_games);
    page.refresh_on("/games", &hide_osd_switch);
    let (osd_indicators_button, _) = page.link_row_with_button(
        &games_section,
        "",
        &tr("Indicators to hide"),
        "",
        context.subpage_opener("osdindicators"),
    );
    let hide_notifications_switch = page.config_switch(
        &games_section,
        "notifications_off",
        &tr("Hide notifications over games"),
        config::GAMES_HIDE_NOTIFICATIONS,
        false,
    );
    let keep_screen_on_switch = page.config_switch(
        &games_section,
        "coffee",
        &tr("Keep the screen on while a game is on screen"),
        config::GAMES_KEEP_SCREEN_ON,
        false,
    );
    let privacy_dots_section = page.subsection(
        &games_section,
        &tr("Hide privacy indicators"),
        &tr("The dots show where the bar sits while a fullscreen window covers it. The chips in the bar stay"),
    );
    add_privacy_dots_choice(&page, &privacy_dots_section);
    let links_section = page.section("", "");
    let add_class_link = |icon: &str, title: &str, id: &'static str, list: ClassList| {
        let (button, summary_label) = page.link_row_with_button(
            &links_section,
            icon,
            title,
            &tr("None"),
            context.subpage_opener(id),
        );
        (list, button, summary_label)
    };
    let class_links = [
        add_class_link(
            "videogame_asset",
            &tr("Treat as a game"),
            "gamesincluded",
            ClassList::Games,
        ),
        add_class_link(
            "block",
            &tr("Do not treat as a game"),
            "gamesexcluded",
            ClassList::Excluded,
        ),
        add_class_link(
            "close",
            &tr("Apps the close shortcut leaves open"),
            "closekept",
            ClassList::CloseShortcutKept,
        ),
    ];
    let rows = Rc::new(Rows {
        enabled_switch,
        workspace_switch,
        silent_switch,
        monitor_combo: monitor_combo.clone(),
        display_choices: RefCell::new(Vec::new()),
        content_switch,
        bar_switch,
        hide_osd_switch,
        osd_indicators_button,
        hide_notifications_switch,
        keep_screen_on_switch,
        privacy_dots_section,
        class_links,
    });
    monitor_combo.connect_activated({
        let rows = Rc::downgrade(&rows);
        let editor = Rc::downgrade(&editor);
        move |index| {
            let (Some(rows), Some(editor)) = (rows.upgrade(), editor.upgrade()) else {
                return;
            };
            let choice = rows.display_choices.borrow().get(index).cloned();
            if let Some(choice) = choice {
                editor.change(|settings| settings.display = choice);
            }
        }
    });
    rows.refresh();
    editor.connect_changed({
        let rows: Weak<Rows> = Rc::downgrade(&rows);
        move || {
            if let Some(rows) = rows.upgrade() {
                rows.refresh();
            }
        }
    });
    page.keep(context.services.events.subscribe({
        let editor = Rc::downgrade(&editor);
        move |event, _| {
            if matches!(
                event,
                "monitoradded" | "monitoraddedv2" | "monitorremoved" | "monitorremovedv2"
            ) && let Some(editor) = editor.upgrade()
            {
                editor.notify();
            }
        }
    }));
    page.keep(context.services.steam_game_detector.subscribe({
        let editor = Rc::downgrade(&editor);
        move || {
            if let Some(editor) = editor.upgrade() {
                editor.notify();
            }
        }
    }));
    page.keep(rows);
    page.keep(editor);
    page
}
