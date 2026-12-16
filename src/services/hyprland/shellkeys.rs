use gtk4::gdk;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

use crate::core::config::{self, SHELL_SHORTCUTS};
use crate::core::watch::{self, Watch};
use crate::platform::hyprland::gamerules;
use crate::platform::hyprland::hypr::{self, Events};
use crate::platform::hyprland::hyprconfig::{self, Area};
use crate::platform::hyprland::shellkeys::{self, LoopDetector};

pub struct ShellKeyWriter {
    _config_watch: Watch,
}

impl ShellKeyWriter {
    pub fn new(events: &Events) -> Self {
        let loop_detector = Rc::new(RefCell::new(LoopDetector::default()));
        write_shell_keys(&loop_detector);
        events
            .subscribe({
                let loop_detector = loop_detector.clone();
                move |event, _| {
                    if event == "configreloaded" {
                        write_shell_keys(&loop_detector);
                    }
                }
            })
            .detach();
        ShellKeyWriter {
            _config_watch: watch::config(SHELL_SHORTCUTS, move || write_shell_keys(&loop_detector)),
        }
    }
}

fn write_shell_keys(loop_detector: &RefCell<LoopDetector>) {
    let mut loop_detector = loop_detector.borrow_mut();
    loop_detector.start_update();
    loop {
        match try_write_shell_keys(&mut loop_detector) {
            Ok(true) => {
                hypr::request("reload");
            }
            Ok(false) => return,
            Err(error) => {
                eprintln!("shell keys: they could not be written: {error}");
                return;
            }
        }
    }
}

fn try_write_shell_keys(loop_detector: &mut LoopDetector) -> std::io::Result<bool> {
    let path = hyprconfig::path(Area::Binds);
    if !config::current().has_shell_shortcuts {
        return hyprconfig::replace_if_changed(&path, |text| shellkeys::with_shell_keys(text, &[]));
    }
    let Some(binds) = hypr::json("binds").and_then(|binds| binds.as_array().cloned()) else {
        return Ok(false);
    };
    let has_game_keys = gamerules::read_for_edit()?.is_enabled;
    hyprconfig::replace_if_changed(&path, |text| {
        let lines = shellkeys::format_lines(text, &binds, has_game_keys, find_key_codes);
        let new_text = shellkeys::with_shell_keys(text, &lines);
        if loop_detector.detect(text, &new_text) {
            return text.to_owned();
        }
        new_text
    })
}

fn find_key_codes(key: &str) -> Vec<u32> {
    let Some(display) = gdk::Display::default() else {
        return Vec::new();
    };
    gdk::Key::from_name(key.to_lowercase())
        .or_else(|| gdk::Key::from_name(key))
        .and_then(|keyval| display.map_keyval(keyval))
        .unwrap_or_default()
        .iter()
        .filter(|entry| entry.group() == 0 && entry.level() == 0)
        .map(gdk::KeymapKey::keycode)
        .collect()
}
