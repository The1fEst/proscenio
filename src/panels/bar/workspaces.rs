use gtk4::cairo;
use gtk4::gdk::RGBA;
use gtk4::graphene;
use gtk4::pango;
use gtk4::prelude::*;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::rc::Rc;

use crate::core::actions;
use crate::core::config::Config;
use crate::core::scope::Scope;
use crate::platform::hyprland::{gamerules, hypr};
use crate::platform::system::appicon;
use crate::services::hyprland::hyprstate::Snapshot;
use crate::ui::anim;
use crate::ui::theme::{SharedTheme, mix, transparentize};
use crate::ui::widgets::display::paint::Paint;
use crate::ui::widgets::display::text;

const BUTTON: f64 = 26.0;
const ACTIVE_MARGIN: f64 = 2.0;
const GAMES_CELL_GAP: f64 = 4.0;
const ACTIVE_SIZE: f64 = BUTTON - ACTIVE_MARGIN * 2.0;
const DOT: f64 = BUTTON * 0.18;
const BAR: f64 = crate::core::config::BASE_BAR_HEIGHT as f64;
const DRAG_LAYER: f64 = 0.16;
const HOVER_LAYER: f64 = 0.08;
const PRESS_LAYER: f64 = 0.1;
const ICON_SPAN: f64 = BUTTON * 0.69;
const ICON_SPAN_SHRUNK: f64 = BUTTON * 0.55;
const ICON_SIZE: i32 = 18;
const ICON_MARGIN_SHRUNK: f64 = -4.0;
const NUMBER_SIZE: f64 = 15.0;
const SPECIAL_TEXT_SIZE: f64 = BUTTON * 0.5;
const SPECIAL_VERTICAL_SHARE: f64 = 1.35;
const BLUR_MAX: f64 = 32.0;
const BAND_OPACITY: f64 = 0.6;
const GAMES_ICON: &str = "sports_esports";

#[derive(Default)]
struct State {
    active: i32,
    occupied_ids: HashSet<i32>,
    classes: HashMap<i32, String>,
    special: String,
    is_super_held: bool,
    has_games: bool,
}

impl State {
    fn is_games_workspace_shown(&self) -> bool {
        gamerules::WORKSPACE.strip_prefix(hypr::SPECIAL_PREFIX) == Some(self.special.as_str())
    }
}

struct Look {
    shown: i32,
    show_app_icons: bool,
    always_show_numbers: bool,
    monochrome_icons: bool,
    number_map: Vec<String>,
    font: text::Family,
    vertical: bool,
}

impl Look {
    fn place(&self, along: f64, across: f64, length: f64, thickness: f64) -> (f64, f64, f64, f64) {
        if self.vertical {
            (across, along, thickness, length)
        } else {
            (along, across, length, thickness)
        }
    }

    fn point(&self, along: f64, across: f64) -> (f64, f64) {
        if self.vertical {
            (across, along)
        } else {
            (along, across)
        }
    }

    fn is_games_cell(&self, state: &State, index: i32) -> bool {
        state.has_games && index == self.shown
    }

    fn count_cells(&self, state: &State) -> i32 {
        self.shown + state.has_games as i32
    }

    fn compute_area_size(&self, state: &State) -> (i32, i32) {
        let length = BUTTON as i32 * self.shown + self.compute_games_length(state);
        if self.vertical {
            (BUTTON as i32, length)
        } else {
            (length, BUTTON as i32)
        }
    }

    fn compute_games_length(&self, state: &State) -> i32 {
        if state.has_games {
            (GAMES_CELL_GAP + BUTTON) as i32
        } else {
            0
        }
    }

    fn find_cell(&self, along: f64) -> i32 {
        ((along / BUTTON).floor() as i32).min(self.shown)
    }

    fn compute_cell_offset(&self, index: f64) -> f64 {
        let games_progress = (index - (self.shown - 1) as f64).clamp(0.0, 1.0);
        index * BUTTON + games_progress * GAMES_CELL_GAP
    }

    fn place_games_cell(&self, center: f64, size: f64) -> (f64, f64, f64, f64) {
        self.place(
            self.compute_cell_offset(self.shown as f64) + (BUTTON - size) / 2.0,
            center - size / 2.0,
            size,
            size,
        )
    }

    fn fit_special_length(&self, state: &State, length: f64) -> f64 {
        if state.has_games {
            length.min(BUTTON * self.shown as f64)
        } else {
            length
        }
    }
}

