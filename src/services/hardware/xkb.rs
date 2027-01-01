use gtk4::glib;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use crate::core::listeners::{Listeners, Subscription};
use crate::platform::hyprland::hypr::{self, Events};
use crate::platform::hyprland::inputdevices::{self, KernelDevice};
use crate::platform::hyprland::lockkeys;

const BASE_LAYOUTS: &str = "/usr/share/X11/xkb/rules/base.lst";
const SETTLE_DELAY: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockKey {
    Caps,
    Num,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct LockStates {
    is_caps_on: bool,
    is_num_on: bool,
}

impl LockStates {
    fn is_on(self, key: LockKey) -> bool {
        match key {
            LockKey::Caps => self.is_caps_on,
            LockKey::Num => self.is_num_on,
        }
    }
}

type Requester = dyn Fn(&str) -> Option<String>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Layout {
    name: String,
    index: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Keyboard {
    name: String,
    address: String,
    layout_list: String,
    layout: Layout,
    is_main: bool,
    has_switch_option: bool,
}

struct Snapshot {
    keyboards: Vec<Keyboard>,
    layout: Layout,
    input_devices: Vec<KernelDevice>,
}

#[derive(Debug, PartialEq, Eq)]
struct Resolution {
    layout: Layout,
    layout_list: String,
    should_align: bool,
}

#[derive(Clone)]
pub struct Xkb {
    pub layout_codes: Rc<RefCell<Vec<String>>>,
    pub current_name: Rc<RefCell<String>>,
    pub current_code: Rc<RefCell<String>>,
    pub current_index: Rc<Cell<usize>>,
    cached_codes: Rc<RefCell<HashMap<String, String>>>,
    snapshot: Rc<RefCell<Option<Snapshot>>>,
    request: Rc<Requester>,
    read_input_devices: Rc<dyn Fn() -> Vec<KernelDevice>>,
    settle_timer: Rc<RefCell<Option<glib::SourceId>>>,
    lock_states: Rc<Cell<LockStates>>,
    listeners: Rc<Listeners>,
    layout_switch_listeners: Rc<Listeners<String>>,
    lock_listeners: Rc<Listeners<LockKey>>,
}

impl Xkb {
    pub fn new(events: &Events) -> Self {
        let xkb = Xkb::with_sources(hypr::request, inputdevices::read_kernel_devices);
        events
            .subscribe({
                let xkb = xkb.clone();
                move |event, data| match event {
                    "custom" if is_lock_event(data) => xkb.refresh_locks(),
                    "activelayout" if xkb.layout_codes.borrow().len() > 1 => xkb.restart_settle(),
                    "configreloaded" => xkb.restart_settle(),
                    _ => {}
                }
            })
            .detach();
        xkb
    }

    fn with_sources(
        request: impl Fn(&str) -> Option<String> + 'static,
        read_input_devices: impl Fn() -> Vec<KernelDevice> + 'static,
    ) -> Self {
        let xkb = Xkb {
            layout_codes: Rc::new(RefCell::new(Vec::new())),
            current_name: Rc::new(RefCell::new(String::new())),
            current_code: Rc::new(RefCell::new(String::new())),
            current_index: Rc::new(Cell::new(0)),
            cached_codes: Rc::new(RefCell::new(HashMap::new())),
            snapshot: Rc::default(),
            request: Rc::new(request),
            read_input_devices: Rc::new(read_input_devices),
            settle_timer: Rc::new(RefCell::new(None)),
            lock_states: Rc::new(Cell::new(LockStates::default())),
            listeners: Rc::default(),
            layout_switch_listeners: Rc::default(),
            lock_listeners: Rc::default(),
        };
        xkb.fetch_layouts(None);
        xkb.refresh_locks();
        xkb
    }

    fn read_devices(&self) -> Option<Value> {
        serde_json::from_str(&(self.request)("j/devices")?).ok()
    }

    pub fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.listeners.add(listener)
    }

    pub fn on_layout_switch(&self, listener: impl Fn(&str) + 'static) -> Subscription {
        self.layout_switch_listeners
            .add_with(move |name: &String| listener(name))
    }

    pub fn on_lock_change(&self, listener: impl Fn(LockKey) + 'static) -> Subscription {
        self.lock_listeners.add_with(move |key| listener(*key))
    }

    pub fn is_lock_on(&self, key: LockKey) -> bool {
        self.lock_states.get().is_on(key)
    }

    fn refresh_locks(&self) {
        let Some(next_states) = self
            .read_devices()
            .and_then(|devices| read_lock_states(&devices))
        else {
            return;
        };
        let previous_states = self.lock_states.replace(next_states);
        for key in find_changed_locks(previous_states, next_states) {
            self.lock_listeners.notify_with(&key);
        }
    }

    pub fn cycle_layout(&self) {
        self.cycle_layout_by(1);
    }

    pub fn cycle_layout_by(&self, offset: i32) {
        self.fetch_layouts(None);
        let count = self.layout_codes.borrow().len();
        if count <= 1 {
            return;
        }
        let index = find_offset_index(count, self.current_index.get(), offset);
        let reply = self.apply_layout_index(index);
        let keyboard_count = self
            .snapshot
            .borrow()
            .as_ref()
            .map_or(0, |snapshot| snapshot.keyboards.len());
        let is_accepted = reply.is_some_and(|reply| !is_rejected_by_all(&reply, keyboard_count));
        self.fetch_layouts(is_accepted.then_some(index));
    }

    fn apply_layout_index(&self, index: usize) -> Option<String> {
        (self.request)(&format!("switchxkblayout all {index}"))
    }

    fn restart_settle(&self) {
        if let Some(source) = self.settle_timer.borrow_mut().take() {
            source.remove();
        }
        let xkb = self.clone();
        let id = glib::timeout_add_local_once(SETTLE_DELAY, move || {
            xkb.settle_timer.replace(None);
            xkb.fetch_layouts(None);
        });
        self.settle_timer.replace(Some(id));
    }

    fn fetch_layouts(&self, chosen_index: Option<usize>) {
        let Some(devices) = self.read_devices() else {
            return;
        };
        let keyboards = parse_keyboards(&devices);
        let input_devices = (self.read_input_devices)();
        let resolution = {
            let snapshot = self.snapshot.borrow();
            let attached_devices: Vec<&KernelDevice> = input_devices
                .iter()
                .filter(|device| {
                    snapshot
                        .as_ref()
                        .is_some_and(|snapshot| !snapshot.input_devices.contains(device))
                })
                .collect();
            resolve_layout(
                snapshot.as_ref(),
                &keyboards,
                &attached_devices,
                chosen_index,
            )
        };
        let Some(Resolution {
            layout,
            layout_list,
            should_align,
        }) = resolution
        else {
            return;
        };
        let is_switched_by_shell_only = !has_switch_option(&keyboards);
        self.snapshot.replace(Some(Snapshot {
            keyboards,
            layout: layout.clone(),
            input_devices,
        }));
        self.layout_codes
            .replace(layout_list.split(',').map(str::to_owned).collect());
        self.current_index.set(layout.index);
        let previous_name = self.current_name.replace(layout.name.clone());
        if previous_name != layout.name {
            self.update_layout_code();
        }
        if should_align {
            self.apply_layout_index(layout.index);
        }
        if is_layout_switch(&previous_name, &layout.name) {
            self.layout_switch_listeners.notify_with(&layout.name);
        }
        self.announce();
        // Reading back records what the keyboards took, so that the same outside switch made
        // again still shows as a change, and names a chosen layout that no keyboard held yet.
        if should_align && (is_switched_by_shell_only || chosen_index.is_some()) {
            self.fetch_layouts(chosen_index);
        }
    }

    fn update_layout_code(&self) {
        let name = self.current_name.borrow().clone();
        let cached_code = self.cached_codes.borrow().get(&name).cloned();
        let code = cached_code.or_else(|| {
            let code = lookup_code(&name)?;
            self.cached_codes
                .borrow_mut()
                .insert(name.clone(), code.clone());
            Some(code)
        });
        let code = code.or_else(|| {
            self.layout_codes
                .borrow()
                .get(self.current_index.get())
                .cloned()
        });
        self.current_code.replace(code.unwrap_or_default());
    }

    fn announce(&self) {
        self.listeners.notify();
    }
}

fn read_keyboards(devices: &Value) -> Vec<Value> {
    devices
        .get("keyboards")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn find_main_keyboard(keyboards: &[Value]) -> Option<&Value> {
    keyboards
        .iter()
        .find(|keyboard| keyboard.get("main").and_then(Value::as_bool) == Some(true))
        .or_else(|| keyboards.first())
}

fn parse_keyboards(devices: &Value) -> Vec<Keyboard> {
    read_keyboards(devices)
        .iter()
        .map(|keyboard| {
            let text = |field: &str| {
                keyboard
                    .get(field)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            Keyboard {
                name: text("name"),
                address: text("address"),
                layout_list: text("layout"),
                layout: Layout {
                    name: text("active_keymap"),
                    index: read_layout_index(keyboard),
                },
                is_main: keyboard.get("main").and_then(Value::as_bool) == Some(true),
                has_switch_option: text("options")
                    .split(',')
                    .any(|option| option.trim().starts_with("grp:")),
            }
        })
        .collect()
}

fn has_switch_option(keyboards: &[Keyboard]) -> bool {
    keyboards.iter().any(|keyboard| keyboard.has_switch_option)
}

// Hyprland answers with one such line for every keyboard that cannot take the index.
fn is_rejected_by_all(reply: &str, keyboard_count: usize) -> bool {
    reply.matches("layout idx out of range").count() >= keyboard_count
}

// A keyboard with a keymap of its own names a layout outside the list, so the most common name
// wins.
fn find_layout(
    keyboards: &[Keyboard],
    layout_list: &str,
    index: usize,
    previous_name: &str,
) -> Option<Layout> {
    let candidates: Vec<&Keyboard> = keyboards
        .iter()
        .filter(|keyboard| keyboard.layout_list == layout_list && keyboard.layout.index == index)
        .collect();
    candidates
        .iter()
        .max_by_key(|keyboard| {
            let name_count = candidates
                .iter()
                .filter(|candidate| candidate.layout.name == keyboard.layout.name)
                .count();
            (
                name_count,
                keyboard.layout.name == previous_name,
                keyboard.is_main,
            )
        })
        .map(|keyboard| keyboard.layout.clone())
}

// Hyprland gives every new keyboard the first layout and makes it `main` at once, so only a
// keyboard that was already there can tell which layout the user switched to.
fn resolve_layout(
    previous: Option<&Snapshot>,
    keyboards: &[Keyboard],
    attached_devices: &[&KernelDevice],
    chosen_index: Option<usize>,
) -> Option<Resolution> {
    let main_keyboard = keyboards
        .iter()
        .find(|keyboard| keyboard.is_main)
        .or_else(|| keyboards.first())?;
    let Some(previous) = previous else {
        return Some(Resolution {
            layout: main_keyboard.layout.clone(),
            layout_list: main_keyboard.layout_list.clone(),
            should_align: keyboards
                .iter()
                .any(|keyboard| keyboard.layout.name != main_keyboard.layout.name),
        });
    };
    let find_previous_keyboard = |keyboard: &Keyboard| {
        let is_attached = attached_devices
            .iter()
            .any(|device| inputdevices::is_hyprland_name_of(&keyboard.name, device));
        previous.keyboards.iter().find(|previous_keyboard| {
            !is_attached
                && previous_keyboard.name == keyboard.name
                && previous_keyboard.address == keyboard.address
        })
    };
    let mut known_keyboards: Vec<(&Keyboard, &Keyboard)> = keyboards
        .iter()
        .filter_map(|keyboard| Some((keyboard, find_previous_keyboard(keyboard)?)))
        .collect();
    known_keyboards.sort_by_key(|(keyboard, _)| !keyboard.is_main);
    let has_attached_keyboard = known_keyboards.len() < keyboards.len();
    // Aligning a keyboard with another layout list leaves it under a different name at the same
    // index, which is not a switch.
    let switched_keyboard = known_keyboards
        .iter()
        .find(|(keyboard, previous_keyboard)| {
            let was_in_use = previous_keyboard.layout == previous.layout;
            let has_new_index = keyboard.layout.index != previous_keyboard.layout.index
                && keyboard.layout.index != previous.layout.index;
            // Hyprland recreates keyboards after a console switch and may hand one the address it
            // had before, so beside new ones the first layout can mean recreated, not switched.
            let may_be_recreated = has_attached_keyboard && keyboard.layout.index == 0;
            !may_be_recreated
                && keyboard.layout != previous_keyboard.layout
                && keyboard.layout != previous.layout
                && (was_in_use || has_new_index)
        });
    let list_keyboard = known_keyboards
        .first()
        .map_or(main_keyboard, |(keyboard, _)| keyboard);
    let layout_count = list_keyboard.layout_list.split(',').count();
    // Without a `grp:` option only the shell can switch the layout, so a keyboard that differs
    // was not switched by the user.
    let shell_index = chosen_index.or_else(|| {
        (!has_switch_option(keyboards)).then_some(if previous.layout.index < layout_count {
            previous.layout.index
        } else {
            0
        })
    });
    let layout = match (shell_index, switched_keyboard) {
        (Some(index), _) => find_layout(
            keyboards,
            &list_keyboard.layout_list,
            index,
            &previous.layout.name,
        )
        .unwrap_or_else(|| Layout {
            name: previous.layout.name.clone(),
            index,
        }),
        (None, Some((keyboard, _))) => keyboard.layout.clone(),
        (None, None) if previous.layout.index < layout_count => previous.layout.clone(),
        (None, None) => main_keyboard.layout.clone(),
    };
    // A keyboard with a keymap of its own never agrees: asking once per change avoids a loop.
    let should_align = keyboards.iter().any(|keyboard| {
        let is_different = match shell_index {
            Some(index) => keyboard.layout.index != index,
            None => keyboard.layout.name != layout.name,
        };
        is_different
            && (layout != previous.layout
                || find_previous_keyboard(keyboard)
                    .is_none_or(|previous_keyboard| previous_keyboard.layout != keyboard.layout))
    });
    Some(Resolution {
        layout,
        layout_list: list_keyboard.layout_list.clone(),
        should_align,
    })
}

fn read_layout_index(keyboard: &Value) -> usize {
    keyboard
        .get("active_layout_index")
        .and_then(Value::as_u64)
        .unwrap_or_default() as usize
}

fn read_lock_states(devices: &Value) -> Option<LockStates> {
    let keyboards = read_keyboards(devices);
    let keyboard = find_main_keyboard(&keyboards)?;
    let is_on = |field: &str| {
        keyboard
            .get(field)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    Some(LockStates {
        is_caps_on: is_on("capsLock"),
        is_num_on: is_on("numLock"),
    })
}

fn find_changed_locks(previous_states: LockStates, next_states: LockStates) -> Vec<LockKey> {
    [LockKey::Caps, LockKey::Num]
        .into_iter()
        .filter(|key| previous_states.is_on(*key) != next_states.is_on(*key))
        .collect()
}

fn is_layout_switch(previous_name: &str, next_name: &str) -> bool {
    !previous_name.is_empty() && !next_name.is_empty() && previous_name != next_name
}

fn is_lock_event(data: &str) -> bool {
    data == lockkeys::EVENT
}

fn lookup_code(description: &str) -> Option<String> {
    let text = std::fs::read_to_string(BASE_LAYOUTS).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('!') {
            continue;
        }
        let mut words = trimmed.splitn(2, char::is_whitespace);
        let key = words.next()?;
        let rest = words.next().unwrap_or_default().trim_start();
        if rest == description {
            return Some(key.to_owned());
        }
        let mut variant_words = rest.splitn(2, char::is_whitespace);
        let layout = variant_words.next().unwrap_or_default();
        let variant_description = variant_words.next().unwrap_or_default().trim_start();
        if !layout.is_empty() && variant_description == description {
            return Some(format!("{layout}{key}"));
        }
    }
    None
}

fn find_offset_index(count: usize, index: usize, offset: i32) -> usize {
    (index as i64 + i64::from(offset)).rem_euclid(count as i64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    const US: (&str, usize) = ("English (US)", 0);
    const RU: (&str, usize) = ("Russian", 1);

    fn layout((name, index): (&str, usize)) -> Layout {
        Layout {
            name: name.to_owned(),
            index,
        }
    }

    fn keyboard(name: &str, active_layout: (&str, usize)) -> Keyboard {
        Keyboard {
            name: name.to_owned(),
            address: format!("0x{name}"),
            layout_list: "us,ru".to_owned(),
            layout: layout(active_layout),
            is_main: false,
            has_switch_option: true,
        }
    }

    fn main_keyboard(name: &str, active_layout: (&str, usize)) -> Keyboard {
        Keyboard {
            is_main: true,
            ..keyboard(name, active_layout)
        }
    }

    fn input_device(name: &str, number: u32) -> KernelDevice {
        KernelDevice {
            name: name.to_owned(),
            phys: String::new(),
            sysfs_path: format!("/devices/input/input{number}"),
        }
    }

    fn resolve(
        previous_layout: (&str, usize),
        previous_keyboards: &[Keyboard],
        keyboards: &[Keyboard],
        attached_names: &[&str],
    ) -> (Layout, bool) {
        let previous = Snapshot {
            keyboards: previous_keyboards.to_vec(),
            layout: layout(previous_layout),
            input_devices: Vec::new(),
        };
        let attached_devices: Vec<KernelDevice> = attached_names
            .iter()
            .map(|name| input_device(name, 9))
            .collect();
        let resolution = resolve_layout(
            Some(&previous),
            keyboards,
            &attached_devices.iter().collect::<Vec<_>>(),
            None,
        )
        .unwrap();
        (resolution.layout, resolution.should_align)
    }

    #[test]
    fn an_attached_keyboard_does_not_define_the_layout() {
        let previous_keyboards = [main_keyboard("typing", RU)];
        let single_attach_keyboards = [keyboard("typing", RU), main_keyboard("receiver", US)];
        let multiple_attach_keyboards = [
            keyboard("typing", RU),
            keyboard("receiver", US),
            keyboard("receiver-1", US),
            main_keyboard("receiver-keyboard", US),
        ];
        for keyboards in [&single_attach_keyboards[..], &multiple_attach_keyboards[..]] {
            assert_eq!(
                resolve(RU, &previous_keyboards, keyboards, &[]),
                (layout(RU), true),
                "{keyboards:?}"
            );
        }
    }

    #[test]
    fn a_replugged_keyboard_is_attached_under_its_old_name_and_address() {
        let previous_keyboards = [keyboard("typing", RU), keyboard("usb-mouse-1", RU)];
        let keyboards = [keyboard("typing", RU), main_keyboard("usb-mouse-1", US)];
        assert_eq!(
            resolve(RU, &previous_keyboards, &keyboards, &["USB Mouse"]),
            (layout(RU), true)
        );
    }

    #[test]
    fn a_switch_on_a_known_keyboard_wins() {
        let previous_keyboards = [keyboard("typing", RU), main_keyboard("other", RU)];
        let single_switch_keyboards = [keyboard("typing", US), main_keyboard("other", RU)];
        let full_switch_keyboards = [keyboard("typing", US), main_keyboard("other", US)];
        assert_eq!(
            resolve(RU, &previous_keyboards, &single_switch_keyboards, &[]),
            (layout(US), true)
        );
        assert_eq!(
            resolve(RU, &previous_keyboards, &full_switch_keyboards, &[]),
            (layout(US), false)
        );
    }

    #[test]
    fn a_new_gamepad_node_does_not_hide_a_switch_elsewhere() {
        let previous_keyboards = [main_keyboard("typing", RU)];
        let keyboards = [main_keyboard("typing", US)];
        assert_eq!(
            resolve(RU, &previous_keyboards, &keyboards, &["Virtual Gamepad"]),
            (layout(US), false)
        );
    }

    #[test]
    fn a_keyboard_with_its_own_keymap_is_aligned_once_and_never_followed() {
        const OWN_KEYMAP: (&str, usize) = ("English (Virtual)", 0);
        let typing_keyboards = [keyboard("typing", RU)];
        let keyboards = [keyboard("typing", RU), main_keyboard("virtual", OWN_KEYMAP)];
        assert_eq!(
            resolve(RU, &typing_keyboards, &keyboards, &[]),
            (layout(RU), true)
        );
        assert_eq!(
            resolve(RU, &keyboards, &keyboards, &[]),
            (layout(RU), false)
        );
    }

    #[test]
    fn aligning_a_keyboard_with_another_layout_list_is_not_a_switch() {
        const DE: (&str, usize) = ("German", 1);
        let previous_keyboards = [main_keyboard("typing", RU), keyboard("german", US)];
        let keyboards = [main_keyboard("typing", RU), keyboard("german", DE)];
        assert_eq!(
            resolve(RU, &previous_keyboards, &keyboards, &[]),
            (layout(RU), true)
        );
        let keyboards_after_typing = [keyboard("typing", RU), main_keyboard("german", US)];
        assert_eq!(
            resolve(RU, &keyboards, &keyboards_after_typing, &[]),
            (layout(US), true)
        );
    }

    #[test]
    fn startup_adopts_the_layout_of_the_main_keyboard() {
        let keyboards = [keyboard("other", US), main_keyboard("typing", RU)];
        assert_eq!(
            resolve_layout(None, &keyboards, &[], None),
            Some(Resolution {
                layout: layout(RU),
                layout_list: "us,ru".to_owned(),
                should_align: true,
            })
        );
        assert_eq!(resolve_layout(None, &[], &[], None), None);
    }

    #[test]
    fn a_shorter_layout_list_leaves_no_index_outside_it() {
        let previous = Snapshot {
            keyboards: vec![main_keyboard("typing", RU)],
            layout: layout(RU),
            input_devices: Vec::new(),
        };
        let build_short_list_keyboard = |name| Keyboard {
            layout_list: "us".to_owned(),
            ..main_keyboard(name, US)
        };
        for name in ["typing", "replacement"] {
            assert_eq!(
                resolve_layout(
                    Some(&previous),
                    &[build_short_list_keyboard(name)],
                    &[],
                    None
                ),
                Some(Resolution {
                    layout: layout(US),
                    layout_list: "us".to_owned(),
                    should_align: false,
                }),
                "{name}"
            );
        }
    }

    #[test]
    fn an_offset_wraps_around_both_ends_of_the_list() {
        let cases = [
            (3, 0, 1, 1),
            (3, 2, 1, 0),
            (3, 0, -1, 2),
            (3, 2, -1, 1),
            (2, 1, 3, 0),
            (2, 0, -2, 0),
        ];
        for (count, index, offset, expected_index) in cases {
            assert_eq!(
                find_offset_index(count, index, offset),
                expected_index,
                "count {count}, from {index}, offset {offset}"
            );
        }
    }

    const SWITCH_OPTION: &str = "grp:alt_shift_toggle";

    #[derive(Default)]
    struct FakeHyprland {
        layout_list: &'static str,
        options: &'static str,
        layout_indices: Vec<usize>,
        index_after_switch: Option<usize>,
        is_rejecting: bool,
        is_ignoring_switches: bool,
    }

    impl FakeHyprland {
        fn new(options: &'static str, layout_indices: &[usize]) -> Rc<RefCell<Self>> {
            Rc::new(RefCell::new(FakeHyprland {
                layout_list: "us,ru",
                options,
                layout_indices: layout_indices.to_vec(),
                ..FakeHyprland::default()
            }))
        }

        fn reply_to(&mut self, command: &str) -> Option<String> {
            let codes: Vec<&str> = self.layout_list.split(',').collect();
            if let Some(index) = command.strip_prefix("switchxkblayout all ") {
                if self.is_ignoring_switches {
                    return None;
                }
                if self.is_rejecting {
                    return Some(
                        "layout idx out of range of 1\n".repeat(self.layout_indices.len()),
                    );
                }
                let index = self
                    .index_after_switch
                    .take()
                    .unwrap_or(index.parse().unwrap());
                self.layout_indices.fill(index);
                return Some("ok".to_owned());
            }
            let keyboards: Vec<Value> = self
                .layout_indices
                .iter()
                .enumerate()
                .map(|(number, &index)| {
                    let keymap = match codes[index] {
                        "us" => "English (US)",
                        "ru" => "Russian",
                        "de" => "German",
                        _ => "French",
                    };
                    serde_json::json!({
                        "name": format!("keyboard-{number}"),
                        "address": format!("0x{number}"),
                        "layout": self.layout_list,
                        "options": self.options,
                        "active_layout_index": index,
                        "active_keymap": keymap,
                        "main": number + 1 == self.layout_indices.len(),
                    })
                })
                .collect();
            Some(serde_json::json!({ "keyboards": keyboards }).to_string())
        }
    }

    fn fake_xkb(
        hyprland: &Rc<RefCell<FakeHyprland>>,
        input_devices: &Rc<RefCell<Vec<KernelDevice>>>,
    ) -> Xkb {
        let hyprland = hyprland.clone();
        let input_devices = input_devices.clone();
        Xkb::with_sources(
            move |command| hyprland.borrow_mut().reply_to(command),
            move || input_devices.borrow().clone(),
        )
    }

    fn record_layout_switches(xkb: &Xkb) -> (Rc<RefCell<Vec<String>>>, Subscription) {
        let announced_names = Rc::new(RefCell::new(Vec::new()));
        let subscription = xkb.on_layout_switch({
            let announced_names = announced_names.clone();
            move |name| announced_names.borrow_mut().push(name.to_owned())
        });
        (announced_names, subscription)
    }

    #[test]
    fn a_new_input_device_between_two_reads_marks_its_keyboard_as_attached() {
        let hyprland = FakeHyprland::new(SWITCH_OPTION, &[1]);
        let input_devices = Rc::new(RefCell::new(vec![input_device("Keyboard 0", 1)]));
        let xkb = fake_xkb(&hyprland, &input_devices);
        input_devices.replace(vec![input_device("Keyboard 0", 2)]);
        hyprland.borrow_mut().layout_indices = vec![0];
        xkb.fetch_layouts(None);
        assert_eq!(hyprland.borrow().layout_indices, [1]);
        assert_eq!(*xkb.current_name.borrow(), "Russian");
    }

    #[test]
    fn every_quick_switch_counts_and_is_announced_once() {
        for options in ["", SWITCH_OPTION] {
            for (start_index, names) in [
                (0, ["Russian", "English (US)"]),
                (1, ["English (US)", "Russian"]),
            ] {
                let hyprland = FakeHyprland::new(options, &[start_index]);
                let xkb = fake_xkb(&hyprland, &Rc::default());
                let (announced_names, _subscription) = record_layout_switches(&xkb);
                xkb.cycle_layout();
                xkb.cycle_layout();
                assert_eq!(hyprland.borrow().layout_indices, [start_index]);
                assert_eq!(*announced_names.borrow(), names, "{options:?}");
                xkb.fetch_layouts(None);
                assert_eq!(*announced_names.borrow(), names, "{options:?}");
            }
        }
    }

    #[test]
    fn a_switch_to_the_first_layout_counts_right_after_an_attach() {
        let hyprland = FakeHyprland::new(SWITCH_OPTION, &[1]);
        let xkb = fake_xkb(&hyprland, &Rc::default());
        hyprland.borrow_mut().layout_indices.push(0);
        xkb.cycle_layout();
        assert_eq!(hyprland.borrow().layout_indices, [0, 0]);
        assert_eq!(*xkb.current_name.borrow(), "English (US)");
    }

    #[test]
    fn a_press_counts_from_a_switch_made_just_before_it() {
        let hyprland = FakeHyprland::new(SWITCH_OPTION, &[0]);
        let xkb = fake_xkb(&hyprland, &Rc::default());
        hyprland.borrow_mut().layout_indices = vec![1];
        xkb.cycle_layout();
        assert_eq!(hyprland.borrow().layout_indices, [0]);
    }

    #[test]
    fn an_outside_switch_is_followed_only_with_a_switch_option() {
        for (options, index, name, announced_count) in [
            ("", 1, "Russian", 0),
            ("compose:ralt", 1, "Russian", 0),
            ("compose:ralt,grp:caps_toggle", 0, "English (US)", 1),
        ] {
            let hyprland = FakeHyprland::new(options, &[1, 1]);
            let xkb = fake_xkb(&hyprland, &Rc::default());
            let (announced_names, _subscription) = record_layout_switches(&xkb);
            for _ in 0..2 {
                hyprland.borrow_mut().layout_indices = vec![0, 0];
                xkb.fetch_layouts(None);
                assert_eq!(
                    hyprland.borrow().layout_indices,
                    [index, index],
                    "{options:?}"
                );
                assert_eq!(*xkb.current_name.borrow(), name, "{options:?}");
            }
            assert_eq!(
                announced_names.borrow().len(),
                announced_count,
                "{options:?}"
            );
        }
    }

    #[test]
    fn keyboards_recreated_at_their_own_addresses_keep_the_layout_without_a_switch_option() {
        let build_shell_keyboard = |name, active_layout| Keyboard {
            has_switch_option: false,
            ..keyboard(name, active_layout)
        };
        let previous_keyboards = [
            build_shell_keyboard("power-button", RU),
            build_shell_keyboard("mayido", RU),
        ];
        let full_keyboards = [
            build_shell_keyboard("power-button", US),
            build_shell_keyboard("mayido", US),
        ];
        for keyboards in [&full_keyboards[..], &full_keyboards[1..]] {
            assert_eq!(
                resolve(RU, &previous_keyboards, keyboards, &[]),
                (layout(RU), true),
                "{keyboards:?}"
            );
        }
    }

    #[test]
    fn a_keyboard_that_cannot_be_aligned_is_not_asked_again_by_the_shell() {
        let keyboards =
            [("typing", RU), ("virtual", ("English (Virtual)", 0))].map(|(name, active_layout)| {
                Keyboard {
                    has_switch_option: false,
                    ..keyboard(name, active_layout)
                }
            });
        assert_eq!(
            resolve(RU, &keyboards, &keyboards, &[]),
            (layout(RU), false)
        );
    }

    #[test]
    fn a_changed_layout_list_keeps_the_index_inside_it_and_names_it_anew() {
        let hyprland = FakeHyprland::new("", &[1]);
        let xkb = fake_xkb(&hyprland, &Rc::default());
        for (layout_list, index, name, code) in [
            ("ru,us", 1, "English (US)", "us"),
            ("de,fr", 1, "French", "fr"),
            ("de", 0, "German", "de"),
        ] {
            hyprland.borrow_mut().layout_list = layout_list;
            hyprland.borrow_mut().layout_indices = vec![0];
            xkb.fetch_layouts(None);
            assert_eq!(hyprland.borrow().layout_indices, [index], "{layout_list}");
            assert_eq!(xkb.current_index.get(), index, "{layout_list}");
            assert_eq!(*xkb.current_name.borrow(), name, "{layout_list}");
            assert_eq!(*xkb.current_code.borrow(), code, "{layout_list}");
        }
    }

    #[test]
    fn a_switch_that_no_keyboard_takes_changes_nothing() {
        for options in ["", SWITCH_OPTION] {
            let hyprland = FakeHyprland::new(options, &[0, 0]);
            let xkb = fake_xkb(&hyprland, &Rc::default());
            hyprland.borrow_mut().is_rejecting = true;
            xkb.cycle_layout();
            assert_eq!(xkb.current_index.get(), 0, "{options:?}");
            assert_eq!(*xkb.current_name.borrow(), "English (US)", "{options:?}");
            hyprland.borrow_mut().is_rejecting = false;
            hyprland.borrow_mut().is_ignoring_switches = true;
            xkb.cycle_layout();
            assert_eq!(xkb.current_index.get(), 0, "{options:?}");
        }
    }

    #[test]
    fn a_chosen_layout_survives_an_outside_switch_before_the_read() {
        for options in ["", SWITCH_OPTION] {
            let hyprland = FakeHyprland::new(options, &[0]);
            let xkb = fake_xkb(&hyprland, &Rc::default());
            let (announced_names, _subscription) = record_layout_switches(&xkb);
            hyprland.borrow_mut().index_after_switch = Some(0);
            xkb.cycle_layout();
            xkb.fetch_layouts(None);
            assert_eq!(hyprland.borrow().layout_indices, [1], "{options:?}");
            assert_eq!(xkb.current_index.get(), 1, "{options:?}");
            assert_eq!(*announced_names.borrow(), ["Russian"], "{options:?}");
        }
    }

    #[test]
    fn a_layout_is_named_by_most_keyboards_of_the_list_at_its_index() {
        let keyboards = [
            keyboard("typing", US),
            keyboard("power-button", US),
            main_keyboard("virtual", ("English (Virtual)", 0)),
            Keyboard {
                layout_list: "us,de".to_owned(),
                ..keyboard("german", ("German", 1))
            },
        ];
        assert_eq!(
            find_layout(&keyboards, "us,ru", 0, "Russian"),
            Some(layout(US))
        );
        assert_eq!(find_layout(&keyboards, "us,ru", 1, "Russian"), None);
    }

    #[test]
    fn keyboards_recreated_at_each_others_addresses_keep_the_layout() {
        let build_keyboard_at_address = |name, address: &str, active_layout| Keyboard {
            address: address.to_owned(),
            ..keyboard(name, active_layout)
        };
        let previous_keyboards = [
            build_keyboard_at_address("power-button", "df290", RU),
            build_keyboard_at_address("at-keyboard", "d67a0", RU),
            build_keyboard_at_address("mayido-keyboard", "12e10", RU),
        ];
        let keyboards = [
            build_keyboard_at_address("power-button", "d67a0", US),
            build_keyboard_at_address("at-keyboard", "df290", US),
            build_keyboard_at_address("mayido-keyboard", "12e10", US),
        ];
        assert_eq!(
            resolve(RU, &previous_keyboards, &keyboards, &[]),
            (layout(RU), true)
        );
    }

    #[test]
    fn a_partial_read_and_the_full_one_after_it_keep_the_layout() {
        let previous_keyboards = [keyboard("power-button", RU), keyboard("mayido", RU)];
        let build_recreated_keyboard = |name, active_layout| Keyboard {
            address: "recreated".to_owned(),
            ..keyboard(name, active_layout)
        };
        let partial_keyboards = [
            build_recreated_keyboard("power-button", US),
            keyboard("mayido", US),
        ];
        let full_keyboards = [
            build_recreated_keyboard("power-button", RU),
            build_recreated_keyboard("at-keyboard", US),
            keyboard("mayido", RU),
        ];
        let previous = Snapshot {
            keyboards: previous_keyboards.to_vec(),
            layout: layout(RU),
            input_devices: Vec::new(),
        };
        assert_eq!(resolve_layout(Some(&previous), &[], &[], None), None);
        assert_eq!(
            resolve(RU, &previous_keyboards, &partial_keyboards, &[]),
            (layout(RU), true)
        );
        assert_eq!(
            resolve(RU, &partial_keyboards, &full_keyboards, &[]),
            (layout(RU), true)
        );
    }

    #[test]
    fn a_move_to_another_layout_is_a_switch_right_after_an_attach() {
        let previous_keyboards = [keyboard("typing", US)];
        let keyboards = [keyboard("typing", RU), main_keyboard("receiver", US)];
        assert_eq!(
            resolve(US, &previous_keyboards, &keyboards, &[]),
            (layout(RU), true)
        );
    }

    #[test]
    fn only_a_change_between_two_known_layouts_is_a_switch() {
        let cases = [
            ("", "English (US)", false),
            ("English (US)", "", false),
            ("English (US)", "English (US)", false),
            ("English (US)", "Russian", true),
        ];
        for (previous_name, next_name, expected) in cases {
            assert_eq!(
                is_layout_switch(previous_name, next_name),
                expected,
                "{previous_name:?} to {next_name:?}"
            );
        }
    }

    #[test]
    fn the_layout_index_comes_from_the_keyboard() {
        let cases = [
            (serde_json::json!({"active_layout_index": 1}), 1),
            (serde_json::json!({"active_layout_index": 0}), 0),
            (serde_json::json!({}), 0),
        ];
        for (keyboard, expected) in cases {
            assert_eq!(read_layout_index(&keyboard), expected, "{keyboard}");
        }
    }

    #[test]
    fn the_lock_states_come_from_the_main_keyboard() {
        let devices = serde_json::json!({"keyboards": [
            {"name": "other", "main": false, "capsLock": true, "numLock": true},
            {"name": "typing", "main": true, "capsLock": true, "numLock": false},
        ]});
        assert_eq!(
            read_lock_states(&devices),
            Some(LockStates {
                is_caps_on: true,
                is_num_on: false
            })
        );
    }

    #[test]
    fn the_first_keyboard_stands_in_when_none_is_main() {
        let devices = serde_json::json!({"keyboards": [
            {"name": "first", "main": false, "capsLock": false, "numLock": true},
        ]});
        assert_eq!(
            read_lock_states(&devices),
            Some(LockStates {
                is_caps_on: false,
                is_num_on: true
            })
        );
    }

    #[test]
    fn no_keyboard_means_no_lock_states() {
        assert_eq!(
            read_lock_states(&serde_json::json!({"keyboards": []})),
            None
        );
        assert_eq!(read_lock_states(&serde_json::json!({})), None);
    }

    #[test]
    fn only_a_lock_that_flipped_is_reported() {
        let all_off = LockStates::default();
        let caps_only = LockStates {
            is_caps_on: true,
            is_num_on: false,
        };
        let all_on = LockStates {
            is_caps_on: true,
            is_num_on: true,
        };
        assert_eq!(find_changed_locks(all_off, all_off), vec![]);
        assert_eq!(find_changed_locks(all_off, caps_only), vec![LockKey::Caps]);
        assert_eq!(find_changed_locks(caps_only, all_on), vec![LockKey::Num]);
        assert_eq!(
            find_changed_locks(all_on, all_off),
            vec![LockKey::Caps, LockKey::Num]
        );
    }

    #[test]
    fn only_the_lock_key_event_refreshes_the_locks() {
        assert!(is_lock_event("proscenio-lock-key"));
        assert!(!is_lock_event("something-else"));
        assert!(!is_lock_event(""));
    }
}
