use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4_layer_shell::{KeyboardMode, Layer, LayerShell};

use crate::core::listeners::{Listeners, Subscription, Unsubscribe};
use crate::platform::wayland::grab::{self, Grab};

#[derive(Debug, PartialEq, Eq)]
pub struct Placement {
    pub is_visible: bool,
    pub holds_reserve: bool,
    pub is_overlaid: bool,
}

impl Placement {
    pub fn layer(&self) -> Layer {
        if self.is_overlaid {
            Layer::Overlay
        } else {
            Layer::Top
        }
    }
}

pub fn plan_placement(is_open: bool, is_covered: bool, is_revealed: bool) -> Placement {
    Placement {
        is_visible: is_revealed || (is_open && !is_covered),
        holds_reserve: is_open && is_covered,
        is_overlaid: is_revealed && (is_covered || !is_open),
    }
}

pub fn compute_dock_margin(
    placement: &Placement,
    is_revealed: bool,
    bar_zone_below: i32,
    is_bar_reserving: bool,
) -> i32 {
    if is_revealed && (placement.is_overlaid || !is_bar_reserving) {
        bar_zone_below
    } else {
        0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Dock,
    Bar,
}

struct Member {
    id: u64,
    connector: String,
    role: Role,
    window: glib::WeakRef<gtk4::ApplicationWindow>,
}

struct Focus {
    grab: Rc<Grab>,
    grab_window: glib::WeakRef<gtk4::ApplicationWindow>,
    keyboard_modes: Vec<(gtk4::ApplicationWindow, KeyboardMode)>,
    persistent_surfaces: Vec<gdk::Surface>,
}

#[derive(Default)]
struct Inner {
    revealed_connector: RefCell<Option<String>>,
    members: RefCell<Vec<Member>>,
    next_id: Cell<u64>,
    focus: RefCell<Option<Focus>>,
    listeners: Listeners,
}

impl Inner {
    fn is_revealed(&self, connector: &str) -> bool {
        self.revealed_connector.borrow().as_deref() == Some(connector)
    }

    fn end(&self) {
        if self.revealed_connector.take().is_none() {
            return;
        }
        self.release_focus();
        self.listeners.notify();
    }

    fn release_focus(&self) {
        let Some(focus) = self.focus.take() else {
            return;
        };
        focus.grab.release();
        for surface in &focus.persistent_surfaces {
            grab::remove_persistent(surface);
        }
        for (window, keyboard_mode) in focus.keyboard_modes {
            let is_member = self
                .members
                .borrow()
                .iter()
                .any(|member| member.window.upgrade().as_ref() == Some(&window));
            if is_member {
                window.set_keyboard_mode(keyboard_mode);
            }
        }
    }

    fn find_open_menu(&self) -> Option<gtk4::Popover> {
        self.members
            .borrow()
            .iter()
            .filter(|member| self.is_revealed(&member.connector))
            .filter_map(|member| member.window.upgrade())
            .find_map(|window| find_open_menu_in(window.upcast_ref()))
    }

    fn handle_cleared_grab(inner: &Weak<Inner>) {
        let Some(strong_inner) = inner.upgrade() else {
            return;
        };
        let Some(menu) = strong_inner.find_open_menu() else {
            strong_inner.end();
            return;
        };
        let handler_id: Rc<Cell<Option<glib::SignalHandlerId>>> = Rc::default();
        let new_handler_id = menu.connect_closed({
            let inner = inner.clone();
            let handler_id = handler_id.clone();
            move |menu| {
                if let Some(id) = handler_id.take() {
                    menu.disconnect(id);
                }
                if let Some(inner) = inner.upgrade() {
                    BarReveal { inner }.restore_grab();
                }
            }
        });
        handler_id.set(Some(new_handler_id));
    }
}

fn find_open_menu_in(widget: &gtk4::Widget) -> Option<gtk4::Popover> {
    if let Some(popover) = widget.downcast_ref::<gtk4::Popover>()
        && popover.is_autohide()
        && popover.is_visible()
    {
        return Some(popover.clone());
    }
    std::iter::successors(widget.first_child(), gtk4::prelude::WidgetExt::next_sibling)
        .find_map(|child| find_open_menu_in(&child))
}

impl Unsubscribe for Inner {
    fn remove(&self, id: u64) {
        let removed_member = {
            let mut members = self.members.borrow_mut();
            members
                .iter()
                .position(|member| member.id == id)
                .map(|index| members.remove(index))
        };
        if removed_member.is_some_and(|member| self.is_revealed(&member.connector)) {
            self.end();
        }
    }
}

#[derive(Clone, Default)]
pub struct BarReveal {
    inner: Rc<Inner>,
}

impl BarReveal {
    pub fn is_revealed(&self, connector: &str) -> bool {
        self.inner.is_revealed(connector)
    }

    pub fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.inner.listeners.add(listener)
    }

    pub fn register(
        &self,
        connector: &str,
        role: Role,
        window: &gtk4::ApplicationWindow,
    ) -> Subscription {
        let id = self.inner.next_id.get();
        self.inner.next_id.set(id + 1);
        let weak_window = glib::WeakRef::new();
        weak_window.set(Some(window));
        self.inner.members.borrow_mut().push(Member {
            id,
            connector: connector.to_owned(),
            role,
            window: weak_window,
        });
        let key_controller = gtk4::EventControllerKey::new();
        key_controller.connect_key_pressed({
            let inner = Rc::downgrade(&self.inner);
            let connector = connector.to_owned();
            move |_, key, _, _| match inner.upgrade() {
                Some(inner) if key == gdk::Key::Escape && inner.is_revealed(&connector) => {
                    inner.end();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        window.add_controller(key_controller);
        let inner = Rc::downgrade(&self.inner);
        Subscription::new(inner, id)
    }

    pub fn toggle(&self, connector: &str) {
        let was_revealed = self.is_revealed(connector);
        self.inner.end();
        if was_revealed {
            return;
        }
        self.inner
            .revealed_connector
            .replace(Some(connector.to_owned()));
        self.inner.listeners.notify();
        self.take_focus(connector);
    }

    pub fn end(&self) {
        self.inner.end();
    }

    pub fn release_grab(&self) {
        if let Some(focus) = self.inner.focus.borrow().as_ref() {
            focus.grab.release();
        }
    }

    pub fn restore_grab(&self) {
        let focus = self.inner.focus.borrow();
        let Some(focus) = focus.as_ref().filter(|focus| !focus.grab.is_held()) else {
            return;
        };
        let Some(surface) = focus
            .grab_window
            .upgrade()
            .and_then(|window| window.surface())
        else {
            return;
        };
        let inner = Rc::downgrade(&self.inner);
        focus
            .grab
            .hold_after_frame(&surface, move || Inner::handle_cleared_grab(&inner));
    }

    fn take_focus(&self, connector: &str) {
        let mut windows: Vec<(Role, gtk4::ApplicationWindow)> = self
            .inner
            .members
            .borrow()
            .iter()
            .filter(|member| member.connector == connector)
            .filter_map(|member| Some((member.role, member.window.upgrade()?)))
            .collect();
        windows.sort_by_key(|(role, _)| *role);
        let Some((_, grab_window)) = windows.first() else {
            return;
        };
        let Some(grab) = Grab::new(&WidgetExt::display(grab_window)) else {
            return;
        };
        let persistent_surfaces: Vec<gdk::Surface> = windows
            .iter()
            .skip(1)
            .filter_map(|(_, window)| window.surface())
            .collect();
        for surface in &persistent_surfaces {
            grab::add_persistent(surface);
        }
        let weak_window = glib::WeakRef::new();
        weak_window.set(Some(grab_window));
        let keyboard_modes = windows
            .into_iter()
            .map(|(_, window)| {
                let keyboard_mode = window.keyboard_mode();
                window.set_keyboard_mode(KeyboardMode::OnDemand);
                (window, keyboard_mode)
            })
            .collect();
        self.inner.focus.replace(Some(Focus {
            grab,
            grab_window: weak_window,
            keyboard_modes,
            persistent_surfaces,
        }));
        self.restore_grab();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_reveals_one_monitor_at_a_time_until_ended() {
        let bar_reveal = BarReveal::default();
        let change_count = Rc::new(Cell::new(0));
        let _subscription = bar_reveal.subscribe({
            let change_count = change_count.clone();
            move || change_count.set(change_count.get() + 1)
        });
        let list_revealed_states =
            || ["DP-1", "DP-2"].map(|connector| bar_reveal.is_revealed(connector));

        bar_reveal.toggle("DP-1");
        assert_eq!(list_revealed_states(), [true, false]);
        bar_reveal.toggle("DP-2");
        assert_eq!(list_revealed_states(), [false, true]);
        bar_reveal.toggle("DP-2");
        assert_eq!(list_revealed_states(), [false, false]);
        bar_reveal.toggle("DP-1");
        bar_reveal.end();
        assert_eq!(list_revealed_states(), [false, false]);
        let count_after_end = change_count.get();
        bar_reveal.end();
        assert_eq!(change_count.get(), count_after_end);
    }

    #[test]
    fn only_a_surface_over_the_windows_is_on_the_overlay_layer() {
        let choose_layer = |is_open, is_covered, is_revealed| {
            plan_placement(is_open, is_covered, is_revealed).layer()
        };
        assert_eq!(choose_layer(true, true, true), Layer::Overlay);
        assert_eq!(choose_layer(false, false, true), Layer::Overlay);
        assert_eq!(choose_layer(true, false, true), Layer::Top);
        assert_eq!(choose_layer(true, true, false), Layer::Top);
        assert_eq!(choose_layer(true, false, false), Layer::Top);
    }

    #[test]
    fn a_revealed_dock_stays_above_a_bar_at_the_bottom() {
        let compute_margin = |is_covered, is_revealed, bar_zone_below, is_bar_reserving| {
            let placement = plan_placement(true, is_covered, is_revealed);
            compute_dock_margin(&placement, is_revealed, bar_zone_below, is_bar_reserving)
        };
        assert_eq!(compute_margin(true, true, 40, true), 40);
        assert_eq!(compute_margin(false, true, 40, false), 40);
        assert_eq!(compute_margin(false, true, 40, true), 0);
        assert_eq!(compute_margin(false, false, 40, false), 0);
        assert_eq!(compute_margin(true, true, 0, true), 0);
    }

    #[test]
    fn a_revealed_surface_covers_the_windows_without_giving_up_its_reserve() {
        let describe_placement = |is_open, is_covered, is_revealed| {
            let placement = plan_placement(is_open, is_covered, is_revealed);
            (
                placement.is_visible,
                placement.holds_reserve,
                placement.is_overlaid,
            )
        };
        assert_eq!(describe_placement(true, false, false), (true, false, false));
        assert_eq!(describe_placement(true, true, false), (false, true, false));
        assert_eq!(
            describe_placement(false, false, false),
            (false, false, false)
        );
        assert_eq!(
            describe_placement(false, true, false),
            (false, false, false)
        );
        assert_eq!(describe_placement(true, false, true), (true, false, false));
        assert_eq!(describe_placement(true, true, true), (true, true, true));
        assert_eq!(describe_placement(false, false, true), (true, false, true));
        assert_eq!(describe_placement(false, true, true), (true, false, true));
    }
}