pub fn build(
    config: &Rc<Config>,
    theme: &SharedTheme,
    services: &crate::services::Services,
    monitor: &str,
    toggle_overview: impl Fn() + 'static,
    scope: &Scope,
) -> gtk4::Widget {
    let shown = config.workspaces_shown;
    let look = Rc::new(Look {
        shown,
        show_app_icons: config.workspaces_show_app_icons,
        always_show_numbers: config.workspaces_always_show_numbers,
        monochrome_icons: config.workspaces_monochrome_icons,
        number_map: config.workspaces_number_map.clone(),
        font: if config.workspaces_use_nerd_font {
            text::Family::Nerd
        } else {
            text::Family::Main
        },
        vertical: config.vertical,
    });
    let is_vertical = look.vertical;

    let area = Paint::new(|_, _, _| {});
    area.add_css_class("halo");
    if !is_vertical {
        area.set_valign(gtk4::Align::Center);
    }
    area.connect_scale_factor_notify(|area| area.queue_draw());
    let along = move |x: f64, y: f64| if is_vertical { y } else { x };

    let state = Rc::new(RefCell::new(State {
        active: 1,
        has_games: config.should_show_games_cell && !services.games.is_empty(),
        ..State::default()
    }));
    refresh(&state, &services.hypr.snapshot(), monitor);
    let (width, height) = look.compute_area_size(&state.borrow());
    area.set_size_request(width, height);

    let motion = Rc::new(Motion::new(&area, &look, &state.borrow()));
    motion.settle(&state.borrow(), &look);

    area.set_draw({
        let state = state.clone();
        let theme = theme.clone();
        let motion = motion.clone();
        let look = look.clone();
        let canvas = area.downgrade();
        move |snapshot, width, height| {
            let Some(canvas) = canvas.upgrade() else {
                return;
            };
            let bleed = BLUR_MAX as f32;
            let bounds =
                graphene::Rect::new(-bleed, -bleed, width + 2.0 * bleed, height + 2.0 * bleed);
            let cr = snapshot.append_cairo(&bounds);
            draw(
                &cr,
                &canvas,
                width as i32,
                height as i32,
                &look,
                &state.borrow(),
                &motion,
                &theme.borrow(),
            );
        }
    });

    let click = gtk4::GestureClick::new();
    click.set_button(gtk4::gdk::BUTTON_PRIMARY);
    click.connect_pressed({
        let state = state.clone();
        let motion = motion.clone();
        let look = look.clone();
        move |gesture, press_count, x, y| {
            motion.is_pressed.set(true);
            if let Some(area) = gesture.widget() {
                area.queue_draw();
            }
            let index = look.find_cell(along(x, y));
            if look.is_games_cell(&state.borrow(), index) {
                if press_count == 1 {
                    actions::run("gamesToggle");
                }
                return;
            }
            let state = state.borrow();
            if !(0..shown).contains(&index) {
                return;
            }
            let group = (state.active - 1).div_euclid(shown);
            focus(&(group * shown + index + 1).to_string());
        }
    });
    click.connect_released({
        let motion = motion.clone();
        move |gesture, _, _, _| {
            motion.is_pressed.set(false);
            if let Some(area) = gesture.widget() {
                area.queue_draw();
            }
        }
    });
    area.add_controller(click);

    let back_gesture = gtk4::GestureClick::new();
    back_gesture.set_button(8);
    back_gesture.connect_pressed(|_, _, _, _| {
        hypr::toggle_special_workspace("special");
    });
    area.add_controller(back_gesture);

    let secondary_gesture = gtk4::GestureClick::new();
    secondary_gesture.set_button(gtk4::gdk::BUTTON_SECONDARY);
    secondary_gesture.connect_pressed(move |_, _, _, _| toggle_overview());
    area.add_controller(secondary_gesture);

    let pointer_controller = gtk4::EventControllerMotion::new();
    pointer_controller.connect_motion({
        let motion = motion.clone();
        let state = state.clone();
        let look = look.clone();
        move |controller, x, y| {
            motion.is_hovered.set(true);
            let cell_count = look.count_cells(&state.borrow());
            motion.touch(look.find_cell(along(x, y)).clamp(0, cell_count - 1) as f64);
            motion.aim_special(&state.borrow());
            if let Some(area) = controller.widget() {
                area.queue_draw();
            }
        }
    });
    pointer_controller.connect_leave({
        let motion = motion.clone();
        let state = state.clone();
        move |controller| {
            motion.is_hovered.set(false);
            motion.is_pressed.set(false);
            motion.touch((state.borrow().active - 1).rem_euclid(shown) as f64);
            motion.aim_special(&state.borrow());
            if let Some(area) = controller.widget() {
                area.queue_draw();
            }
        }
    });
    area.add_controller(pointer_controller);

    let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
    scroll.connect_scroll(|_, _, dy| {
        if dy > 0.0 {
            focus("\"r+1\"");
        } else if dy < 0.0 {
            focus("\"r-1\"");
        }
        gtk4::glib::Propagation::Stop
    });
    area.add_controller(scroll);

    scope.keep(services.hypr.subscribe({
        let state = state.clone();
        let area = area.clone();
        let motion = motion.clone();
        let look = look.clone();
        let monitor = monitor.to_owned();
        let hypr = services.hypr.clone();
        move || {
            refresh(&state, &hypr.snapshot(), &monitor);
            motion.aim(&state.borrow(), &look);
            area.queue_draw();
        }
    }));

    if config.should_show_games_cell {
        scope.keep(services.games.subscribe({
            let state = state.clone();
            let area = area.clone();
            let motion = motion.clone();
            let look = look.clone();
            let games = services.games.clone();
            move || {
                let has_games = !games.is_empty();
                if state.borrow().has_games == has_games {
                    return;
                }
                state.borrow_mut().has_games = has_games;
                motion.aim(&state.borrow(), &look);
                let (width, height) = look.compute_area_size(&state.borrow());
                area.set_size_request(width, height);
                area.queue_draw();
            }
        }));
    }

    if config.super_show {
        let hold_timer: Rc<RefCell<Option<gtk4::glib::SourceId>>> = Rc::new(RefCell::new(None));
        let delay = std::time::Duration::from_millis(config.super_show_delay as u64);
        let states = services.states.clone();
        let set_super_held = {
            let state = state.clone();
            let motion = motion.clone();
            let look = look.clone();
            let area = area.clone();
            move |is_held: bool| {
                state.borrow_mut().is_super_held = is_held;
                motion.aim(&state.borrow(), &look);
                area.queue_draw();
            }
        };
        let set_super_held = Rc::new(set_super_held);
        scope.keep(services.states.subscribe(move || {
            if let Some(timer) = hold_timer.borrow_mut().take() {
                timer.remove();
            }
            if states.is_super_down.get() {
                let set_super_held = set_super_held.clone();
                let timer_slot = hold_timer.clone();
                hold_timer.replace(Some(gtk4::glib::timeout_add_local_once(delay, move || {
                    timer_slot.replace(None);
                    set_super_held(true);
                })));
            } else {
                set_super_held(false);
            }
        }));
    }

    area.upcast()
}

