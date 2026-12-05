pub mod classic;
pub mod dialogs;
pub mod quickpanel;
pub mod quicktoggle;
pub mod systemrow;
pub mod toggles;
pub mod updaterow;

use gtk4::gdk;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::rc::{Rc, Weak};

use crate::core::config::Config;
use crate::core::i18n::tr;
use crate::core::listeners::{Listeners, Subscription};
use crate::core::scope::Scope;
use crate::panels::notifications::list;
use crate::platform::wayland::grab;
use crate::services::Services;
use crate::services::hardware::brightness::GAMMA_FLOOR;
use crate::ui::theme::SharedTheme;
use crate::ui::widgets::input::slider::Slider;
use crate::ui::widgets::overlay::windowdialog::WindowDialog;
use quickpanel::{QuickPanel, Setup};

const NAMESPACE: &str = "proscenio:sidebarRight";
const WIDTH: i32 = 460;
const GAP: i32 = 5;
const ELEVATION: i32 = 10;
const PADDING: i32 = 10;

pub struct Sidebar {
    pub window: gtk4::ApplicationWindow,
    grab: Option<Rc<grab::Grab>>,
    overlay: gtk4::Overlay,
    dialog: Rc<RefCell<Option<Rc<WindowDialog>>>>,
    stop_editing: Option<Rc<dyn Fn()>>,
    watchers: Listeners<bool>,
}

impl Sidebar {
    pub fn toggle(self: &Rc<Self>) {
        if self.window.is_visible() {
            self.hide();
        } else {
            self.show();
        }
    }

    pub fn open(self: &Rc<Self>) {
        if !self.window.is_visible() {
            self.show();
        }
    }

    pub fn close(&self) {
        if self.window.is_visible() {
            self.hide();
        }
    }

    pub fn watch(&self, watcher: impl Fn(bool) + 'static) -> Subscription {
        watcher(self.window.is_visible());
        self.watchers.add_with(move |is_open| watcher(*is_open))
    }

    fn show(self: &Rc<Self>) {
        self.window.set_visible(true);
        self.announce();
        let (Some(grab), Some(surface)) = (self.grab.as_ref(), self.window.surface()) else {
            return;
        };
        let sidebar = Rc::downgrade(self);
        grab.hold(&surface, move || {
            if let Some(sidebar) = sidebar.upgrade() {
                sidebar.hide();
            }
        });
    }

    fn hide(&self) {
        if let Some(grab) = self.grab.as_ref() {
            grab.release();
        }
        if let Some(dialog) = self.dialog.borrow_mut().take() {
            dialog.remove_from(&self.overlay);
        }
        if let Some(stop_editing) = &self.stop_editing {
            stop_editing();
        }
        self.window.set_visible(false);
        self.announce();
    }

