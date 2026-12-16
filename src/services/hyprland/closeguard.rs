use serde_json::Value;
use std::cell::Cell;
use std::rc::Rc;

use crate::core::config;
use crate::core::watch::{self, Watch};
use crate::platform::hyprland::hypr::{self, Events};
use crate::platform::hyprland::hyprconfig::lua_string;
use crate::platform::hyprland::keybinds::{are_same_keys, format_keys};

const CLOSE_DISPATCHER: &str = "HL.Dispatcher(close)";
const TABLE: &str = "proscenio_kept_classes";
const OPTION_FLAGS: [(&str, &str); 6] = [
    ("repeat", "repeating"),
    ("locked", "locked"),
    ("release", "release"),
    ("non_consuming", "non_consuming"),
    ("longPress", "long_press"),
    ("allow_input_capture", "allow_input_capture"),
];

pub struct CloseGuard {
    _watch: Watch,
}

impl CloseGuard {
    pub fn new(events: &Events, classes: &[String]) -> Self {
        let has_table = Rc::new(Cell::new(true));
        apply(&has_table, classes);
        events
            .subscribe({
                let has_table = has_table.clone();
                move |event, _| {
                    if event == "configreloaded" {
                        has_table.set(false);
                        apply(&has_table, &config::current().close_shortcut_kept_classes);
                    }
                }
            })
            .detach();
        let watch = watch::config(config::CLOSE_SHORTCUT_KEPT_CLASSES, move || {
            apply(&has_table, &config::current().close_shortcut_kept_classes);
        });
        CloseGuard { _watch: watch }
    }
}

fn apply(has_table: &Cell<bool>, classes: &[String]) {
    if classes.is_empty() {
        if has_table.replace(false) {
            hypr::request(&format!("eval {}", format_table(classes)));
        }
        return;
    }
    has_table.set(true);
    let binds = hypr::json("binds")
        .and_then(|binds| binds.as_array().cloned())
        .unwrap_or_default();
    hypr::request(&format!("eval {}", format_script(classes, &binds)));
}

fn format_table(classes: &[String]) -> String {
    let entries: Vec<String> = classes
        .iter()
        .map(|class| format!("[{}] = true", lua_string(class)))
        .collect();
    format!("{TABLE} = {{{}}}", entries.join(", "))
}

fn format_script(classes: &[String], binds: &[Value]) -> String {
    let mut statements = vec![format_table(classes)];
    statements.extend(find_close_binds(binds).into_iter().map(format_replacement));
    statements.join("; ")
}

fn read_bind_keys(bind: &Value) -> Option<String> {
    if bind.get("mouse").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let key = match bind.get("key").and_then(Value::as_str).unwrap_or("") {
        "" => match bind.get("keycode").and_then(Value::as_u64) {
            Some(code) if code > 0 => format!("code:{code}"),
            _ => return None,
        },
        key => key.to_owned(),
    };
    let modmask = bind.get("modmask").and_then(Value::as_u64).unwrap_or(0) as u32;
    Some(format_keys(modmask, &key))
}

fn is_global(bind: &Value) -> bool {
    bind.get("submap").and_then(Value::as_str) == Some("")
}

fn find_close_binds(binds: &[Value]) -> Vec<(String, &Value)> {
    let global_keys: Vec<String> = binds
        .iter()
        .filter(|bind| is_global(bind))
        .filter_map(read_bind_keys)
        .collect();
    binds
        .iter()
        .filter(|bind| is_global(bind))
        .filter(|bind| bind.get("dispatcher").and_then(Value::as_str) == Some(CLOSE_DISPATCHER))
        .filter_map(|bind| Some((read_bind_keys(bind)?, bind)))
        .filter(|(keys, _)| {
            global_keys
                .iter()
                .filter(|bound_keys| are_same_keys(bound_keys, keys))
                .count()
                == 1
        })
        .collect()
}

