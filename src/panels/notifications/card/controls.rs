use gtk4::gdk;
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use gtk4_layer_shell::{KeyboardMode, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use super::ACTION_HEIGHT;
use crate::core::i18n::tr;
use crate::services::overlay::notifications::{Notification, Notifications, Reply};
use crate::ui::theme::{SharedTheme, pixel_size, rounding};
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::ripple::{Look, RippleButton};
use crate::ui::widgets::layout::centered::Centered;

const ACTION_PADDING: i32 = 15;
const COPY_RESET: Duration = Duration::from_millis(1500);

pub(super) fn actions(
    notification: &Notification,
    notifications: &Notifications,
    theme: &SharedTheme,
    dismiss: Rc<dyn Fn(bool)>,
) -> gtk4::Widget {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
    let has_actions = !notification.actions.is_empty();
    row.set_homogeneous(!has_actions);
    if has_actions {
        row.set_halign(gtk4::Align::Start);
    }
    let is_urgent = notification.urgency == 2;

    let close_button = action_button(theme, None, Some("close"), is_urgent);
    close_button.connect_clicked(move |_| dismiss(false));
    row.append(&close_button);

    for (identifier, label) in &notification.actions {
        let button = action_button(theme, Some(label), None, is_urgent);
        button.connect_clicked({
            let notifications = notifications.clone();
            let id = notification.id;
            let identifier = identifier.clone();
            move |_| notifications.invoke(id, &identifier)
        });
        row.append(&button);
    }

    let copy_button = action_button(theme, None, Some("content_copy"), is_urgent);
    copy_button.connect_clicked({
        let body = notification.body.clone();
        move |button| {
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_text(&body);
            }
            let Some(icon) = button
                .child()
                .and_then(|content_box| content_box.first_child())
                .and_downcast::<gtk4::Label>()
            else {
                return;
            };
            icon.set_text("inventory");
            glib::timeout_add_local_once(COPY_RESET, move || icon.set_text("content_copy"));
        }
    });
    row.append(&copy_button);

    row.upcast()
}

