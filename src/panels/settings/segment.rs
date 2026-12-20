use gtk4::glib;
use gtk4::graphene;
use gtk4::gsk;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::ui::anim::{EXPRESSIVE_EFFECTS, EXPRESSIVE_FAST, Tween};
use crate::ui::theme::{SharedTheme, transparentize};
use crate::ui::widgets::display::paint::Paint;
use crate::ui::widgets::layout::group::pointer_cursor;

pub const GAP: i32 = 2;
const INNER_RADIUS: f64 = 4.0;
const HOVER_RADIUS: f64 = 12.0;
const OUTER_RADIUS: f64 = 16.0;
const HOVER_OPACITY: f64 = 0.08;
const PRESSED_OPACITY: f64 = 0.15;
const FILL_MILLIS: f64 = 200.0;
const SHAPE_MILLIS: f64 = 350.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Position {
    Only,
    First,
    Middle,
    Last,
}

impl Position {
    pub fn from_index(index: usize, count: usize) -> Self {
        match (index == 0, index + 1 == count) {
            (true, true) => Position::Only,
            (true, false) => Position::First,
            (false, true) => Position::Last,
            (false, false) => Position::Middle,
        }
    }

    fn corner_radii(self, state_radius: f64) -> (f64, f64) {
        let state_radius = state_radius.clamp(0.0, OUTER_RADIUS);
        let top = match self {
            Position::Only | Position::First => OUTER_RADIUS,
            Position::Middle | Position::Last => state_radius,
        };
        let bottom = match self {
            Position::Only | Position::Last => OUTER_RADIUS,
            Position::Middle | Position::First => state_radius,
        };
        (top, bottom)
    }
}

type FillHandler = Box<dyn Fn(f64)>;

pub struct Segment {
    pub widget: gtk4::Overlay,
    background: Paint,
    position: Position,
    fill: Cell<Tween>,
    state_layer: Cell<Tween>,
    radius: Cell<Tween>,
    is_hovered: Cell<bool>,
    is_down: Cell<bool>,
    is_selected: Cell<bool>,
    is_focused: Cell<bool>,
    is_ticking: Cell<bool>,
    on_fill: RefCell<Option<FillHandler>>,
    theme: SharedTheme,
}

impl Segment {
    pub fn new(
        theme: &SharedTheme,
        position: Position,
        content: &impl IsA<gtk4::Widget>,
    ) -> Rc<Self> {
        let background = Paint::new(|_, _, _| {});
        let widget = gtk4::Overlay::new();
        widget.set_child(Some(&background));
        widget.add_overlay(content);
        widget.set_measure_overlay(content, true);
        pointer_cursor(widget.upcast_ref());

        let segment = Rc::new(Segment {
            widget: widget.clone(),
            background: background.clone(),
            position,
            fill: Cell::new(Tween::new(0.0, FILL_MILLIS, EXPRESSIVE_EFFECTS)),
            state_layer: Cell::new(Tween::new(0.0, FILL_MILLIS, EXPRESSIVE_EFFECTS)),
            radius: Cell::new(Tween::new(INNER_RADIUS, SHAPE_MILLIS, EXPRESSIVE_FAST)),
            is_hovered: Cell::new(false),
            is_down: Cell::new(false),
            is_selected: Cell::new(false),
            is_focused: Cell::new(false),
            is_ticking: Cell::new(false),
            on_fill: RefCell::new(None),
            theme: theme.clone(),
        });

        let motion_controller = gtk4::EventControllerMotion::new();
        motion_controller.connect_enter({
            let segment = Rc::downgrade(&segment);
            move |_, _, _| {
                if let Some(segment) = segment.upgrade() {
                    segment.is_hovered.set(true);
                    segment.restyle(true);
                }
            }
        });
        motion_controller.connect_leave({
            let segment = Rc::downgrade(&segment);
            move |_| {
                if let Some(segment) = segment.upgrade() {
                    segment.is_hovered.set(false);
                    segment.restyle(true);
                }
            }
        });
        widget.add_controller(motion_controller);

        let focus_controller = gtk4::EventControllerFocus::new();
        focus_controller.connect_enter({
            let segment = Rc::downgrade(&segment);
            move |_| {
                if let Some(segment) = segment.upgrade() {
                    segment.is_focused.set(true);
                    segment.restyle(true);
                }
            }
        });
        focus_controller.connect_leave({
            let segment = Rc::downgrade(&segment);
            move |_| {
                if let Some(segment) = segment.upgrade() {
                    segment.is_focused.set(false);
                    segment.restyle(true);
                }
            }
        });
        widget.add_controller(focus_controller);

        let click = gtk4::GestureClick::new();
        click.set_button(gtk4::gdk::BUTTON_PRIMARY);
        click.connect_pressed({
            let segment = Rc::downgrade(&segment);
            move |_, _, _, _| {
                if let Some(segment) = segment.upgrade() {
                    segment.is_down.set(true);
                    segment.restyle(true);
                }
            }
        });
        click.connect_released({
            let segment = Rc::downgrade(&segment);
            move |_, _, _, _| {
                if let Some(segment) = segment.upgrade() {
                    segment.is_down.set(false);
                    segment.restyle(true);
                }
            }
        });
        click.connect_cancel({
            let segment = Rc::downgrade(&segment);
            move |_, _| {
                if let Some(segment) = segment.upgrade() {
                    segment.is_down.set(false);
                    segment.restyle(true);
                }
            }
        });
        widget.add_controller(click);

        background.set_draw({
            let segment = Rc::downgrade(&segment);
            move |snapshot, width, height| {
                if let Some(segment) = segment.upgrade() {
                    segment.draw(snapshot, width, height);
                }
            }
        });
        segment.restyle(false);
        segment
    }