fn format_replacement((keys, bind): (String, &Value)) -> String {
    let mut options: Vec<String> = Vec::new();
    if let Some(description) = bind
        .get("description")
        .and_then(Value::as_str)
        .filter(|description| !description.is_empty())
    {
        options.push(format!("description = {}", lua_string(description)));
    }
    options.extend(
        OPTION_FLAGS
            .iter()
            .filter(|(flag, _)| bind.get(*flag).and_then(Value::as_bool) == Some(true))
            .map(|(_, option)| format!("{option} = true")),
    );
    let keys = lua_string(&keys);
    format!(
        "hl.unbind({keys}); hl.bind({keys}, function() local window = hl.get_active_window(); \
         if window and {TABLE} and {TABLE}[window.class] then return end; \
         hl.dispatch(hl.dsp.window.close()) end, {{ {} }})",
        options.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::process::Command;

    fn build_bind(dispatcher: &str, modmask: u32, key: &str, submap: &str) -> Value {
        json!({
            "locked": false, "mouse": false, "release": false, "repeat": false,
            "longPress": false, "non_consuming": false, "allow_input_capture": false,
            "modmask": modmask, "submap": submap, "key": key, "keycode": 0,
            "description": "", "dispatcher": dispatcher,
        })
    }

    fn build_close_bind(modmask: u32, key: &str, description: &str) -> Value {
        let mut bind = build_bind(CLOSE_DISPATCHER, modmask, key, "");
        bind["description"] = json!(description);
        bind
    }

    #[test]
    fn only_a_close_bind_alone_on_its_key_in_the_global_submap_is_replaced() {
        let binds = vec![
            build_close_bind(64, "Q", "Window: Close"),
            build_bind("function: 0x1", 64, "W", ""),
            build_close_bind(64, "E", "Shared"),
            build_bind("HL.Dispatcher(exec_cmd)", 64, "e", ""),
            build_bind(CLOSE_DISPATCHER, 64, "R", "resize"),
            build_close_bind(8, "T", "Alt close"),
            build_bind("function: 0x2", 64, "T", ""),
            {
                let mut code_bind = build_close_bind(72, "", "By code");
                code_bind["keycode"] = json!(24);
                code_bind
            },
            {
                let mut mouse_bind = build_close_bind(64, "mouse:274", "Mouse");
                mouse_bind["mouse"] = json!(true);
                mouse_bind
            },
            build_close_bind(64, "", "No key"),
        ];
        let replaced_keys: Vec<String> = find_close_binds(&binds)
            .into_iter()
            .map(|(keys, _)| keys)
            .collect();
        assert_eq!(
            replaced_keys,
            ["SUPER + Q", "ALT + T", "SUPER + ALT + code:24"]
        );
    }

    #[test]
    fn nothing_is_replaced_without_a_close_bind() {
        let binds = vec![
            build_bind("function: 0x1", 64, "Q", ""),
            build_bind("HL.Dispatcher(float)", 64, "F", ""),
        ];
        assert!(find_close_binds(&binds).is_empty());
        assert!(find_close_binds(&[]).is_empty());
    }

    #[test]
    fn the_replacement_keeps_the_description_and_the_flags_and_names_the_keys() {
        let mut bind = build_close_bind(64, "Q", "Window: Close");
        bind["repeat"] = json!(true);
        bind["longPress"] = json!(true);
        let script = format_script(&["steam_app_1".to_owned()], &[bind]);
        assert_eq!(
            script,
            "proscenio_kept_classes = {[\"steam_app_1\"] = true}; \
             hl.unbind(\"SUPER + Q\"); hl.bind(\"SUPER + Q\", function() \
             local window = hl.get_active_window(); \
             if window and proscenio_kept_classes and proscenio_kept_classes[window.class] then return end; \
             hl.dispatch(hl.dsp.window.close()) end, \
             { description = \"Window: Close\", repeating = true, long_press = true })"
        );
    }

    #[test]
    fn a_class_and_a_description_cannot_leave_their_lua_strings() {
        let hostile_class = "a\"] = true } os.exit() --\\\n";
        let script = format_script(
            &[hostile_class.to_owned()],
            &[build_close_bind(64, "Q", "\"); os.exit(); (\"")],
        );
        assert!(!script.contains('\n'));
        assert!(script.starts_with(
            "proscenio_kept_classes = {[\"a\\\"] = true } os.exit() --\\\\\\n\"] = true}; "
        ));
        assert!(script.contains("description = \"\\\"); os.exit(); (\\\"\" }"));
    }

    #[test]
    fn an_empty_list_makes_an_empty_table() {
        assert_eq!(format_table(&[]), "proscenio_kept_classes = {}");
    }

    #[test]
    fn the_script_parses_as_lua() {
        let Some(interpreter) = ["luajit", "lua5.4", "lua"].into_iter().find(|name| {
            Command::new(name)
                .arg("-v")
                .output()
                .is_ok_and(|output| output.status.success())
        }) else {
            return;
        };
        let hostile_class = "a\"] = true } os.exit() --\\\n";
        let mut bind = build_close_bind(64, "Q", "\"); os.exit(); (\"");
        bind["locked"] = json!(true);
        let script = format_script(&[hostile_class.to_owned(), "REAPER".to_owned()], &[bind]);
        let source = format!(
            "hl = {{ unbind = function() end, bind = function() end, get_active_window = function() end, \
             dispatch = function() end, dsp = {{ window = {{ close = function() end }} }} }}\n\
             local chunk, message = load({})\nassert(chunk, message)\nchunk()\n\
             assert(proscenio_kept_classes[{}])",
            lua_string(&script),
            lua_string(hostile_class)
        );
        let path = std::env::temp_dir().join(format!("closeguard-{}.lua", std::process::id()));
        std::fs::write(&path, source).unwrap();
        let output = Command::new(interpreter).arg(&path).output().unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