pub(super) fn reply_field(
    notification: &Notification,
    reply: &Reply,
    notifications: &Notifications,
    theme: &SharedTheme,
    reply_fields: &Rc<ReplyFields>,
) -> gtk4::Box {
    let id = notification.id;
    let entry = gtk4::Entry::new();
    entry.add_css_class("notif-reply");
    entry.set_hexpand(true);
    let placeholder = [&reply.placeholder, &reply.label]
        .into_iter()
        .find(|candidate| !candidate.is_empty())
        .cloned()
        .unwrap_or_else(|| tr("Reply"));
    entry.set_placeholder_text(Some(&placeholder));
    let send_button = action_button(theme, None, Some("send"), notification.urgency == 2);

    let field = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
    field.append(&entry);
    field.append(&send_button);

    let submit: Rc<dyn Fn()> = {
        let entry = entry.downgrade();
        let notifications = notifications.clone();
        Rc::new(move || {
            let Some(entry) = entry.upgrade() else {
                return;
            };
            let text = entry.text();
            let text = text.trim();
            if !text.is_empty() {
                notifications.reply(id, text);
            }
        })
    };
    entry.connect_activate({
        let submit = submit.clone();
        move |_| submit()
    });
    send_button.connect_clicked(move |_| submit());
    entry.connect_changed({
        let notifications = notifications.clone();
        move |entry| {
            if !entry.is_mapped() {
                return;
            }
            let text = entry.text();
            if text.is_empty() {
                notifications.drop_draft(id);
            } else {
                notifications.set_draft(id, &text);
            }
        }
    });

    let focus_gesture = gtk4::GestureClick::new();
    focus_gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
    focus_gesture.connect_pressed({
        let reply_fields = reply_fields.clone();
        move |gesture, _, _, _| {
            let window = gesture
                .widget()
                .and_then(|entry| entry.root())
                .and_downcast::<gtk4::Window>();
            if let Some(window) = window {
                reply_fields.raise_keyboard(id, &window);
            }
        }
    });
    entry.add_controller(focus_gesture);

    let focus_controller = gtk4::EventControllerFocus::new();
    focus_controller.connect_leave({
        let entry = entry.downgrade();
        let reply_fields = reply_fields.clone();
        move |_| {
            if entry.upgrade().is_some_and(|entry| entry.text().is_empty()) {
                (reply_fields.on_empty_leave)();
            }
        }
    });
    entry.add_controller(focus_controller);

    let key_controller = gtk4::EventControllerKey::new();
    key_controller.connect_key_pressed({
        let entry = entry.downgrade();
        let reply_fields = reply_fields.clone();
        move |_, key, _, _| {
            let Some(entry) = entry.upgrade().filter(|_| key == gdk::Key::Escape) else {
                return glib::Propagation::Proceed;
            };
            let had_text = !entry.text().is_empty();
            entry.set_text("");
            let was_released = reply_fields.release_keyboard();
            if had_text || was_released {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
    });
    entry.add_controller(key_controller);

    if let Some(text) = notifications.draft(id) {
        entry.set_text(&text);
    }
    reply_fields.register(id, &entry);
    let entry = entry.downgrade();
    field.connect_map({
        let reply_fields = reply_fields.clone();
        move |_| {
            if let Some(entry) = entry.upgrade() {
                reply_fields.restore_focus(id, &entry);
            }
        }
    });
    let reply_fields = reply_fields.clone();
    field.connect_unmap(move |_| reply_fields.release_keyboard_for(id));
    field
}

#[derive(Clone, Copy)]
pub struct ReplyFocus {
    pub id: u32,
    pub is_listed: bool,
    selection_bound: i32,
    cursor_position: i32,
}

pub struct ReplyFields {
    entries: RefCell<Vec<(u32, glib::WeakRef<gtk4::Entry>)>>,
    raised_window: RefCell<Option<(u32, glib::WeakRef<gtk4::Window>)>>,
    kept_focus: Cell<Option<ReplyFocus>>,
    on_empty_leave: Box<dyn Fn()>,
}

impl ReplyFields {
    pub fn new(on_empty_leave: impl Fn() + 'static) -> Rc<Self> {
        Rc::new(ReplyFields {
            entries: RefCell::default(),
            raised_window: RefCell::default(),
            kept_focus: Cell::default(),
            on_empty_leave: Box::new(on_empty_leave),
        })
    }

    pub fn find_focus(&self) -> Option<ReplyFocus> {
        // A field takes the widget focus as it appears, even in a window without the keyboard.
        let (id, entry, _) = self
            .find_focused_entry()
            .filter(|(_, entry, window)| window.is_active() || !entry.text().is_empty())?;
        Some(ReplyFocus {
            id,
            is_listed: true,
            selection_bound: entry.property("selection-bound"),
            cursor_position: entry.position(),
        })
    }

    fn find_focused_entry(&self) -> Option<(u32, gtk4::Entry, gtk4::Window)> {
        self.entries.borrow().iter().find_map(|(id, entry)| {
            let entry = entry.upgrade()?;
            let window = entry.root().and_downcast::<gtk4::Window>()?;
            let focus = gtk4::prelude::RootExt::focus(&window)?;
            focus.is_ancestor(&entry).then_some((*id, entry, window))
        })
    }

    pub fn keep_focus(&self, focus: Option<ReplyFocus>) {
        self.kept_focus.set(focus);
    }

    fn register(&self, id: u32, entry: &gtk4::Entry) {
        let mut entries = self.entries.borrow_mut();
        entries.retain(|(_, entry)| entry.upgrade().is_some());
        entries.push((id, entry.downgrade()));
    }

    fn restore_focus(&self, id: u32, entry: &gtk4::Entry) {
        match self.kept_focus.get() {
            Some(focus) if focus.id == id => {
                entry.grab_focus_without_selecting();
                entry.select_region(focus.selection_bound, focus.cursor_position);
            }
            Some(_) => {}
            // In an expanded group the field of the oldest notification appears last.
            None if self.find_focused_entry().is_none() => {
                entry.grab_focus_without_selecting();
                entry.set_position(-1);
            }
            None => {}
        }
    }

    fn raise_keyboard(&self, id: u32, window: &gtk4::Window) {
        if !window.is_layer_window() {
            return;
        }
        if window.keyboard_mode() == KeyboardMode::None {
            window.set_keyboard_mode(KeyboardMode::Exclusive);
        } else if self.raised_window.borrow().is_none() {
            return;
        }
        self.raised_window.replace(Some((id, window.downgrade())));
    }

    fn release_keyboard_for(&self, id: u32) {
        let is_raised_for_field = self
            .raised_window
            .borrow()
            .as_ref()
            .is_some_and(|(raised_id, _)| *raised_id == id);
        let is_rebuilt = self
            .kept_focus
            .get()
            .is_some_and(|focus| focus.id == id && focus.is_listed);
        if is_raised_for_field && !is_rebuilt {
            self.release_keyboard();
        }
    }

    fn release_keyboard(&self) -> bool {
        let Some(window) = self
            .raised_window
            .take()
            .and_then(|(_, window)| window.upgrade())
        else {
            return false;
        };
        let was_raised = window.keyboard_mode() != KeyboardMode::None;
        window.set_keyboard_mode(KeyboardMode::None);
        was_raised
    }
}

fn action_button(
    theme: &SharedTheme,
    text: Option<&str>,
    icon: Option<&str>,
    is_urgent: bool,
) -> RippleButton {
    let button = RippleButton::new(theme);
    button.set_radius(rounding::SMALL as f64);
    button.set_size_request(-1, ACTION_HEIGHT);
    button.set_look(if is_urgent {
        Look {
            background: |theme| theme.colors.col_secondary_container,
            hover: |theme| theme.colors.col_secondary_container_hover,
            ripple: |theme| theme.colors.col_secondary_container_active,
            ..Look::default()
        }
    } else {
        Look {
            background: |theme| theme.colors.col_layer4,
            hover: |theme| theme.colors.col_layer4_hover,
            ripple: |theme| theme.colors.col_layer4_active,
            ..Look::default()
        }
    });
    let color = if is_urgent {
        "m3onSurfaceVariant"
    } else {
        "m3onSurface"
    };
    let label = match (text, icon) {
        (Some(text), _) => {
            let label = text::styled(text);
            label.set_ellipsize(pango::EllipsizeMode::End);
            label
        }
        _ => text::symbol(icon.unwrap_or_default(), pixel_size::LARGER as f64),
    };
    text::set_color(&label, color);
    button.set_content(&Centered::new(&label), ACTION_PADDING, 0);
    button
}