    pub fn connect_fill(&self, action: impl Fn(f64) + 'static) {
        self.on_fill.replace(Some(Box::new(action)));
    }

    pub fn set_selected(self: &Rc<Self>, is_selected: bool) {
        if self.is_selected.replace(is_selected) == is_selected {
            return;
        }
        self.restyle(true);
    }

    fn restyle(self: &Rc<Self>, should_animate: bool) {
        let now = self.now();
        let should_animate = should_animate && self.background.is_mapped();
        let is_emphasized = self.is_selected.get() || self.is_down.get() || self.is_focused.get();
        let radius = if is_emphasized {
            OUTER_RADIUS
        } else if self.is_hovered.get() {
            HOVER_RADIUS
        } else {
            INNER_RADIUS
        };
        let opacity = if self.is_down.get() {
            PRESSED_OPACITY
        } else if self.is_hovered.get() {
            HOVER_OPACITY
        } else {
            0.0
        };
        let fill = if self.is_selected.get() { 1.0 } else { 0.0 };
        retarget(&self.radius, radius, now, should_animate);
        retarget(&self.state_layer, opacity, now, should_animate);
        retarget(&self.fill, fill, now, should_animate);
        self.report_fill(now);
        self.background.queue_draw();
        if self.is_ticking.replace(true) {
            return;
        }
        let segment = Rc::downgrade(self);
        self.background.add_tick_callback(move |background, clock| {
            let Some(segment) = segment.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let now = clock.frame_time();
            background.queue_draw();
            segment.report_fill(now);
            let is_running = segment.fill.get().is_running(now)
                || segment.state_layer.get().is_running(now)
                || segment.radius.get().is_running(now);
            if is_running {
                return glib::ControlFlow::Continue;
            }
            segment.is_ticking.set(false);
            glib::ControlFlow::Break
        });
    }

    fn report_fill(&self, now: i64) {
        if let Some(on_fill) = self.on_fill.borrow().as_ref() {
            on_fill(self.fill.get().value(now));
        }
    }

    fn now(&self) -> i64 {
        self.background
            .frame_clock()
            .map(|clock| clock.frame_time())
            .unwrap_or_else(glib::monotonic_time)
    }

    fn draw(&self, snapshot: &gtk4::Snapshot, width: f32, height: f32) {
        let now = self.now();
        let (top, bottom) = self.position.corner_radii(self.radius.get().value(now));
        let rect = graphene::Rect::new(0.0, 0.0, width, height);
        let corner = |radius: f64| graphene::Size::new(radius as f32, radius as f32);
        let shape = gsk::RoundedRect::new(
            rect,
            corner(top),
            corner(top),
            corner(bottom),
            corner(bottom),
        );
        let theme = self.theme.borrow();
        let fill = self.fill.get().value(now).clamp(0.0, 1.0) as f32;
        let state_layer = self.state_layer.get().value(now).clamp(0.0, 1.0) as f32;
        snapshot.push_rounded_clip(&shape);
        snapshot.append_color(&theme.m3.surface_container, &rect);
        snapshot.append_color(
            &transparentize(theme.colors.col_secondary_container, 1.0 - fill),
            &rect,
        );
        snapshot.append_color(
            &transparentize(theme.m3.on_surface, 1.0 - state_layer),
            &rect,
        );
        snapshot.pop();
    }
}

fn retarget(tween: &Cell<Tween>, target: f64, now: i64, should_animate: bool) {
    let mut value = tween.get();
    if should_animate {
        value.retarget(target, now);
    } else {
        value.jump(target);
    }
    tween.set(value);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ends_of_a_group_keep_large_outer_corners_in_every_state() {
        let cases = [
            (Position::Only, INNER_RADIUS, (16.0, 16.0)),
            (Position::First, INNER_RADIUS, (16.0, 4.0)),
            (Position::Middle, INNER_RADIUS, (4.0, 4.0)),
            (Position::Last, INNER_RADIUS, (4.0, 16.0)),
            (Position::First, HOVER_RADIUS, (16.0, 12.0)),
            (Position::Middle, HOVER_RADIUS, (12.0, 12.0)),
            (Position::Last, OUTER_RADIUS, (16.0, 16.0)),
            (Position::Middle, 40.0, (16.0, 16.0)),
            (Position::Middle, -3.0, (0.0, 0.0)),
        ];
        for (position, state_radius, expected) in cases {
            assert_eq!(
                position.corner_radii(state_radius),
                expected,
                "{position:?} {state_radius}"
            );
        }
    }

    #[test]
    fn a_position_follows_the_index_in_a_list() {
        let cases = [
            (0, 1, Position::Only),
            (0, 3, Position::First),
            (1, 3, Position::Middle),
            (2, 3, Position::Last),
        ];
        for (index, count, expected) in cases {
            assert_eq!(
                Position::from_index(index, count),
                expected,
                "{index} of {count}"
            );
        }
    }
}
