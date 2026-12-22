pub mod battery;
pub mod bluetooth;
pub mod clock;
pub mod keyboard;
pub mod media;
pub mod mixer;
pub mod mute;
pub mod network;
pub mod privacy;
pub mod privacydots;
pub mod recording;
pub mod resources;
pub mod scrollcapture;
pub mod strip;
pub mod tray;
pub mod traymenu;
pub mod updates;
pub mod utilbuttons;
pub mod vertical;
pub mod weather;
pub mod wireguard;
pub mod workspaces;

use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::rc::Rc;

use crate::core::config::Config;
use crate::core::i18n::tr;
use crate::core::scope::Scope;
use crate::panels::notifications::indicator;
use crate::services::Services;
use crate::services::media::audio::choose_volume_step;
use crate::services::session::states::{Osd, States};
use crate::ui::theme::{self, SharedTheme, rounding, transparentize};
use crate::ui::widgets::input::ripple::{Look, RippleButton};
use crate::ui::widgets::input::scrollsteps::{self, VALUE_STEP_PIXELS};
use crate::ui::widgets::layout::centered::Centered;
use crate::ui::widgets::overlay::scrollhint;
use strip::Strip;

const GROUP_HEIGHT: i32 = 40;
const GROUP_INSET: i32 = 4;
const GROUP_PADDING: i32 = 5;
const INDICATOR_SPACING: i32 = 15;
pub const VERTICAL_INDICATOR_SPACING: i32 = 6;
const VERTICAL_GROUP_SPACING: i32 = 12;

pub struct Screen<'a> {
    pub connector: &'a str,
    pub width: i32,
}

pub struct Panels<'a> {
    pub sidebar: &'a Rc<crate::panels::sidebar::Sidebar>,
    pub left_sidebar: &'a Rc<crate::panels::leftsidebar::LeftSidebar>,
    pub calendar: &'a Rc<crate::panels::calendar::Calendar>,
    pub media: &'a Rc<crate::panels::mediacontrols::MediaControls>,
    pub volume_mixer: &'a Option<Rc<crate::panels::mixer::VolumeMixer>>,
    pub overview: &'a Rc<crate::panels::overview::Overview>,
    pub settings: &'a Rc<crate::panels::settings::Settings>,
}

pub fn build(
    config: &Rc<Config>,
    theme: &SharedTheme,
    services: &Services,
    panels: &Panels<'_>,
    screen: Screen<'_>,
    scope: &Scope,
) -> gtk4::Widget {
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    if !config.show_background {
        column.add_css_class("bare-bar");
    }
    let bar_theme = build_bar_theme(config, theme, scope);

    let strip = Strip::new(
        &left_section(
            config,
            services,
            theme,
            &bar_theme,
            panels.left_sidebar,
            scope,
        ),
        &middle_section(config, theme, &bar_theme, services, panels, &screen, scope),
        &right_section(
            config,
            theme,
            &bar_theme,
            services,
            panels.sidebar,
            panels.settings,
            &screen,
            scope,
        ),
    );
    let background = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    if config.show_background {
        background.add_css_class("bar");
    }
    if config.is_floating() {
        background.add_css_class("floating");
        if config.float_shadow && config.show_background {
            background.add_css_class("shadowed");
        }
    }
    let content = gtk4::Overlay::new();
    content.set_child(Some(&background));
    content.add_overlay(&strip);
    content.set_size_request(-1, config.bar_height());

    let corners = hug_corners(config, theme);
    if config.bottom {
        column.append(&corners);
        column.append(&content);
    } else {
        column.append(&content);
        column.append(&corners);
    }
    column.upcast()
}

fn build_bar_theme(config: &Config, theme: &SharedTheme, scope: &Scope) -> SharedTheme {
    if config.show_background {
        return theme.clone();
    }
    let bar_theme = Rc::new(RefCell::new(theme.borrow().to_dark()));
    scope.keep(theme::subscribe_reloads({
        let theme = theme.clone();
        let bar_theme = bar_theme.clone();
        move || {
            bar_theme.replace(theme.borrow().to_dark());
        }
    }));
    bar_theme
}