struct Motion {
    lead: Rc<anim::Motion>,
    trail: Rc<anim::Motion>,
    touch_lead: Rc<anim::Motion>,
    touch_trail: Rc<anim::Motion>,
    is_hovered: Cell<bool>,
    is_pressed: Cell<bool>,
    thickness: Vec<Rc<anim::Motion>>,
    length: Vec<Rc<anim::Motion>>,
    offset: Vec<Rc<anim::Motion>>,
    numbers: Vec<Rc<anim::Motion>>,
    icon_alpha: Vec<Rc<anim::Motion>>,
    icon_margin: Vec<Rc<anim::Motion>>,
    icon_scale: Vec<Rc<anim::Motion>>,
    special: Rc<anim::Motion>,
    special_length: Rc<anim::Motion>,
    games_fill: Rc<anim::Motion>,
}

impl Motion {
    fn new(area: &Paint, look: &Look, state: &State) -> Self {
        let shown = look.shown;
        let index = (state.active - 1).rem_euclid(shown) as f64;
        let cells = |start: f64, millis: f64, ease: anim::Ease| {
            (0..shown)
                .map(|_| anim::Motion::new(area, start, millis, ease))
                .collect::<Vec<_>>()
        };
        Motion {
            lead: anim::Motion::new(area, index, 100.0, anim::Ease::OutSine),
            trail: anim::Motion::new(area, index, 300.0, anim::Ease::OutSine),
            touch_lead: anim::Motion::new(area, index, 100.0, anim::Ease::OutSine),
            touch_trail: anim::Motion::new(area, index, 300.0, anim::Ease::OutSine),
            is_hovered: Cell::new(false),
            is_pressed: Cell::new(false),
            thickness: cells(0.0, 350.0, anim::EXPRESSIVE_FAST),
            length: cells(0.0, 350.0, anim::EXPRESSIVE_FAST),
            offset: cells(0.0, 350.0, anim::EXPRESSIVE_FAST),
            numbers: cells(0.0, 200.0, anim::EXPRESSIVE_EFFECTS),
            icon_alpha: cells(0.0, 200.0, anim::EXPRESSIVE_EFFECTS),
            icon_margin: cells(ICON_MARGIN_SHRUNK, 350.0, anim::EXPRESSIVE_FAST),
            icon_scale: cells(1.0, 350.0, anim::EXPRESSIVE_FAST),
            special: anim::Motion::new(area, 0.0, 350.0, anim::EXPRESSIVE_FAST),
            special_length: anim::Motion::new(area, 0.0, 400.0, anim::EMPHASIZED_DECEL),
            games_fill: anim::Motion::new(area, 0.0, 200.0, anim::EXPRESSIVE_EFFECTS),
        }
    }

    fn touch(&self, index: f64) {
        self.touch_lead.to(index);
        self.touch_trail.to(index);
    }

    fn targets(state: &State, shown: i32, index: i32) -> (f64, f64, f64) {
        let group = (state.active - 1).div_euclid(shown);
        let is_occupied = |slot: i32| {
            (0..shown).contains(&slot) && state.occupied_ids.contains(&(group * shown + slot + 1))
        };
        let here = is_occupied(index) as i32 as f64;
        let previous = is_occupied(index - 1) as i32 as f64;
        let next = is_occupied(index + 1) as i32 as f64;
        (
            BUTTON * here,
            BUTTON * (1.0 + 0.5 * previous + 0.5 * next) * here,
            (if here == 0.0 { 0.5 } else { -0.5 * previous }) * BUTTON,
        )
    }