    fn announce(&self) {
        self.watchers.notify_with(&self.window.is_visible());
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build(
    app: &gtk4::Application,
    config: &Rc<Config>,
    theme: &SharedTheme,
    services: &Rc<Services>,
    session: &Rc<crate::panels::sessionscreen::SessionScreen>,
    settings: &Rc<crate::panels::settings::Settings>,
    monitor: &gdk::Monitor,
    scope: &Scope,
) -> Rc<Sidebar> {
    let screen: String = monitor.connector().map(Into::into).unwrap_or_default();
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, PADDING);
    column.add_css_class("sidebar");
    column.set_margin_top(GAP);
    column.set_margin_bottom(GAP);
    column.set_margin_end(GAP);
    column.set_margin_start(ELEVATION);

    let owner: Rc<RefCell<Weak<Sidebar>>> = Rc::new(RefCell::new(Weak::new()));
    let close: Rc<dyn Fn()> = {
        let owner = owner.clone();
        Rc::new(move || {
            if let Some(sidebar) = owner.borrow().upgrade() {
                sidebar.close();
            }
        })
    };

    let panel: Rc<RefCell<Option<Rc<QuickPanel>>>> = Rc::new(RefCell::new(None));
    let set_editing: Rc<dyn Fn(bool)> = {
        let panel = panel.clone();
        Rc::new(move |is_editing| {
            if let Some(panel) = panel.borrow().as_ref() {
                panel.set_editing(is_editing);
            }
        })
    };
    let (system_row, stop_editing) = systemrow::build(
        theme,
        &services.background,
        systemrow::Actions {
            close: close.clone(),
            edit: (config.toggle_style == "android").then_some(set_editing),
            settings: settings.clone(),
        },
        session,
        scope,
    );
    column.append(&system_row);

    if config.quick_sliders
        && (config.should_show_gamma_slider
            || config.slider_brightness
            || config.slider_volume
            || config.slider_mic)
    {
        column.append(&sliders(config, theme, services, &screen, scope));
    }
    column.append(&updaterow::build(
        theme,
        &services.updates,
        settings,
        (WIDTH - GAP - ELEVATION - PADDING * 2) as f64,
        close.clone(),
        scope,
    ));

    let overlay = gtk4::Overlay::new();
    overlay.set_child(Some(&column));

    let current_dialog: Rc<RefCell<Option<Rc<WindowDialog>>>> = Rc::new(RefCell::new(None));
    if config.toggle_style == "android" || config.toggle_style == "classic" {
        let open_menu: Rc<dyn Fn(toggles::Menu)> = {
            let overlay = overlay.downgrade();
            let current_dialog = current_dialog.clone();
            let context = Rc::new(dialogs::Context {
                services: services.clone(),
                theme: theme.clone(),
                close_sidebar: close.clone(),
                settings: settings.clone(),
                screen: screen.clone(),
            });
            Rc::new(move |menu| {
                let Some(overlay) = overlay.upgrade() else {
                    return;
                };
                if let Some(previous) = current_dialog.borrow_mut().take() {
                    previous.remove_from(&overlay);
                }
                let dialog = dialogs::open(menu, &context);
                dialog.root.set_margin_top(GAP);
                dialog.root.set_margin_bottom(GAP);
                dialog.root.set_margin_end(GAP);
                dialog.root.set_margin_start(ELEVATION);
                let weak = Rc::downgrade(&dialog);
                let overlay_for_dismiss = overlay.downgrade();
                let slot = Rc::downgrade(&current_dialog);
                dialog.connect_dismiss(move || {
                    let (Some(dialog), Some(overlay)) =
                        (weak.upgrade(), overlay_for_dismiss.upgrade())
                    else {
                        return;
                    };
                    let slot = slot.clone();
                    let root = dialog.root.downgrade();
                    let overlay = overlay.downgrade();
                    dialog.show(false, move || {
                        if let (Some(overlay), Some(root)) = (overlay.upgrade(), root.upgrade()) {
                            overlay.remove_overlay(&root);
                        }
                        if let Some(slot) = slot.upgrade() {
                            slot.borrow_mut().take();
                        }
                    });
                });
                overlay.add_overlay(&dialog.root);
                dialog.show(true, || {});
                current_dialog.replace(Some(dialog));
            })
        };
        if config.toggle_style == "classic" {
            let context = Rc::new(classic::Context {
                services: services.clone(),
                settings: settings.clone(),
                close: close.clone(),
                open_menu,
            });
            column.append(&classic::build(theme, context, scope));
        } else {
            let quick_panel = QuickPanel::new(
                services,
                theme,
                config,
                Setup {
                    width: (WIDTH - GAP - ELEVATION - PADDING * 2) as f64,
                    columns: config.toggle_columns,
                    close: close.clone(),
                    open_menu,
                    settings: settings.clone(),
                },
                scope,
            );
            column.append(&quick_panel.widget());
            panel.replace(Some(quick_panel));
        }
    }

    column.append(&list::build(&services.notifications, theme, scope));

    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .default_width(WIDTH)
        .child(&overlay)
        .build();
    window.init_layer_shell();
    window.set_namespace(Some(NAMESPACE));
    window.set_monitor(Some(monitor));
    window.set_layer(Layer::Top);
    window.set_anchor(Edge::Top, true);
    window.set_anchor(Edge::Right, true);
    window.set_anchor(Edge::Bottom, true);
    window.set_exclusive_zone(0);
    window.set_keyboard_mode(KeyboardMode::OnDemand);
    window.set_visible(false);
    crate::ui::unload::unrealize_when_hidden(&window);

    let key_controller = gtk4::EventControllerKey::new();
    key_controller.connect_key_pressed({
        let close = close.clone();
        move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return gtk4::glib::Propagation::Proceed;
            }
            close();
            gtk4::glib::Propagation::Stop
        }
    });
    window.add_controller(key_controller);

    let sidebar = Rc::new(Sidebar {
        window,
        grab: grab::Grab::new(&monitor.display()),
        overlay,
        dialog: current_dialog,
        stop_editing,
        watchers: Listeners::default(),
    });
    owner.replace(Rc::downgrade(&sidebar));
    sidebar
}