fn watch_hint(area: &impl IsA<gtk4::Widget>, hint: &Rc<scrollhint::Hint>) {
    let hover = gtk4::EventControllerMotion::new();
    hover.connect_enter({
        let hint = hint.clone();
        move |_, _, _| hint.show(true)
    });
    hover.connect_leave({
        let hint = hint.clone();
        move |_| hint.show(false)
    });
    area.add_controller(hover);
}

const MOVE_THRESHOLD: f64 = 20.0;

pub fn watch_moved_away(area: &impl IsA<gtk4::Widget>, states: &States, kind: Osd) {
    let pointer = Rc::new(Cell::new((0.0, 0.0)));
    let anchor: Rc<Cell<Option<(f64, f64)>>> = Rc::new(Cell::new(None));

    let motion_controller = gtk4::EventControllerMotion::new();
    motion_controller.connect_motion({
        let pointer = pointer.clone();
        let anchor = anchor.clone();
        let states = states.clone();
        move |_, x, y| {
            pointer.set((x, y));
            if let Some((from_x, from_y)) = anchor.get()
                && (x - from_x).hypot(y - from_y) > MOVE_THRESHOLD
            {
                anchor.set(None);
                states.close_osd(kind);
            }
        }
    });
    motion_controller.connect_leave({
        let anchor = anchor.clone();
        let states = states.clone();
        move |_| {
            if anchor.take().is_some() {
                states.close_osd(kind);
            }
        }
    });
    area.add_controller(motion_controller);

    let wheel = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
    wheel.set_propagation_phase(gtk4::PropagationPhase::Capture);
    wheel.connect_scroll(move |_, _, _| {
        anchor.set(Some(pointer.get()));
        gtk4::glib::Propagation::Proceed
    });
    area.add_controller(wheel);
}

fn left_section(
    config: &Rc<Config>,
    services: &Services,
    theme: &SharedTheme,
    bar_theme: &SharedTheme,
    left_sidebar: &Rc<crate::panels::leftsidebar::LeftSidebar>,
    scope: &Scope,
) -> gtk4::Widget {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    row.set_hexpand(true);
    row.set_halign(gtk4::Align::Fill);
    row.append(&privacy::build(
        &services.device_usage,
        bar_theme,
        left_sidebar,
        false,
        scope,
    ));
    if config.weather_enable {
        let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        row.append(&spacer);
        let pill = Group::new(config);
        pill.holder.set_margin_end(4);
        pill.append(&crate::panels::bar::weather::build(
            &services.weather,
            config,
            scope,
        ));
        row.append(&pill.holder);
    }

    let light = services.light.clone();
    let hint = Rc::new(scrollhint::Hint::new(
        if light.gamma.get() == 100.0 {
            "light_mode"
        } else {
            "wb_twilight"
        },
        &tr("Scroll to change brightness"),
        theme,
    ));
    let area = gtk4::Overlay::new();
    area.set_child(Some(&row));
    let slot = Centered::new(&hint.holder);
    slot.set_halign(gtk4::Align::Start);
    area.add_overlay(&slot);
    watch_hint(&area, &hint);
    watch_moved_away(&area, &services.states, Osd::Brightness);

    let wheel = scrollsteps::build(
        VALUE_STEP_PIXELS,
        gtk4::glib::Propagation::Stop,
        move |step_count| {
            light.change_by(-step_count);
            hint.set_icon(if light.gamma.get() == 100.0 {
                "light_mode"
            } else {
                "wb_twilight"
            });
        },
    );
    area.add_controller(wheel);

    let left_sidebar_click = gtk4::GestureClick::new();
    left_sidebar_click.set_button(gtk4::gdk::BUTTON_PRIMARY);
    left_sidebar_click.connect_pressed({
        let left_sidebar = Rc::downgrade(left_sidebar);
        move |gesture, _, x, y| {
            if let (Some(left_sidebar), Some(area)) = (left_sidebar.upgrade(), gesture.widget())
                && !is_over_button(&area, x, y)
            {
                left_sidebar.toggle();
            }
        }
    });
    area.add_controller(left_sidebar_click);

    area.upcast()
}

