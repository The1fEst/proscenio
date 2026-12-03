use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use super::layouts::{Key, Kind, Shape};
use crate::core::scope::Scope;
use crate::platform::system::ydotool::{SHIFT_KEYS, Shift, Ydotool};
use crate::services::hardware::xkb::{LockKey, Xkb};
use crate::ui::theme::{SharedTheme, pixel_size, rounding, transparentize};
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::ripple::{Look, RippleButton};
use crate::ui::widgets::layout::centered::Centered;

const BASE: f64 = 45.0;
const EVDEV_OFFSET: u32 = 8;
const CAPS_WINDOW: Duration = Duration::from_millis(300);

pub struct OskKey {
    pub button: RippleButton,
    label: gtk4::Label,
    key: &'static Key,
    ydotool: Ydotool,
    xkb: Xkb,
    is_latched: Cell<bool>,
    has_caps_started: Cell<bool>,
    can_caps: Cell<bool>,
    caps_timer: RefCell<Option<glib::SourceId>>,
}

impl OskKey {
    pub fn new(
        theme: &SharedTheme,
        key: &'static Key,
        ydotool: &Ydotool,
        xkb: &Xkb,
        scope: &Scope,
    ) -> Rc<Self> {
        let button = RippleButton::new(theme);
        let is_empty_key = key.shape == Shape::Empty;
        button.set_look(Look {
            background: if is_empty_key {
                |theme| transparentize(theme.colors.col_layer1, 1.0)
            } else {
                |theme| theme.colors.col_layer1
            },
            ..Look::default()
        });
        button.set_radius(rounding::SMALL as f64);
        let (width, height) = multipliers(key.shape);
        button.set_size_request(
            (BASE * width).round() as i32,
            (BASE * height).round() as i32,
        );
        button.set_hexpand(matches!(key.shape, Shape::Space | Shape::Expand));
        button.set_sensitive(!is_empty_key);

        let label = match icon(key) {
            Some(name) => text::symbol(name, pixel_size::HUGE as f64),
            None => text::styled_sized(
                key.label,
                if key.shape == Shape::Fn {
                    pixel_size::SMALL
                } else {
                    pixel_size::LARGE
                },
            ),
        };
        button.set_content(&Centered::new(&label), 0, 0);

        let osk_key = Rc::new(OskKey {
            button: button.clone(),
            label,
            key,
            ydotool: ydotool.clone(),
            xkb: xkb.clone(),
            is_latched: Cell::new(false),
            has_caps_started: Cell::new(false),
            can_caps: Cell::new(false),
            caps_timer: RefCell::new(None),
        });
        button.connect_down({
            let osk_key = Rc::downgrade(&osk_key);
            move || {
                if let Some(osk_key) = osk_key.upgrade() {
                    osk_key.down();
                }
            }
        });
        button.connect_release({
            let osk_key = Rc::downgrade(&osk_key);
            move || {
                if let Some(osk_key) = osk_key.upgrade() {
                    osk_key.release();
                }
            }
        });
        scope.keep(ydotool.subscribe({
            let osk_key = Rc::downgrade(&osk_key);
            move || {
                let Some(osk_key) = osk_key.upgrade() else {
                    return;
                };
                if osk_key.is_shift() && osk_key.ydotool.shift() == Shift::Off {
                    osk_key.has_caps_started.set(false);
                }
                osk_key.show();
            }
        }));
        if key.is_character {
            scope.keep(xkb.subscribe({
                let osk_key = Rc::downgrade(&osk_key);
                move || {
                    if let Some(osk_key) = osk_key.upgrade() {
                        osk_key.show();
                    }
                }
            }));
            scope.keep(xkb.on_lock_change({
                let osk_key = Rc::downgrade(&osk_key);
                move |key| {
                    if let (LockKey::Caps, Some(osk_key)) = (key, osk_key.upgrade()) {
                        osk_key.show();
                    }
                }
            }));
        }
        osk_key.show();
        osk_key
    }

    fn is_shift(&self) -> bool {
        self.key.kind != Kind::Spacer && SHIFT_KEYS.contains(&self.key.code)
    }

    fn is_toggled(&self) -> bool {
        if self.is_shift() {
            self.ydotool.shift() != Shift::Off
        } else {
            self.is_latched.get()
        }
    }

    fn show(&self) {
        let is_toggled = self.is_toggled();
        self.button.set_toggled(is_toggled);
        text::set_color(
            &self.label,
            if is_toggled {
                "m3onPrimary"
            } else {
                "colOnLayer1"
            },
        );
        if icon(self.key).is_some() {
            return;
        }
        let key = self.key;
        if key.is_character {
            let is_shifted = self.ydotool.shift() != Shift::Off;
            self.label
                .set_text(&self.character_label(is_shifted).unwrap_or_default());
            return;
        }
        let label_text = match self.ydotool.shift() {
            Shift::Locked => key.caps.or(key.shift).unwrap_or(key.label),
            Shift::On => key.shift.unwrap_or(key.label),
            Shift::Off => key.label,
        };
        self.label.set_text(label_text);
    }

    fn character_label(&self, is_shifted: bool) -> Option<String> {
        let entries =
            gdk::Display::default()?.map_keycode(u32::from(self.key.code) + EVDEV_OFFSET)?;
        let entries: Vec<(i32, i32, gdk::Key)> = entries
            .into_iter()
            .map(|(keymap_key, keyval)| (keymap_key.group(), keymap_key.level(), keyval))
            .collect();
        pick_label(
            &entries,
            self.xkb.current_index.get() as i32,
            is_shifted,
            self.xkb.is_lock_on(LockKey::Caps),
        )
    }