    fn marks(state: &State, look: &Look, index: i32) -> (f64, f64, f64, f64) {
        let group = (state.active - 1).div_euclid(look.shown);
        let id = group * look.shown + index + 1;
        let has_window = state.classes.contains_key(&id);
        let shows_numbers = state.is_super_held
            || look.always_show_numbers && (!look.show_app_icons || !has_window);
        let shows_icon = look.show_app_icons && has_window;
        (
            shows_numbers as i32 as f64,
            shows_icon as i32 as f64,
            if shows_icon && !state.is_super_held {
                (BUTTON - ICON_SPAN) / 2.0
            } else {
                ICON_MARGIN_SHRUNK
            },
            if look.show_app_icons && !state.is_super_held {
                1.0
            } else {
                ICON_SPAN_SHRUNK / ICON_SPAN
            },
        )
    }

    fn settle(&self, state: &State, look: &Look) {
        for index in 0..look.shown {
            let slot = index as usize;
            let (thickness, length, offset) = Self::targets(state, look.shown, index);
            self.thickness[slot].jump(thickness);
            self.length[slot].jump(length);
            self.offset[slot].jump(offset);
            let (numbers, icon, margin, scale) = Self::marks(state, look, index);
            self.numbers[slot].jump(numbers);
            self.icon_alpha[slot].jump(icon);
            self.icon_margin[slot].jump(margin);
            self.icon_scale[slot].jump(scale);
        }
        self.special
            .jump(if state.special.is_empty() { 0.0 } else { 1.0 });
        self.games_fill
            .jump(state.is_games_workspace_shown() as i32 as f64);
    }

    fn aim_special(&self, state: &State) {
        let is_raised = !state.special.is_empty() && !self.is_hovered.get();
        self.special.to(if is_raised { 1.0 } else { 0.0 });
    }

    fn aim(&self, state: &State, look: &Look) {
        let index = (state.active - 1).rem_euclid(look.shown) as f64;
        self.lead.to(index);
        self.trail.to(index);
        if !self.is_hovered.get() || self.touch_lead.target() >= look.count_cells(state) as f64 {
            self.touch(index);
        }
        for index in 0..look.shown {
            let slot = index as usize;
            let (thickness, length, offset) = Self::targets(state, look.shown, index);
            self.thickness[slot].to(thickness);
            self.length[slot].to(length);
            self.offset[slot].to(offset);
            let (numbers, icon, margin, scale) = Self::marks(state, look, index);
            self.numbers[slot].to(numbers);
            self.icon_alpha[slot].to(icon);
            self.icon_margin[slot].to(margin);
            self.icon_scale[slot].to(scale);
        }
        self.aim_special(state);
        self.games_fill
            .to(state.is_games_workspace_shown() as i32 as f64);
    }
}

fn focus(workspace: &str) {
    hypr::request(&format!(
        "dispatch hl.dsp.focus({{workspace = {workspace}}})"
    ));
}