fn middle_section(
    config: &Rc<Config>,
    theme: &SharedTheme,
    bar_theme: &SharedTheme,
    services: &Services,
    panels: &Panels<'_>,
    screen: &Screen<'_>,
    scope: &Scope,
) -> gtk4::Widget {
    let Panels {
        sidebar,
        calendar,
        media,
        volume_mixer,
        overview,
        ..
    } = *panels;
    let shortening_level = config.shortening_level(screen.width);
    let side_width = config.center_side_width(screen.width);

    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    row.set_halign(gtk4::Align::Center);
    row.set_hexpand(false);

    let left = Group::new(config);
    left.holder.set_size_request(side_width, GROUP_HEIGHT);
    if shortening_level < 2 {
        let media = media.clone();
        left.append(&media::build(
            &services.mpris,
            bar_theme,
            move || media.toggle(),
            false,
            scope,
        ));
        if let (Some(audio), Some(volume_mixer)) = (&services.audio, volume_mixer) {
            left.append(&mixer::build(audio, bar_theme, volume_mixer, false, scope));
        }
    }
    left.append(&resources::build(
        bar_theme,
        config,
        &services.resources,
        scope,
    ));

    let center = Group::new(config);
    center.append(&workspaces::build(
        config,
        bar_theme,
        services,
        screen.connector,
        {
            let overview = Rc::downgrade(overview);
            move || {
                if let Some(overview) = overview.upgrade() {
                    overview.toggle();
                }
            }
        },
        scope,
    ));

    let right = Group::new(config);
    right.holder.set_size_request(side_width, GROUP_HEIGHT);

    let time = clock::build(
        config,
        config.verbose && shortening_level < 2,
        &services.background,
        {
            let calendar = Rc::downgrade(calendar);
            move |now| {
                if let Some(calendar) = calendar.upgrade() {
                    calendar.set_today(now);
                }
            }
        },
        scope,
    );
    calendar.set_clock(&time);
    let calendar_click = gtk4::GestureClick::new();
    calendar_click.set_button(gtk4::gdk::BUTTON_PRIMARY);
    calendar_click.connect_pressed({
        let calendar = Rc::downgrade(calendar);
        move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            if let Some(calendar) = calendar.upgrade() {
                calendar.toggle();
            }
        }
    });
    time.add_controller(calendar_click);
    right.append(&time);
    right.append(&crate::panels::bar::recording::build(
        &services.recording,
        theme,
        bar_theme,
        scope,
    ));
    right.append(&crate::panels::bar::scrollcapture::build(
        &services.scroll_capture,
        theme,
        bar_theme,
        false,
        scope,
    ));
    if shortening_level == 0 && config.verbose {
        right.append(&utilbuttons::build(
            config, services, theme, bar_theme, scope,
        ));
    }
    if shortening_level < 2 {
        right.append(&battery::build(&services.battery, bar_theme, config, scope));
    }

    let sidebar_click = gtk4::GestureClick::new();
    sidebar_click.set_button(gtk4::gdk::BUTTON_PRIMARY);
    sidebar_click.connect_pressed({
        let sidebar = Rc::downgrade(sidebar);
        move |gesture, _, x, y| {
            if let (Some(sidebar), Some(holder)) = (sidebar.upgrade(), gesture.widget())
                && !is_over_button(&holder, x, y)
            {
                sidebar.toggle();
            }
        }
    });
    right.holder.add_controller(sidebar_click);

    let (left, center, right) = (left.holder, center.holder, right.holder);
    row.append(&left);
    row.append(&center);
    row.append(&right);
    row.upcast()
}