fn sliders(
    config: &Rc<Config>,
    theme: &SharedTheme,
    services: &Rc<Services>,
    screen: &str,
    scope: &Scope,
) -> gtk4::Widget {
    let group = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    group.add_css_class("sidebar-group");

    let mut light_row = Vec::new();
    if config.should_show_gamma_slider {
        let light = services.light.clone();
        let slider = Slider::new(theme, "wb_twilight", None, Vec::new());
        let show = {
            let light = light.clone();
            move |slider: &Slider| {
                let gamma = light.gamma.get();
                slider.set((gamma - GAMMA_FLOOR) / (100.0 - GAMMA_FLOOR));
                slider.set_tooltip(&format!("{} {gamma}%", tr("Gamma")));
            }
        };
        show(&slider);
        scope.keep(light.subscribe({
            let slider = slider.clone();
            move |_| show(&slider)
        }));
        slider.on_moved(move |value| {
            light.set_gamma(value * (100.0 - GAMMA_FLOOR) + GAMMA_FLOOR);
        });
        light_row.push(slider.area.clone().upcast());
    }
    if config.slider_brightness {
        let light = services.light.clone();
        let screen = screen.to_owned();
        let slider = Slider::new(theme, "light_mode", None, Vec::new());
        let show = {
            let light = light.clone();
            let screen = screen.clone();
            move |slider: &Slider| {
                let level = light.level(&screen);
                slider.set(level);
                slider.set_tooltip(&format!("{}%", (level * 100.0).round()));
            }
        };
        show(&slider);
        scope.keep(light.subscribe({
            let slider = slider.clone();
            let show = show.clone();
            move |_| show(&slider)
        }));
        let weak = Rc::downgrade(&slider);
        slider.on_moved(move |value| {
            light.set_level(&screen, value);
            if let Some(slider) = weak.upgrade() {
                show(&slider);
            }
        });
        light_row.push(slider.area.clone().upcast());
    }
    append_row(&group, light_row);

    if config.slider_brightness && services.light.has_keyboard_backlight() {
        let light = services.light.clone();
        let slider = Slider::new(theme, "backlight_high", None, Vec::new());
        slider.set(light.keyboard_level());
        scope.keep(light.subscribe({
            let slider = slider.clone();
            let light = light.clone();
            move |_| slider.set(light.keyboard_level())
        }));
        slider.on_moved(move |value| light.set_keyboard_level(value));
        group.append(&slider.area);
    }

    let mut audio_row = Vec::new();
    if let Some(audio) = &services.audio {
        if config.slider_volume {
            let slider = Slider::new(theme, "volume_up", None, Vec::new());
            slider.set(audio.sink_volume.get());
            scope.keep(audio.subscribe({
                let slider = slider.clone();
                let level = audio.sink_volume.clone();
                move || slider.set(level.get())
            }));
            slider.on_moved({
                let audio = audio.clone();
                move |value| audio.set_sink_volume(value)
            });
            audio_row.push(slider.area.clone().upcast());
        }
        if config.slider_mic {
            let slider = Slider::new(theme, "mic", None, Vec::new());
            slider.set(audio.source_volume.get());
            scope.keep(audio.subscribe({
                let slider = slider.clone();
                let level = audio.source_volume.clone();
                move || slider.set(level.get())
            }));
            slider.on_moved({
                let audio = audio.clone();
                move |value| audio.set_source_volume(value)
            });
            audio_row.push(slider.area.clone().upcast());
        }
    }
    append_row(&group, audio_row);

    group.upcast()
}

fn append_row(group: &gtk4::Box, sliders: Vec<gtk4::Widget>) {
    if sliders.is_empty() {
        return;
    }
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, PADDING);
    row.set_homogeneous(true);
    for slider in &sliders {
        row.append(slider);
    }
    group.append(&row);
}