fn refresh(state: &Rc<RefCell<State>>, snapshot: &Snapshot, monitor: &str) {
    let mut state = state.borrow_mut();
    if let Some(monitors) = &snapshot.monitors {
        let own_monitor = monitors
            .iter()
            .find(|entry| entry.get("name").and_then(Value::as_str) == Some(monitor));
        if let Some(active) = own_monitor
            .and_then(|entry| entry.pointer("/activeWorkspace/id"))
            .and_then(Value::as_i64)
        {
            state.active = active as i32;
        }
        state.special = own_monitor
            .and_then(|entry| entry.pointer("/specialWorkspace/name"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim_start_matches(hypr::SPECIAL_PREFIX)
            .to_owned();
    }
    if let Some(workspaces) = &snapshot.workspaces {
        state.occupied_ids = workspaces
            .iter()
            .filter(|entry| entry.get("windows").and_then(Value::as_i64).unwrap_or(0) > 0)
            .filter_map(|entry| entry.get("id").and_then(Value::as_i64))
            .map(|id| id as i32)
            .collect();
    }
    if let Some(clients) = &snapshot.clients {
        let mut biggest: HashMap<i32, (i64, String)> = HashMap::new();
        for client in clients {
            let Some(workspace) = client.pointer("/workspace/id").and_then(Value::as_i64) else {
                continue;
            };
            let area = client
                .get("size")
                .and_then(Value::as_array)
                .map(|size| {
                    let side = |index: usize| size.get(index).and_then(Value::as_i64).unwrap_or(0);
                    side(0) * side(1)
                })
                .unwrap_or(0);
            let class = client
                .get("class")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let biggest_area = biggest.get(&(workspace as i32)).map_or(0, |slot| slot.0);
            if area > biggest_area {
                biggest.insert(workspace as i32, (area, class.to_owned()));
            }
        }
        state.classes = biggest
            .into_iter()
            .map(|(workspace, (_, class))| (workspace, class))
            .collect();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw(
    cr: &cairo::Context,
    area: &Paint,
    width: i32,
    height: i32,
    look: &Look,
    state: &State,
    motion: &Motion,
    theme: &crate::ui::theme::Theme,
) {
    let span = (BUTTON * look.shown as f64) as i32;
    let (width, height) = if look.vertical {
        (width, span)
    } else {
        (span, height)
    };
    let center = if look.vertical {
        width as f64 / 2.0
    } else {
        height as f64 / 2.0
    };
    let blur = motion.special.get();

    if state.has_games {
        draw_games_background(cr, center, look, motion, theme);
    }
    if blur <= 0.002 {
        regular(cr, area, center, look, state, motion, theme);
    } else if let Some((smeared, padding)) = smear(
        area, width, height, center, look, state, motion, theme, blur,
    ) {
        let (center_x, center_y) = (width as f64 / 2.0, height as f64 / 2.0);
        let scale = 1.0 - 0.08 * blur;
        let _ = cr.save();
        cr.translate(center_x, center_y);
        cr.scale(scale, scale);
        cr.translate(-center_x, -center_y);
        let _ = cr.set_source_surface(&smeared, -padding, -padding);
        let _ = cr.paint();
        let _ = cr.restore();
    }

    special_pill(cr, width, height, look, state, motion, theme, blur);
    if state.has_games {
        draw_games_icon(cr, center, look, motion, theme);
    }
}

fn draw_games_background(
    cr: &cairo::Context,
    center: f64,
    look: &Look,
    motion: &Motion,
    theme: &crate::ui::theme::Theme,
) {
    set_source(
        cr,
        transparentize(theme.m3.secondary_container, 1.0 - BAND_OPACITY as f32),
    );
    trace_capsule(cr, look.place_games_cell(center, BUTTON));
    let _ = cr.fill();
    set_source(
        cr,
        transparentize(
            theme.colors.col_primary,
            1.0 - motion.games_fill.get() as f32,
        ),
    );
    trace_capsule(cr, look.place_games_cell(center, ACTIVE_SIZE));
    let _ = cr.fill();
}

fn draw_games_icon(
    cr: &cairo::Context,
    center: f64,
    look: &Look,
    motion: &Motion,
    theme: &crate::ui::theme::Theme,
) {
    let fill = motion.games_fill.get();
    set_source(
        cr,
        mix(
            theme.colors.col_on_primary,
            theme.colors.col_on_secondary_container,
            fill as f32,
        ),
    );
    let layout = pangocairo::functions::create_layout(cr);
    layout.set_font_description(Some(&text::symbol_font(ICON_SIZE as f64, fill, 400.0)));
    layout.set_text(GAMES_ICON);
    let (text_width, text_height) = layout.pixel_size();
    let (x, y, width, height) = look.place_games_cell(center, BUTTON);
    cr.move_to(
        x + center_offset(width, text_width as f64),
        y + center_offset(height, text_height as f64),
    );
    pangocairo::functions::show_layout(cr, &layout);
}

#[allow(clippy::too_many_arguments)]
fn smear(
    area: &Paint,
    width: i32,
    height: i32,
    center: f64,
    look: &Look,
    state: &State,
    motion: &Motion,
    theme: &crate::ui::theme::Theme,
    blur: f64,
) -> Option<(cairo::ImageSurface, f64)> {
    let games_length = look.compute_games_length(state);
    let (width, height) = if look.vertical {
        (width, height + games_length)
    } else {
        (width + games_length, height)
    };
    let radius = (blur * BLUR_MAX / 5.0).round() as i32;
    let padding = radius * 3;
    let mut surface = cairo::ImageSurface::create(
        cairo::Format::ARgb32,
        width + 2 * padding,
        height + 2 * padding,
    )
    .ok()?;
    {
        let context = cairo::Context::new(&surface).ok()?;
        context.translate(padding as f64, padding as f64);
        regular(&context, area, center, look, state, motion, theme);
    }
    box_blur(&mut surface, radius);
    let context = cairo::Context::new(&surface).ok()?;
    context.set_operator(cairo::Operator::Atop);
    context.set_source_rgba(0.0, 0.0, 0.0, 0.1 * blur);
    let _ = context.paint();
    Some((surface, padding as f64))
}

fn regular(
    cr: &cairo::Context,
    area: &Paint,
    center: f64,
    look: &Look,
    state: &State,
    motion: &Motion,
    theme: &crate::ui::theme::Theme,
) {
    cr.push_group();
    set_source(cr, theme.m3.secondary_container);
    for index in 0..look.shown as usize {
        let thickness = motion.thickness[index].get();
        let length = motion.length[index].get();
        if thickness < 0.5 || length < 0.5 {
            continue;
        }
        trace_capsule(
            cr,
            look.place(
                index as f64 * BUTTON + motion.offset[index].get(),
                center - thickness / 2.0,
                length,
                thickness,
            ),
        );
        let _ = cr.fill();
    }
    let _ = cr.pop_group_to_source();
    let _ = cr.paint_with_alpha(BAND_OPACITY);

    let lead = motion.lead.get();
    let trail = motion.trail.get();
    let active = look.place(
        lead.min(trail) * BUTTON + ACTIVE_MARGIN,
        center - ACTIVE_SIZE / 2.0,
        (lead - trail).abs() * BUTTON + ACTIVE_SIZE,
        ACTIVE_SIZE,
    );
    set_source(cr, theme.colors.col_primary);
    trace_capsule(cr, active);
    let _ = cr.fill();

    let state_layer = DRAG_LAYER
        + if motion.is_hovered.get() {
            HOVER_LAYER
        } else {
            0.0
        }
        + if motion.is_pressed.get() {
            PRESS_LAYER
        } else {
            0.0
        };
    let touch_lead = look.compute_cell_offset(motion.touch_lead.get());
    let touch_trail = look.compute_cell_offset(motion.touch_trail.get());
    set_source(
        cr,
        transparentize(theme.colors.col_primary, 1.0 - state_layer as f32),
    );
    trace_capsule(
        cr,
        look.place(
            touch_lead.min(touch_trail) + ACTIVE_MARGIN,
            center - ACTIVE_SIZE / 2.0,
            (touch_lead - touch_trail).abs() + ACTIVE_SIZE,
            ACTIVE_SIZE,
        ),
    );
    let _ = cr.fill();

    marks(cr, center, look, state, motion, theme, None);

    let _ = cr.save();
    trace_capsule(cr, active);
    cr.clip();
    marks(
        cr,
        center,
        look,
        state,
        motion,
        theme,
        Some(colorized(
            theme.colors.col_on_primary,
            theme.colors.col_primary,
            theme.colors.col_on_secondary_container,
        )),
    );
    let _ = cr.restore();

    icons(cr, area, center, look, state, motion, theme);
}

fn colorized(tint: RGBA, source: RGBA, reference: RGBA) -> RGBA {
    let gray = 0.299 * source.red() + 0.587 * source.green() + 0.114 * source.blue();
    let high = reference.red().max(reference.green()).max(reference.blue());
    let low = reference.red().min(reference.green()).min(reference.blue());
    let brightness = 1.0 - (high + low) / 2.0;
    RGBA::new(
        (tint.red() * gray + brightness).min(1.0),
        (tint.green() * gray + brightness).min(1.0),
        (tint.blue() * gray + brightness).min(1.0),
        1.0,
    )
}

fn marks(
    cr: &cairo::Context,
    center: f64,
    look: &Look,
    state: &State,
    motion: &Motion,
    theme: &crate::ui::theme::Theme,
    override_color: Option<RGBA>,
) {
    let extent = if look.vertical { center * 2.0 } else { BAR };
    let group = (state.active - 1).div_euclid(look.shown);
    for index in 0..look.shown {
        let slot = index as usize;
        let id = group * look.shown + index + 1;
        let color = override_color.unwrap_or(if state.occupied_ids.contains(&id) {
            theme.colors.col_on_secondary_container
        } else {
            theme.colors.col_on_layer1_inactive
        });
        let numbers = motion.numbers[slot].get();
        let left = index as f64 * BUTTON;

        if numbers < 0.999 {
            set_source(cr, transparentize(color, numbers as f32));
            let (x, y) = look.point(
                left + center_offset(BUTTON, DOT) + DOT / 2.0,
                center + center_offset(extent, DOT) - extent / 2.0 + DOT / 2.0,
            );
            cr.arc(x, y, DOT / 2.0, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
        if numbers > 0.001 {
            set_source(cr, transparentize(color, 1.0 - numbers as f32));
            let text = look
                .number_map
                .get((id - 1).max(0) as usize)
                .filter(|label| !label.is_empty())
                .cloned()
                .unwrap_or_else(|| id.to_string());
            let size = NUMBER_SIZE
                - (text.chars().count() as f64 - 1.0) * if text == "10" { 0.0 } else { 2.0 };
            let layout = pangocairo::functions::create_layout(cr);
            layout.set_font_description(Some(&text::font(look.font, size, "wght=450")));
            layout.set_text(&text);
            let (text_width, text_height) = layout.pixel_size();
            let (text_along, text_across) = look.point(text_width as f64, text_height as f64);
            let (x, y) = look.point(
                left + center_offset(BUTTON, text_along),
                center + center_offset(extent, text_across) - extent / 2.0,
            );
            cr.move_to(x, y);
            pangocairo::functions::show_layout(cr, &layout);
        }
    }
}

fn center_offset(extent: f64, size: f64) -> f64 {
    ((extent - size) / 2.0).round()
}

fn icons(
    cr: &cairo::Context,
    area: &Paint,
    center: f64,
    look: &Look,
    state: &State,
    motion: &Motion,
    theme: &crate::ui::theme::Theme,
) {
    if !look.show_app_icons {
        return;
    }
    let group = (state.active - 1).div_euclid(look.shown);
    let tint = if theme.m3.is_dark_mode {
        theme.colors.col_on_secondary_container
    } else {
        theme.colors.col_on_primary
    };
    let amount = if look.monochrome_icons { 0.8 } else { 0.5 };

    for index in 0..look.shown {
        let slot = index as usize;
        let alpha = motion.icon_alpha[slot].get();
        if alpha <= 0.002 {
            continue;
        }
        let id = group * look.shown + index + 1;
        let Some(class) = state.classes.get(&id) else {
            continue;
        };
        let Some(surface) = appicon::surface(area, class, ICON_SIZE, tint, amount) else {
            continue;
        };

        let margin = motion.icon_margin[slot].get();
        let (x, y) = look.point(
            (index + 1) as f64 * BUTTON - margin - ICON_SIZE as f64,
            center + BUTTON / 2.0 - margin - ICON_SIZE as f64,
        );

        let _ = cr.save();
        let (center_x, center_icon_y) = (x + ICON_SIZE as f64 / 2.0, y + ICON_SIZE as f64 / 2.0);
        let scale = motion.icon_scale[slot].get();
        cr.translate(center_x, center_icon_y);
        cr.scale(scale, scale);
        cr.translate(-center_x, -center_icon_y);
        cr.arc(
            center_x,
            center_icon_y,
            ICON_SIZE as f64 / 2.0,
            0.0,
            2.0 * PI,
        );
        cr.clip();
        let _ = cr.set_source_surface(&surface, x, y);
        let _ = cr.paint_with_alpha(alpha);
        let _ = cr.restore();
    }
}

#[allow(clippy::too_many_arguments)]
fn special_pill(
    cr: &cairo::Context,
    width: i32,
    height: i32,
    look: &Look,
    state: &State,
    motion: &Motion,
    theme: &crate::ui::theme::Theme,
    blur: f64,
) {
    if blur <= 0.002 {
        return;
    }
    let layout = pangocairo::functions::create_layout(cr);
    layout.set_font_description(Some(&text::font(
        text::Family::Main,
        SPECIAL_TEXT_SIZE,
        "wght=450",
    )));
    layout.set_text(&if look.vertical {
        "S".to_owned()
    } else {
        format_special_label(&state.special)
    });
    if state.has_games && !look.vertical {
        layout.set_width((width - ACTIVE_SIZE as i32) * pango::SCALE);
        layout.set_ellipsize(pango::EllipsizeMode::End);
    }
    let (text_width, text_height) = layout.pixel_size();

    motion.special_length.to(if look.vertical {
        BUTTON * SPECIAL_VERTICAL_SHARE.min(look.shown as f64)
    } else {
        text_width as f64 + ACTIVE_SIZE
    });
    let length = look.fit_special_length(state, motion.special_length.get().max(ACTIVE_SIZE));
    let scale = 0.8 + 0.2 * blur;
    let (center_x, center_y) = (width as f64 / 2.0, height as f64 / 2.0);
    let (center_along, center_across) = look.point(center_x, center_y);

    let _ = cr.save();
    cr.translate(center_x, center_y);
    cr.scale(scale, scale);
    cr.translate(-center_x, -center_y);

    cr.push_group();
    set_source(cr, theme.colors.col_primary);
    trace_capsule(
        cr,
        look.place(
            center_along - length / 2.0,
            center_across - ACTIVE_SIZE / 2.0,
            length,
            ACTIVE_SIZE,
        ),
    );
    let _ = cr.fill();

    set_source(cr, theme.colors.col_on_primary);
    cr.move_to(
        center_x - text_width as f64 / 2.0,
        center_y - text_height as f64 / 2.0,
    );
    pangocairo::functions::show_layout(cr, &layout);
    let _ = cr.pop_group_to_source();
    let _ = cr.paint_with_alpha(blur);
    let _ = cr.restore();
}

fn format_special_label(name: &str) -> String {
    name.strip_prefix("proscenio-")
        .unwrap_or(name)
        .replace(['-', '_'], " ")
        .to_uppercase()
}

fn box_blur(surface: &mut cairo::ImageSurface, radius: i32) {
    if radius < 1 {
        return;
    }
    let width = surface.width() as usize;
    let height = surface.height() as usize;
    let stride = surface.stride() as usize;
    let mut scratch = vec![0u8; stride * height];
    {
        let Ok(mut data) = surface.data() else {
            return;
        };
        for _ in 0..3 {
            pass(&data, &mut scratch, width, height, stride, radius, true);
            pass(&scratch, &mut data, width, height, stride, radius, false);
        }
    }
    surface.mark_dirty();
}

#[allow(clippy::too_many_arguments)]
fn pass(
    source: &[u8],
    target: &mut [u8],
    width: usize,
    height: usize,
    stride: usize,
    radius: i32,
    is_horizontal: bool,
) {
    let window = (2 * radius + 1) as u32;
    for row in 0..height {
        for column in 0..width {
            let mut sums = [0u32; 4];
            for step in -radius..=radius {
                let (x, y) = if is_horizontal {
                    (column as i32 + step, row as i32)
                } else {
                    (column as i32, row as i32 + step)
                };
                if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                    continue;
                }
                let pixel_offset = y as usize * stride + x as usize * 4;
                for (channel, sum) in sums.iter_mut().enumerate() {
                    *sum += source[pixel_offset + channel] as u32;
                }
            }
            let pixel_offset = row * stride + column * 4;
            for (channel, sum) in sums.iter().enumerate() {
                target[pixel_offset + channel] = (sum / window) as u8;
            }
        }
    }
}

fn trace_capsule(cr: &cairo::Context, (x, y, width, height): (f64, f64, f64, f64)) {
    let radius = width.min(height) / 2.0;
    cr.new_sub_path();
    if width >= height {
        cr.arc(x + width - radius, y + radius, radius, -PI / 2.0, PI / 2.0);
        cr.arc(x + radius, y + radius, radius, PI / 2.0, 3.0 * PI / 2.0);
    } else {
        cr.arc(x + radius, y + height - radius, radius, 0.0, PI);
        cr.arc(x + radius, y + radius, radius, PI, 2.0 * PI);
    }
    cr.close_path();
}

fn set_source(cr: &cairo::Context, color: RGBA) {
    cr.set_source_rgba(
        color.red() as f64,
        color.green() as f64,
        color.blue() as f64,
        color.alpha() as f64,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_special_workspace_label_is_upper_case_without_the_proscenio_prefix() {
        for (name, label) in [
            ("proscenio-games", "GAMES"),
            ("magic", "MAGIC"),
            ("my-notes", "MY NOTES"),
            ("scratch_pad", "SCRATCH PAD"),
            ("proscenio", "PROSCENIO"),
        ] {
            assert_eq!(format_special_label(name), label);
        }
    }

    #[test]
    fn a_blur_pass_fades_content_at_the_edge_into_transparency() {
        let mut source = vec![0u8; 5 * 4];
        source[..4].copy_from_slice(&[255; 4]);
        let mut target = vec![0u8; 5 * 4];
        pass(&source, &mut target, 5, 1, 5 * 4, 1, true);
        assert_eq!(&target[..8], &[85, 85, 85, 85, 85, 85, 85, 85]);
    }

    fn build_look(shown: i32, is_vertical: bool) -> Look {
        Look {
            shown,
            show_app_icons: false,
            always_show_numbers: false,
            monochrome_icons: false,
            number_map: Vec::new(),
            font: text::Family::Main,
            vertical: is_vertical,
        }
    }

    #[test]
    fn the_games_cell_stands_apart_from_the_last_workspace() {
        let games_state = State {
            has_games: true,
            ..State::default()
        };
        for (is_vertical, size, games_size, games_cell) in [
            (false, (260, 26), (290, 26), (266.0, 2.0, 22.0, 22.0)),
            (true, (26, 260), (26, 290), (2.0, 266.0, 22.0, 22.0)),
        ] {
            let look = build_look(10, is_vertical);
            assert_eq!(look.compute_area_size(&State::default()), size);
            assert_eq!(look.compute_area_size(&games_state), games_size);
            assert_eq!(look.place_games_cell(13.0, ACTIVE_SIZE), games_cell);
            assert!(look.is_games_cell(&games_state, 10));
            assert!(!look.is_games_cell(&games_state, 9));
            assert!(!look.is_games_cell(&State::default(), 10));
            for (along, index) in [(0.0, 0), (259.9, 9), (260.0, 10), (264.0, 10), (289.9, 10)] {
                assert_eq!(look.find_cell(along), index, "{along}");
            }
            for (index, offset) in [(0.0, 0.0), (9.0, 234.0), (9.5, 249.0), (10.0, 264.0)] {
                assert_eq!(look.compute_cell_offset(index), offset, "{index}");
            }
        }
    }

    #[test]
    fn the_special_pill_stays_on_the_workspace_cells_while_the_games_cell_is_shown() {
        let look = build_look(3, false);
        let games_state = State {
            has_games: true,
            ..State::default()
        };
        assert_eq!(look.fit_special_length(&games_state, 200.0), 78.0);
        assert_eq!(look.fit_special_length(&games_state, 60.0), 60.0);
        assert_eq!(look.fit_special_length(&State::default(), 200.0), 200.0);
    }

    #[test]
    fn the_games_cell_is_filled_only_on_the_monitor_that_shows_the_games_workspace() {
        let build_monitor = |name: &str, special_name: &str| {
            serde_json::json!({
                "name": name,
                "activeWorkspace": {"id": 1, "name": "1"},
                "specialWorkspace": {"address": "", "type": "", "name": special_name},
            })
        };
        let snapshot = Snapshot {
            monitors: Some(vec![
                build_monitor("DP-1", "special:proscenio-games"),
                build_monitor("DP-2", "special:magic"),
                build_monitor("DP-3", ""),
            ]),
            ..Snapshot::default()
        };
        for (monitor, is_shown) in [("DP-1", true), ("DP-2", false), ("DP-3", false)] {
            let state = Rc::new(RefCell::new(State::default()));
            refresh(&state, &snapshot, monitor);
            assert_eq!(
                state.borrow().is_games_workspace_shown(),
                is_shown,
                "{monitor}"
            );
        }
    }

    #[test]
    fn a_workspace_is_occupied_on_every_monitor_exactly_while_it_holds_windows() {
        let snapshot = Snapshot {
            monitors: Some(vec![
                serde_json::json!({"name": "DP-1", "activeWorkspace": {"id": 1}}),
                serde_json::json!({"name": "DP-2", "activeWorkspace": {"id": 2}}),
            ]),
            workspaces: Some(vec![
                serde_json::json!({"id": 1, "windows": 3}),
                serde_json::json!({"id": 2, "windows": 0}),
            ]),
            ..Default::default()
        };
        for monitor in ["DP-1", "DP-2"] {
            let state = Rc::new(RefCell::new(State::default()));
            refresh(&state, &snapshot, monitor);
            assert_eq!(state.borrow().occupied_ids, HashSet::from([1]), "{monitor}");
        }
    }
}