#[allow(clippy::too_many_arguments)]
fn right_section(
    config: &Rc<Config>,
    theme: &SharedTheme,
    bar_theme: &SharedTheme,
    services: &Services,
    sidebar: &Rc<crate::panels::sidebar::Sidebar>,
    settings: &Rc<crate::panels::settings::Settings>,
    screen: &Screen<'_>,
    scope: &Scope,
) -> gtk4::Widget {
    let area = gtk4::Overlay::new();
    area.set_hexpand(true);
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
    row.set_hexpand(true);
    row.set_halign(gtk4::Align::Fill);
    area.set_child(Some(&row));

    let indicators = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    indicators.set_halign(gtk4::Align::Center);
    indicators.set_valign(gtk4::Align::Center);

    let button = RippleButton::new(bar_theme);
    button.add_css_class("bar-indicators");
    button.set_size_request(-1, -1);
    button.set_radius(rounding::FULL as f64);
    button.set_look(indicator_look(false));
    button.set_content(&indicators, 10, 5);
    button.connect_clicked({
        let sidebar = Rc::downgrade(sidebar);
        move |_| {
            if let Some(sidebar) = sidebar.upgrade() {
                sidebar.toggle();
            }
        }
    });
    scope.keep(sidebar.watch({
        let button = button.downgrade();
        move |is_open| {
            let Some(button) = button.upgrade() else {
                return;
            };
            button.set_toggled(is_open);
            if is_open {
                button.add_css_class("toggled");
            } else {
                button.remove_css_class("toggled");
            }
        }
    }));

    let hint = Rc::new(scrollhint::Hint::new(
        "volume_up",
        &tr("Scroll to change volume"),
        theme,
    ));
    let slot = Centered::new(&hint.holder);
    slot.set_halign(gtk4::Align::End);
    area.add_overlay(&slot);

    let hover = gtk4::EventControllerMotion::new();
    hover.connect_enter({
        let button = button.clone();
        let hint = hint.clone();
        move |_, _, _| {
            button.set_look(indicator_look(true));
            hint.show(true);
        }
    });
    hover.connect_leave({
        let button = button.clone();
        let hint = hint.clone();
        move |_| {
            button.set_look(indicator_look(false));
            hint.show(false);
        }
    });
    area.add_controller(hover);
    watch_moved_away(&area, &services.states, Osd::Volume);

    let sidebar_click = gtk4::GestureClick::new();
    sidebar_click.set_button(gtk4::gdk::BUTTON_PRIMARY);
    sidebar_click.connect_pressed({
        let sidebar = Rc::downgrade(sidebar);
        move |gesture, _, x, y| {
            if let (Some(sidebar), Some(area)) = (sidebar.upgrade(), gesture.widget())
                && !is_over_button(&area, x, y)
            {
                sidebar.toggle();
            }
        }
    });
    area.add_controller(sidebar_click);
    scroll_volume(&area, services);

    indicators.append(&updates::build(&services.updates, false, scope));
    if let Some(audio) = &services.audio {
        let (sink, source) = mute::build(audio, false, scope);
        indicators.append(&sink);
        indicators.append(&source);
    }
    indicators.append(&indicator::build(
        &services.notifications,
        bar_theme,
        config,
        false,
        scope,
    ));
    indicators.append(&network::build(&services.net, scope));
    indicators.append(&wireguard::build(&services.net, scope));
    let bluetooth = bluetooth::build(&services.bluez, scope);
    bluetooth.set_margin_start(INDICATOR_SPACING);
    indicators.append(&bluetooth);

    let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    row.append(&spacer);
    if let Some(bus) = &services.session_bus {
        let is_collapsed = config.shortening_level(screen.width) > 0;
        row.append(&tray::build(
            bus,
            config,
            theme,
            bar_theme,
            scope,
            None,
            false,
            is_collapsed,
        ));
    }
    row.append(&keyboard::build(
        &services.xkb,
        theme,
        bar_theme,
        settings,
        false,
        scope,
    ));
    let slot = Centered::new(&button);
    slot.set_margin_end(rounding::SCREEN_ROUNDING);
    row.append(&slot);
    area.upcast()
}

fn is_over_button(area: &impl IsA<gtk4::Widget>, x: f64, y: f64) -> bool {
    let area = area.as_ref();
    let mut candidate = area.pick(x, y, gtk4::PickFlags::DEFAULT);
    while let Some(widget) = candidate {
        if &widget == area {
            return false;
        }
        if widget.is::<gtk4::Button>() || widget.has_css_class("press-sink") {
            return true;
        }
        candidate = widget.parent();
    }
    false
}

fn indicator_look(is_area_hovered: bool) -> Look {
    Look {
        background: if is_area_hovered {
            |theme| theme.colors.col_layer1_hover
        } else {
            |theme| transparentize(theme.colors.col_layer1_hover, 1.0)
        },
        hover: |theme| theme.colors.col_layer1_hover,
        ripple: |theme| theme.colors.col_layer1_active,
        toggled: |theme| theme.colors.col_secondary_container,
        toggled_hover: |theme| theme.colors.col_secondary_container_hover,
        ripple_toggled: |theme| theme.colors.col_secondary_container_active,
    }
}