    fn down(&self) {
        self.ydotool.press(self.key.code);
        if self.is_shift() && self.ydotool.shift() == Shift::Off {
            self.ydotool.set_shift(Shift::On);
        }
    }

    fn release(self: &Rc<Self>) {
        if self.key.kind == Kind::Normal {
            self.ydotool.release(self.key.code);
            if self.ydotool.shift() == Shift::On {
                self.ydotool.release_shift_keys();
            }
        } else if self.is_shift() {
            match self.ydotool.shift() {
                Shift::On if !self.has_caps_started.get() => self.wait_for_caps(),
                Shift::On if self.can_caps.get() => self.ydotool.set_shift(Shift::Locked),
                Shift::On | Shift::Locked => self.ydotool.release_shift_keys(),
                Shift::Off => {}
            }
        } else if self.key.kind == Kind::Modkey {
            self.is_latched.set(!self.is_latched.get());
            if !self.is_latched.get() {
                self.ydotool.release(self.key.code);
            }
            self.show();
        }
    }

    fn wait_for_caps(self: &Rc<Self>) {
        self.has_caps_started.set(true);
        self.can_caps.set(true);
        let osk_key = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(CAPS_WINDOW, move || {
            if let Some(osk_key) = osk_key.upgrade() {
                osk_key.caps_timer.take();
                osk_key.can_caps.set(false);
            }
        });
        if let Some(previous) = self.caps_timer.replace(Some(timer)) {
            previous.remove();
        }
    }
}

impl Drop for OskKey {
    fn drop(&mut self) {
        if let Some(timer) = self.caps_timer.take() {
            timer.remove();
        }
    }
}

fn find_level(is_shifted: bool, is_caps_on: bool, is_letter: bool) -> i32 {
    i32::from(is_shifted != (is_caps_on && is_letter))
}

fn pick_label(
    entries: &[(i32, i32, gdk::Key)],
    group: i32,
    is_shifted: bool,
    is_caps_on: bool,
) -> Option<String> {
    let find = |group: i32, level: i32| {
        entries
            .iter()
            .find(|(entry_group, entry_level, _)| *entry_group == group && *entry_level == level)
            .and_then(|(_, _, keyval)| keyval_label(*keyval))
    };
    let group = if entries
        .iter()
        .any(|(entry_group, ..)| *entry_group == group)
    {
        group
    } else {
        0
    };
    let is_letter = entries
        .iter()
        .find(|(entry_group, entry_level, _)| *entry_group == group && *entry_level == 0)
        .is_some_and(|(_, _, keyval)| keyval.to_lower() != keyval.to_upper());
    let level = find_level(is_shifted, is_caps_on, is_letter);
    find(group, level).or_else(|| find(group, 0))
}

fn keyval_label(keyval: gdk::Key) -> Option<String> {
    let dead = match keyval {
        gdk::Key::dead_grave => '`',
        gdk::Key::dead_acute => '´',
        gdk::Key::dead_circumflex => '^',
        gdk::Key::dead_tilde => '~',
        gdk::Key::dead_diaeresis => '¨',
        _ => return keyval.to_unicode().map(String::from),
    };
    Some(dead.to_string())
}

fn icon(key: &Key) -> Option<&'static str> {
    match key.label.to_lowercase().as_str() {
        "backspace" => Some("backspace"),
        "enter" | "return" => Some("subdirectory_arrow_left"),
        _ => None,
    }
}

fn multipliers(shape: Shape) -> (f64, f64) {
    match shape {
        Shape::Fn => (1.0, 0.7),
        Shape::Tab => (1.6, 1.0),
        Shape::Shift => (2.5, 1.0),
        Shape::Control => (1.3, 1.0),
        _ => (1.0, 1.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<(i32, i32, gdk::Key)> {
        vec![
            (0, 0, gdk::Key::a),
            (0, 1, gdk::Key::A),
            (1, 0, gdk::Key::Cyrillic_ef),
            (1, 1, gdk::Key::Cyrillic_EF),
        ]
    }

    #[test]
    fn the_label_follows_the_group_and_the_level() {
        let cases = [
            (0, false, Some("a")),
            (0, true, Some("A")),
            (1, false, Some("ф")),
            (1, true, Some("Ф")),
            (5, true, Some("A")),
        ];
        for (group, is_shifted, expected) in cases {
            assert_eq!(
                pick_label(&entries(), group, is_shifted, false).as_deref(),
                expected,
                "group {group}, shifted {is_shifted}"
            );
        }
    }

    #[test]
    fn caps_lock_only_flips_letters() {
        let digit = vec![(0, 0, gdk::Key::_1), (0, 1, gdk::Key::exclam)];
        let cases = [
            (&entries(), false, false, "a"),
            (&entries(), false, true, "A"),
            (&entries(), true, true, "a"),
            (&entries(), true, false, "A"),
            (&digit, false, true, "1"),
            (&digit, true, true, "!"),
        ];
        for (entries, is_shifted, is_caps_on, expected) in cases {
            assert_eq!(
                pick_label(entries, 0, is_shifted, is_caps_on).as_deref(),
                Some(expected),
                "shifted {is_shifted}, caps {is_caps_on}"
            );
        }
    }

    #[test]
    fn a_missing_level_falls_back_to_the_base_level() {
        let entries = vec![(0, 0, gdk::Key::_1)];
        assert_eq!(pick_label(&entries, 0, true, false).as_deref(), Some("1"));
        assert_eq!(pick_label(&[], 0, false, false), None);
    }

    #[test]
    fn dead_keys_show_their_accent() {
        assert_eq!(keyval_label(gdk::Key::dead_acute).as_deref(), Some("´"));
        assert_eq!(keyval_label(gdk::Key::VoidSymbol), None);
    }
}