struct Group {
    holder: gtk4::Overlay,
    row: gtk4::Box,
}

impl Group {
    fn new(config: &Rc<Config>) -> Self {
        let background = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        background.set_margin_top(GROUP_INSET);
        background.set_margin_bottom(GROUP_INSET);
        if config.show_background {
            background.add_css_class("group");
        }

        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        row.set_margin_start(GROUP_PADDING);
        row.set_margin_end(GROUP_PADDING);
        row.set_valign(gtk4::Align::Center);

        let holder = gtk4::Overlay::new();
        holder.set_child(Some(&background));
        holder.add_overlay(&row);
        holder.set_measure_overlay(&row, true);
        holder.set_valign(gtk4::Align::Center);
        holder.set_size_request(-1, GROUP_HEIGHT);
        holder.set_hexpand(false);
        Group { holder, row }
    }

    fn vertical(config: &Rc<Config>, padding: i32) -> Self {
        let background = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        background.set_margin_start(GROUP_INSET);
        background.set_margin_end(GROUP_INSET);
        if config.show_background {
            background.add_css_class("group");
        }

        let row = gtk4::Box::new(gtk4::Orientation::Vertical, VERTICAL_GROUP_SPACING);
        row.set_margin_top(padding);
        row.set_margin_bottom(padding);

        let holder = gtk4::Overlay::new();
        holder.set_child(Some(&background));
        holder.add_overlay(&row);
        holder.set_measure_overlay(&row, true);
        holder.set_halign(gtk4::Align::Center);
        holder.set_size_request(crate::core::config::BASE_VERTICAL_BAR_WIDTH, -1);
        Group { holder, row }
    }

    fn append(&self, child: &impl IsA<gtk4::Widget>) {
        self.row.append(child);
    }
}

fn horizontal_separator() -> gtk4::Widget {
    let line = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    line.add_css_class("separator");
    line.set_size_request(-1, 1);
    line.set_margin_start(crate::core::config::BASE_BAR_HEIGHT / 3);
    line.set_margin_end(crate::core::config::BASE_BAR_HEIGHT / 3);
    line.upcast()
}

pub fn scroll_volume(area: &impl IsA<gtk4::Widget>, services: &Services) {
    let Some(audio) = services.audio.clone() else {
        return;
    };
    let wheel = scrollsteps::build(
        VALUE_STEP_PIXELS,
        gtk4::glib::Propagation::Stop,
        move |step_count| {
            let level = (0..step_count.unsigned_abs()).fold(audio.sink_volume.get(), |level, _| {
                let step = choose_volume_step(level);
                if step_count < 0 {
                    (level + step).min(1.0)
                } else {
                    level - step
                }
            });
            audio.set_sink_volume(level);
        },
    );
    area.as_ref().add_controller(wheel);
}

fn hug_corners(config: &Rc<Config>, theme: &SharedTheme) -> gtk4::Widget {
    let area = gtk4::DrawingArea::new();
    let radius = config.hug_rounding();
    area.set_content_height(radius);
    if radius == 0 || !config.hugs_corners() {
        return area.upcast();
    }

    let theme = theme.clone();
    let is_bottom = config.bottom;
    area.set_draw_func(move |_, cr, width, height| {
        let radius = height as f64;
        let width = width as f64;
        let color = theme.borrow().colors.col_layer0;
        cr.set_source_rgba(
            color.red() as f64,
            color.green() as f64,
            color.blue() as f64,
            color.alpha() as f64,
        );
        if is_bottom {
            cr.translate(0.0, height as f64);
            cr.scale(1.0, -1.0);
        }
        cr.move_to(0.0, 0.0);
        cr.arc(radius, radius, radius, PI, 1.5 * PI);
        cr.close_path();
        cr.move_to(width, 0.0);
        cr.arc(width - radius, radius, radius, 1.5 * PI, 2.0 * PI);
        cr.close_path();
        let _ = cr.fill();
    });
    area.upcast()
}
