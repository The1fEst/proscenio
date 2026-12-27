use serde_json::Value;

use crate::platform::hyprland::hyprconfig::read_lua_string;
use crate::platform::hyprland::keybinds::{are_same_keys, read_bind_keys};
use crate::platform::hyprland::workspacekeys::{find_block, with_block};

const BEGIN_LINE: &str = "-- proscenio shell keys";
const END_LINE: &str = "-- end proscenio shell keys";
const OLD_GAME_BEGIN_LINE: &str = "-- proscenio game keys";
const OLD_GAME_END_LINE: &str = "-- end proscenio game keys";

// hypr-dots keeps the binds it makes in a local table. Its `alsobind` is the one function that
// reads them: it calls `hl.bind` once for every bind of the key it copies.
//
// `shortcut` moves every bind of a key, so a bind of the shell must not share a key with a user's.
// The spare key codes are above any a keyboard sends; `shortcut` picks the binds up from them.
const HELPERS: &str = r#"do
    local reservations = {}
    local function bind_all(keys, binds)
        for _, bind in ipairs(binds) do
            hl.bind(keys, bind[1], bind[2])
        end
    end
    local function is_bound(keys)
        if not alsobind then
            return false
        end
        local has_bind = false
        local bind = hl.bind
        hl.bind = function() has_bind = true end
        for _, spelling in ipairs({ keys, keys:match("Super_[LR]$") }) do
            pcall(alsobind, spelling, "proscenio_probe")
        end
        hl.bind = bind
        return has_bind
    end
    local function reserve(keys, ...)
        table.insert(reservations, { keys = keys, binds = { ... }, is_key_taken = true })
    end
    local function claim(keys, ...)
        if is_bound(keys) then
            table.insert(reservations, { keys = keys, binds = { ... } })
        else
            bind_all(keys, { ... })
        end
    end
    if shortcut then
        local move = shortcut
        shortcut = function(name, ...)
            for index, entry in ipairs(reservations) do
                local options = entry.binds[1][2]
                if not entry.is_released and options and options.description == name then
                    entry.is_released = true
                    bind_all("code:" .. 1000 + index, entry.binds)
                end
            end
            move(name, ...)
            for _, entry in ipairs(reservations) do
                if not entry.is_released and not entry.is_key_taken and not is_bound(entry.keys) then
                    entry.is_released = true
                    bind_all(entry.keys, entry.binds)
                end
            end
        end
    end
"#;

// Alt + / also sends a bare Shift, or the app under it takes the released Alt for a tap and opens
// its menu bar.
const SHELL_LINES: &str = r#"    claim("CTRL + Escape", { hl.dsp.global("proscenio:barAndDockToggle"), { dont_inhibit = true, description = "Shell: Toggle bar and dock" } })
    claim("SUPER + Super_L", { hl.dsp.global("proscenio:workspaceNumber"), { ignore_mods = true, transparent = true } }, { hl.dsp.global("proscenio:workspaceNumber"), { ignore_mods = true, transparent = true, release = true } })
    claim("SUPER + Super_R", { hl.dsp.global("proscenio:workspaceNumber"), { ignore_mods = true, transparent = true } }, { hl.dsp.global("proscenio:workspaceNumber"), { ignore_mods = true, transparent = true, release = true } })
    claim("SUPER + Tab", { hl.dsp.global("proscenio:overviewWorkspacesToggle"), { description = "Shell: Toggle overview" } })
    claim("SUPER + A", { hl.dsp.global("proscenio:searchToggle"), { description = "Shell: Toggle search" } })
    claim("SUPER + N", { hl.dsp.global("proscenio:sidebarRightToggle"), { description = "Shell: Toggle right sidebar" } })
    claim("SUPER + B", { hl.dsp.global("proscenio:sidebarLeftToggle"), { description = "Shell: Toggle left sidebar" } })
    claim("SUPER + ALT + N", { hl.dsp.global("proscenio:calendarToggle"), { description = "Shell: Toggle calendar" } })
    claim("SUPER + Slash", { hl.dsp.global("proscenio:cheatsheetToggle"), { description = "Shell: Toggle cheatsheet" } })
    claim("SUPER + K", { hl.dsp.global("proscenio:oskToggle"), { description = "Shell: Toggle on-screen keyboard" } })
    claim("SUPER + M", { hl.dsp.global("proscenio:mediaControlsToggle"), { description = "Shell: Toggle media controls" } })
    claim("CTRL + ALT + Delete", { hl.dsp.global("proscenio:sessionToggle"), { description = "Shell: Toggle session menu" } })
    claim("CTRL + SUPER + T", { hl.dsp.global("proscenio:wallpaperSelectorToggle"), { description = "Shell: Change wallpaper" } })
    claim("CTRL + SUPER + ALT + T", { hl.dsp.global("proscenio:wallpaperSelectorRandom"), { description = "Shell: Random wallpaper" } })
    claim("CTRL + SUPER + SHIFT + D", { hl.dsp.global("proscenio:toggleLightDark"), { description = "Shell: Toggle light/dark mode" } })
    claim("CTRL + SUPER + R", { hl.dsp.exec_cmd("systemctl --user restart proscenio.service"), { description = "Shell: Restart widgets" } })
    claim("SHIFT + SUPER + ALT + Slash", { hl.dsp.exec_cmd("proscenio ipc call welcome open") })
    claim("SUPER + I", { hl.dsp.exec_cmd("proscenio ipc call settings open"), { description = "App: Settings app" } })
    claim("SUPER + L", { hl.dsp.exec_cmd("loginctl lock-session"), { description = "Session: Lock" } })
    claim("SUPER + Space", { hl.dsp.global("proscenio:xkbLayoutNext"), { locked = true, description = "Input: Switch keyboard layout" } }, { hl.dsp.exec_cmd("proscenio ipc show >/dev/null 2>&1 || hyprctl switchxkblayout all next"), { locked = true } })
    claim("SUPER + V", { hl.dsp.global("proscenio:overviewClipboardToggle"), { description = "Utilities: Clipboard history >> clipboard" } })
    claim("SUPER + Period", { hl.dsp.global("proscenio:overviewEmojiToggle"), { description = "Utilities: Emoji >> clipboard" } })
    claim("Print", { hl.dsp.global("proscenio:regionScreenshot"), { description = "Utilities: Screen snip" } })
    claim("SUPER + SHIFT + R", { hl.dsp.global("proscenio:regionRecord"), { locked = true, description = "Utilities: Record region (no sound)" } })
    claim("SUPER + ALT + R", { hl.dsp.global("proscenio:regionRecord"), { locked = true, description = "Utilities: Record region (no sound)" } })
    claim("CTRL + ALT + R", { hl.dsp.exec_cmd("proscenio record --fullscreen"), { locked = true, description = "Utilities: Record screen (no sound)" } })
    claim("SUPER + SHIFT + ALT + R", { hl.dsp.exec_cmd("proscenio record --fullscreen --sound"), { locked = true, description = "Utilities: Record screen (with sound)" } })
    claim("SUPER + CTRL + SHIFT + R", { hl.dsp.global("proscenio:recordStop"), { locked = true, description = "Utilities: Stop recording" } })
    claim("XF86MonBrightnessUp", { hl.dsp.exec_cmd("proscenio ipc call brightness increment"), { locked = true, repeating = true } })
    claim("XF86MonBrightnessDown", { hl.dsp.exec_cmd("proscenio ipc call brightness decrement"), { locked = true, repeating = true } })
    claim("XF86AudioRaiseVolume", { hl.dsp.exec_cmd("proscenio ipc call audio increment || wpctl set-volume @DEFAULT_AUDIO_SINK@ 2%+ -l 1.5"), { locked = true, repeating = true } })
    claim("XF86AudioLowerVolume", { hl.dsp.exec_cmd("proscenio ipc call audio decrement || wpctl set-volume @DEFAULT_AUDIO_SINK@ 2%-"), { locked = true, repeating = true } })
    claim("SUPER + SHIFT + N", { hl.dsp.exec_cmd("proscenio ipc call mpris next"), { locked = true, description = "Media: Next track" } })
    claim("XF86AudioNext", { hl.dsp.exec_cmd("proscenio ipc call mpris next"), { locked = true, description = "Media: Next track" } })
    claim("SUPER + SHIFT + B", { hl.dsp.exec_cmd("proscenio ipc call mpris previous"), { locked = true, description = "Media: Previous track" } })
    claim("XF86AudioPrev", { hl.dsp.exec_cmd("proscenio ipc call mpris previous"), { locked = true, description = "Media: Previous track" } })
    claim("SUPER + SHIFT + P", { hl.dsp.exec_cmd("proscenio ipc call mpris playPause"), { locked = true, description = "Media: Play/pause media" } })
    claim("XF86AudioPlay", { hl.dsp.exec_cmd("proscenio ipc call mpris playPause"), { locked = true, description = "Media: Play/pause media" } })
    claim("SUPER + SHIFT + M", { hl.dsp.exec_cmd("proscenio ipc call audio toggleMute || wpctl set-mute @DEFAULT_SINK@ toggle"), { locked = true, description = "Media: Toggle mute" } })
    claim("XF86AudioMute", { hl.dsp.exec_cmd("proscenio ipc call audio toggleMute || wpctl set-mute @DEFAULT_SINK@ toggle"), { locked = true, description = "Media: Toggle mute" } })
    claim("ALT + Slash", { hl.dsp.global("proscenio:micMuteToggle"), { locked = true, description = "Media: Toggle mic" } }, { hl.dsp.exec_cmd("proscenio ipc show >/dev/null 2>&1 || wpctl set-mute @DEFAULT_SOURCE@ toggle"), { locked = true } }, { hl.dsp.send_shortcut({ mods = "ALT", key = "Shift_L" }) })
    claim("XF86AudioMicMute", { hl.dsp.global("proscenio:micMuteToggle"), { locked = true, description = "Media: Toggle mic" } }, { hl.dsp.exec_cmd("proscenio ipc show >/dev/null 2>&1 || wpctl set-mute @DEFAULT_SOURCE@ toggle"), { locked = true } })
"#;

const GAME_LINES: &str = r#"    claim("SUPER + G", { hl.dsp.global("proscenio:gamesToggle"), { description = "Workspace: Toggle games" } })
    claim("SUPER + ALT + G", { hl.dsp.global("proscenio:gameMarkToggle"), { description = "Window: Mark as a game" } })
"#;

fn parse_bind_line(line: &str) -> Option<(String, usize)> {
    let line = line.trim();
    let arguments = line
        .strip_prefix("claim(")
        .or_else(|| line.strip_prefix("hl.bind("))?;
    let (keys, rest) = read_lua_string(arguments)?;
    Some((keys, rest.matches("hl.dsp.").count()))
}

fn read_own_binds(text: &str) -> Vec<(String, usize)> {
    let lines: Vec<&str> = text.lines().collect();
    [
        (BEGIN_LINE, END_LINE),
        (OLD_GAME_BEGIN_LINE, OLD_GAME_END_LINE),
    ]
    .iter()
    .filter_map(|(begin_line, end_line)| find_block(&lines, begin_line, end_line))
    .flat_map(|range| &lines[range])
    .filter_map(|line| parse_bind_line(line))
    .collect()
}

fn is_active_outside_submaps(bind: &Value) -> bool {
    let read_text = |name: &str| bind.get(name).and_then(Value::as_str);
    read_text("submap") == Some("") || read_text("submap_universal") == Some("true")
}

fn replace_key(keys: &str, key: &str) -> String {
    match keys.rsplit_once(" + ") {
        Some((modifiers, _)) => format!("{modifiers} + {key}"),
        None => key.to_owned(),
    }
}

pub fn format_lines(
    text: &str,
    binds: &[Value],
    has_game_keys: bool,
    find_key_codes: impl Fn(&str) -> Vec<u32>,
) -> Vec<String> {
    let bound_keys: Vec<(String, &str)> = binds
        .iter()
        .filter(|bind| is_active_outside_submaps(bind))
        .filter_map(|bind| {
            let description = bind.get("description").and_then(Value::as_str);
            Some((read_bind_keys(bind)?, description.unwrap_or("")))
        })
        .collect();
    let own_binds = read_own_binds(text);
    let find_descriptions = |keys: &str| -> Vec<&str> {
        bound_keys
            .iter()
            .filter(|(other_keys, _)| are_same_keys(other_keys, keys))
            .map(|(_, description)| *description)
            .collect()
    };
    let count_own = |keys: &str| -> usize {
        own_binds
            .iter()
            .filter(|(own_keys, _)| are_same_keys(own_keys, keys))
            .map(|(_, count)| count)
            .sum()
    };
    let is_bound_by_name = |keys: &str| find_descriptions(keys).len() > count_own(keys);
    // A `shortcut` line can move this very bind onto its own key by key code. Giving the key up for
    // it would remove the bind, free the key and start over with every reload.
    let is_moved_to = |code_keys: &str, keys: &str, line: &str| {
        find_descriptions(keys).len() < count_own(keys)
            && find_descriptions(code_keys).iter().any(|description| {
                if description.is_empty() {
                    !line.contains("description = ")
                } else {
                    line.contains(&format!("description = \"{description}\""))
                }
            })
    };
    let is_bound_by_code = |keys: &str, line: &str| {
        let key = keys.rsplit(" + ").next().unwrap_or(keys);
        find_key_codes(key).iter().any(|code| {
            let code_keys = replace_key(keys, &format!("code:{code}"));
            !find_descriptions(&code_keys).is_empty() && !is_moved_to(&code_keys, keys, line)
        })
    };
    SHELL_LINES
        .lines()
        .chain(GAME_LINES.lines().filter(|_| has_game_keys))
        .filter_map(|line| {
            let (keys, _) = parse_bind_line(line)?;
            let is_free = !is_bound_by_code(&keys, line) && !is_bound_by_name(&keys);
            Some(if is_free {
                line.to_owned()
            } else {
                line.replacen("claim(", "reserve(", 1)
            })
        })
        .collect()
}

#[derive(Default)]
pub struct LoopDetector {
    replaced_texts: Vec<String>,
    looping_texts: Vec<String>,
}

impl LoopDetector {
    pub fn start_update(&mut self) {
        self.replaced_texts.clear();
    }

    pub fn detect(&mut self, text: &str, new_text: &str) -> bool {
        let contains =
            |texts: &[String], text: &str| texts.iter().any(|other_text| other_text == text);
        if new_text == text {
            return false;
        }
        if contains(&self.looping_texts, text) && contains(&self.looping_texts, new_text) {
            return true;
        }
        let is_looping = contains(&self.replaced_texts, new_text);
        self.replaced_texts.push(text.to_owned());
        if is_looping {
            self.looping_texts = std::mem::take(&mut self.replaced_texts);
        }
        is_looping
    }
}

pub fn with_shell_keys(text: &str, lines: &[String]) -> String {
    let block = format!(
        "{BEGIN_LINE}\n{HELPERS}{}\nend\n{END_LINE}\n",
        lines.join("\n")
    );
    let text = with_block(text, OLD_GAME_BEGIN_LINE, OLD_GAME_END_LINE, None);
    with_block(
        &text,
        BEGIN_LINE,
        END_LINE,
        (!lines.is_empty()).then_some(block.as_str()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::hyprland::keybinds::{names, with_shortcut};
    use crate::platform::hyprland::lockkeys::with_lock_keys;
    use crate::platform::hyprland::workspacekeys;
    use serde_json::json;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const OLD_GAME_BLOCK: &str = r#"-- proscenio game keys
pcall(unbind or hl.unbind, "SUPER + G")
hl.bind("SUPER + G", hl.dsp.global("proscenio:gamesToggle"), { description = "Workspace: Toggle games" })
hl.bind("SUPER + ALT + G", hl.dsp.global("proscenio:gameMarkToggle"), { description = "Window: Mark as a game" })
-- end proscenio game keys
"#;
    const CLOSE_SHORTCUT: &str = "shortcut(\"Window: Close\", \"SUPER + Q\", false)\n";
    const CLOSE_BIND: &str =
        "hl.bind(\"SUPER + Q\", hl.dsp.window.close(), { description = \"Window: Close\" })\n";
    const LIBRARY: &str = include_str!("../../../packaging/hyprland/bindlibrary.lua");
    const FAKE_HYPRLAND: &str = r#"
local binds = {}
local submap = ""
local dispatcher = {}
dispatcher.__index = function(parent, name)
    return setmetatable({ name = parent.name .. "." .. name }, dispatcher)
end
dispatcher.__call = function(self, argument)
    return self.name .. (type(argument) == "string" and " " .. argument or "")
end
hl = { dsp = setmetatable({ name = "hl.dsp" }, dispatcher) }
hl.bind = function(keys, action, opts)
    opts = opts or {}
    local is_universal = opts.submap_universal or false
    table.insert(binds, { keys, submap, tostring(is_universal), opts.description or "", action })
    return { submap = submap, submap_universal = is_universal }
end
hl.unbind = function(keys)
    local function normalize(text) return (text:gsub("%s", ""):lower()) end
    for index = #binds, 1, -1 do
        if normalize(binds[index][1]) == normalize(keys) then table.remove(binds, index) end
    end
end
hl.define_submap = function(name, define)
    submap = name
    define()
    submap = ""
end
function print_binds()
    for _, bind in ipairs(binds) do print(table.concat(bind, "\t")) end
end
"#;

    type ActionsByKeys<'a> = &'a [(&'a str, &'a [&'a str])];

    struct LoadedBind {
        keys: String,
        submap: String,
        is_universal: bool,
        description: String,
        action: String,
    }

    impl LoadedBind {
        fn to_json(&self) -> Value {
            let mut parts: Vec<&str> = self.keys.split('+').map(str::trim).collect();
            let key = parts.pop().unwrap();
            let modmask = parts
                .iter()
                .map(|part| match part.to_uppercase().as_str() {
                    "SHIFT" => 1,
                    "CTRL" => 4,
                    "ALT" => 8,
                    "SUPER" | "META" => 64,
                    modifier => panic!("{modifier}"),
                })
                .chain(key.to_uppercase().starts_with("SUPER_").then_some(64))
                .fold(0, |mask, bit| mask | bit);
            let code: u64 = key
                .strip_prefix("code:")
                .map_or(0, |code| code.parse().unwrap());
            json!({
                "modmask": modmask,
                "key": if code > 0 { "" } else { key },
                "keycode": code,
                "mouse": false,
                "submap": self.submap,
                "submap_universal": self.is_universal.to_string(),
                "description": self.description,
            })
        }
    }

    struct FakeConfig {
        has_library: bool,
        text: String,
    }

    impl FakeConfig {
        fn new(has_library: bool, text: &str) -> Self {
            FakeConfig {
                has_library,
                text: text.to_owned(),
            }
        }

        fn load(&self, binds_text: &str) -> Option<Vec<LoadedBind>> {
            static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
            let interpreter = ["luajit", "lua5.4", "lua"].into_iter().find(|name| {
                Command::new(name)
                    .arg("-v")
                    .output()
                    .is_ok_and(|output| output.status.success())
            })?;
            let library = if self.has_library { LIBRARY } else { "" };
            let path = std::env::temp_dir().join(format!(
                "shellkeys-{}-{}.lua",
                std::process::id(),
                NEXT_ID.fetch_add(1, Ordering::Relaxed)
            ));
            let source = format!(
                "{FAKE_HYPRLAND}\n{library}\n{}\n{binds_text}\nprint_binds()",
                self.text
            );
            std::fs::write(&path, source).unwrap();
            let output = Command::new(interpreter).arg(&path).output().unwrap();
            std::fs::remove_file(&path).unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let text = String::from_utf8(output.stdout).unwrap();
            let binds = text.lines().map(|line| {
                let fields: Vec<&str> = line.split('\t').collect();
                LoadedBind {
                    keys: fields[0].to_owned(),
                    submap: fields[1].to_owned(),
                    is_universal: fields[2] == "true",
                    description: fields[3].to_owned(),
                    action: fields[4].to_owned(),
                }
            });
            Some(binds.collect())
        }

        fn rewrite(&self, binds_text: &str, has_game_keys: bool) -> Option<String> {
            let binds: Vec<Value> = self
                .load(binds_text)?
                .iter()
                .map(LoadedBind::to_json)
                .collect();
            let lines = format_lines(binds_text, &binds, has_game_keys, find_test_codes);
            Some(with_shell_keys(binds_text, &lines))
        }

        fn settle(&self, binds_text: &str, has_game_keys: bool) -> Option<ConfigState> {
            self.settle_with(&mut LoopDetector::default(), binds_text, has_game_keys)
        }

        fn settle_with(
            &self,
            loop_detector: &mut LoopDetector,
            binds_text: &str,
            has_game_keys: bool,
        ) -> Option<ConfigState> {
            let mut text = binds_text.to_owned();
            loop_detector.start_update();
            for write_count in 0..4 {
                let new_text = self.rewrite(&text, has_game_keys)?;
                if loop_detector.detect(&text, &new_text) || new_text == text {
                    return Some(ConfigState {
                        binds: self.load(&text)?,
                        text,
                        write_count,
                    });
                }
                text = new_text;
            }
            panic!("the file keeps changing: {text}");
        }
    }

    struct ConfigState {
        text: String,
        write_count: usize,
        binds: Vec<LoadedBind>,
    }

    impl ConfigState {
        fn actions(&self, keys: &str) -> Vec<&str> {
            self.binds
                .iter()
                .filter(|bind| are_same_keys(&bind.keys, keys))
                .map(|bind| bind.action.as_str())
                .collect()
        }
    }

    fn find_test_codes(key: &str) -> Vec<u32> {
        match key {
            "Tab" => vec![23],
            "Space" => vec![65],
            "XF86MonBrightnessUp" => vec![232],
            "Print" => vec![107, 218],
            _ => Vec::new(),
        }
    }

    fn build_bind(keys: &str, submap: &str) -> Value {
        LoadedBind {
            keys: keys.to_owned(),
            submap: submap.to_owned(),
            is_universal: false,
            description: String::new(),
            action: String::new(),
        }
        .to_json()
    }

    fn list_claimed_keys(lines: &[String]) -> Vec<String> {
        lines
            .iter()
            .filter_map(|line| parse_bind_line(line))
            .map(|(keys, _)| keys)
            .collect()
    }

    fn format_old_defaults() -> String {
        let mut text = String::new();
        for line in SHELL_LINES.lines() {
            let (keys, count) = parse_bind_line(line).unwrap();
            let keys = keys.replace("SUPER + Super_", "SUPER_");
            for index in 0..count {
                text.push_str(&format!("hl.bind(\"{keys}\", \"old {index}\")\n"));
            }
        }
        text
    }

    const OVERVIEW: &str = "hl.dsp.global proscenio:overviewWorkspacesToggle";

    #[test]
    fn a_key_is_free_only_while_nothing_but_the_block_binds_it() {
        let claimed_text = with_shell_keys(
            "",
            &SHELL_LINES.lines().map(str::to_owned).collect::<Vec<_>>(),
        );
        let build_tab_bind = || build_bind("SUPER + Tab", "");
        let mut universal_bind = build_bind("SUPER + Tab", "games");
        universal_bind["submap_universal"] = json!("true");
        for (name, text, binds, is_free) in [
            ("nothing bound", "", vec![], true),
            ("bound elsewhere", "", vec![build_tab_bind()], false),
            (
                "the block's own bind",
                &claimed_text,
                vec![build_tab_bind()],
                true,
            ),
            ("moved away", &claimed_text, vec![], true),
            (
                "own and another",
                &claimed_text,
                vec![build_tab_bind(), build_tab_bind()],
                false,
            ),
            (
                "other case and order",
                "",
                vec![build_bind("meta + tab", "")],
                false,
            ),
            (
                "bound by key code",
                "",
                vec![build_bind("SUPER + code:23", "")],
                false,
            ),
            (
                "another key code",
                "",
                vec![build_bind("SUPER + code:24", "")],
                true,
            ),
            (
                "other modifiers",
                "",
                vec![build_bind("SUPER + SHIFT + Tab", "")],
                true,
            ),
            (
                "bound in a submap",
                "",
                vec![build_bind("SUPER + Tab", "resize")],
                true,
            ),
            ("bound in every submap", "", vec![universal_bind], false),
        ] {
            let lines = format_lines(text, &binds, false, find_test_codes);
            let keys = list_claimed_keys(&lines);
            assert_eq!(keys.contains(&"SUPER + Tab".to_owned()), is_free, "{name}");
            let expected_count = SHELL_LINES.lines().count() - usize::from(!is_free);
            assert_eq!(keys.len(), expected_count, "{name}");
        }
    }

    #[test]
    fn the_game_keys_exist_only_with_games_on() {
        let list_keys = |has_game_keys| {
            list_claimed_keys(&format_lines("", &[], has_game_keys, |_| Vec::new()))
        };
        let game_keys = ["SUPER + G", "SUPER + ALT + G"].map(str::to_owned);
        assert!(!list_keys(false).iter().any(|keys| game_keys.contains(keys)));
        assert!(list_keys(true).ends_with(&game_keys));
    }

    #[test]
    fn the_block_replaces_the_game_block_and_leaves_every_other_line_alone() {
        let starts = [("DP-1".to_owned(), 1)];
        let other_text = workspacekeys::with_keys(&with_lock_keys(CLOSE_SHORTCUT), 5, &starts);
        let old_text =
            other_text.replace(CLOSE_SHORTCUT, &format!("{OLD_GAME_BLOCK}{CLOSE_SHORTCUT}"));
        let lines: Vec<String> = SHELL_LINES.lines().take(2).map(str::to_owned).collect();
        let text = with_shell_keys(&old_text, &lines);
        assert!(text.starts_with(BEGIN_LINE) && text.ends_with(&other_text));
        assert!(!text.contains(OLD_GAME_BEGIN_LINE));
        assert_eq!(with_shell_keys(&text, &lines), text);
        assert_eq!(names(&text), ["Window: Close"]);
        assert_eq!(with_shell_keys(&text, &[]), other_text);
        assert_eq!(with_shell_keys(&old_text, &[]), other_text);
        let reordered_text = workspacekeys::with_keys(&text, 5, &starts);
        assert_eq!(with_shell_keys(&reordered_text, &lines), reordered_text);
        assert_eq!(with_lock_keys(&reordered_text), reordered_text);
    }

    #[test]
    fn the_bar_and_dock_key_works_past_a_shortcut_inhibitor() {
        let line = SHELL_LINES
            .lines()
            .find(|line| parse_bind_line(line).is_some_and(|(keys, _)| keys == "CTRL + Escape"))
            .unwrap();
        assert!(line.contains("hl.dsp.global(\"proscenio:barAndDockToggle\")"));
        assert!(line.contains("dont_inhibit = true"));
    }

    #[test]
    fn every_free_key_is_bound_once_and_a_second_run_writes_nothing() {
        for has_library in [true, false] {
            let Some(state) = FakeConfig::new(has_library, CLOSE_BIND).settle("", true) else {
                return;
            };
            assert_eq!(state.write_count, 1);
            for line in SHELL_LINES.lines().chain(GAME_LINES.lines()) {
                let (keys, count) = parse_bind_line(line).unwrap();
                assert_eq!(state.actions(&keys).len(), count, "{keys}");
            }
        }
    }

    #[test]
    fn defaults_that_still_bind_every_key_keep_them_until_they_stop() {
        for has_library in [true, false] {
            let old_config = FakeConfig::new(has_library, &format_old_defaults());
            let Some(state) = old_config.settle(OLD_GAME_BLOCK, true) else {
                return;
            };
            assert!(state.write_count <= 2);
            for line in SHELL_LINES.lines() {
                let (keys, _) = parse_bind_line(line).unwrap();
                let keys = keys.replace("SUPER + Super_", "SUPER_");
                let actions = state.actions(&keys);
                assert!(!actions.is_empty(), "{keys}");
                assert!(actions.iter().all(|action| action.starts_with("old")));
            }
            assert_eq!(
                state.actions("SUPER + G"),
                ["hl.dsp.global proscenio:gamesToggle"]
            );

            let new_config = FakeConfig::new(has_library, CLOSE_BIND);
            let new_state = new_config.settle(&state.text, true).unwrap();
            assert!(new_state.write_count <= 1);
            assert_eq!(new_state.text, new_config.settle("", true).unwrap().text);
        }
    }

    #[test]
    fn a_users_bind_wins_and_its_key_returns_when_the_bind_goes() {
        for (bound_keys, keys) in [
            ("SUPER + Tab", "SUPER + Tab"),
            ("super+tab", "SUPER + Tab"),
            ("META + Tab", "SUPER + Tab"),
            ("SUPER + code:23", "SUPER + code:23"),
            ("SUPER + G", "SUPER + G"),
        ] {
            for has_library in [true, false] {
                let bind = format!("hl.bind(\"{bound_keys}\", \"mine\")");
                let config = FakeConfig::new(has_library, &bind);
                for text in ["", OLD_GAME_BLOCK] {
                    let Some(state) = config.settle(text, true) else {
                        return;
                    };
                    assert_eq!(state.actions(keys), ["mine"], "{bound_keys}");
                    let is_overview_bound = state.actions("SUPER + Tab") == [OVERVIEW];
                    assert_eq!(is_overview_bound, keys == "SUPER + G", "{bound_keys}");
                    let state_without_bind = FakeConfig::new(has_library, "")
                        .settle(&state.text, true)
                        .unwrap();
                    assert_eq!(state_without_bind.actions("SUPER + Tab"), [OVERVIEW]);
                    assert_eq!(state_without_bind.actions("SUPER + G").len(), 1);
                }
            }
        }
    }

    #[test]
    fn switching_the_shell_keys_off_and_on_keeps_a_changed_shortcut() {
        let config = FakeConfig::new(true, CLOSE_BIND);
        let shortcut_line = "shortcut(\"Shell: Toggle overview\", \"SUPER + Z\", false)\n";
        let Some(state) = config.settle(shortcut_line, true) else {
            return;
        };
        let text_without_block = with_shell_keys(&state.text, &[]);
        assert_eq!(text_without_block, shortcut_line);
        let binds = config.load(&text_without_block).unwrap();
        let keys: Vec<&str> = binds.iter().map(|bind| bind.keys.as_str()).collect();
        assert_eq!(keys, ["SUPER + Q"]);
        let new_state = config.settle(&text_without_block, true).unwrap();
        assert_eq!(new_state.text, state.text);
    }

    #[test]
    fn a_bind_made_below_the_block_takes_the_key() {
        for has_library in [true, false] {
            let Some(state) = FakeConfig::new(has_library, "")
                .settle("hl.bind(\"SUPER + Tab\", \"mine\")\n", true)
            else {
                return;
            };
            assert_eq!(state.actions("SUPER + Tab"), ["mine"]);
        }
    }

    #[test]
    fn a_bind_that_follows_the_block_around_stops_the_rewriting() {
        let text = "alsobind(\"SUPER + Tab\", \"SUPER + code:23\")\n";
        let config = FakeConfig::new(true, "");
        let mut loop_detector = LoopDetector::default();
        let Some(state) = config.settle_with(&mut loop_detector, text, true) else {
            return;
        };
        assert_eq!(state.write_count, 2);
        let mut settle = |text: &str| config.settle_with(&mut loop_detector, text, true).unwrap();
        assert_eq!(settle(&state.text).write_count, 0);
        let fixed_text = state.text.replace(text, "");
        assert_eq!(settle(&fixed_text).actions("SUPER + Tab"), [OVERVIEW]);
    }

    #[test]
    fn a_bind_inside_a_submap_does_not_take_the_key() {
        for has_library in [true, false] {
            let config = FakeConfig::new(
                has_library,
                "hl.define_submap(\"resize\", function() hl.bind(\"SUPER + Tab\", \"mine\") end)",
            );
            let Some(state) = config.settle("", false) else {
                return;
            };
            assert_eq!(state.actions("SUPER + Tab"), ["mine", OVERVIEW]);
        }
    }

    #[test]
    fn shortcut_lines_decide_where_a_key_of_the_shell_ends_up() {
        let user_bind = "hl.bind(\"SUPER + Tab\", \"mine\", { description = \"My: thing\" })\n";
        let cases: [(&str, &str, &str, ActionsByKeys); 14] = [
            (
                "moved away",
                "",
                "shortcut(\"Shell: Toggle overview\", \"SUPER + Z\", false)\n",
                &[("SUPER + Tab", &[]), ("SUPER + Z", &[OVERVIEW])],
            ),
            (
                "removed",
                "",
                "shortcut(\"Shell: Toggle overview\", false, false)\n",
                &[("SUPER + Tab", &[])],
            ),
            (
                "taken by another shortcut and moved",
                CLOSE_BIND,
                "shortcut(\"Window: Close\", \"SUPER + Tab\", false)\nshortcut(\"Shell: Toggle overview\", \"SUPER + Q\", false)\n",
                &[
                    ("SUPER + Tab", &["hl.dsp.window.close"]),
                    ("SUPER + Q", &[OVERVIEW]),
                ],
            ),
            (
                "kept on its own key",
                "",
                "shortcut(\"Input: Switch keyboard layout\", \"SUPER + Space\", false)\n",
                &[(
                    "SUPER + Space",
                    &[
                        "hl.dsp.global proscenio:xkbLayoutNext",
                        "hl.dsp.exec_cmd proscenio ipc show >/dev/null 2>&1 || hyprctl switchxkblayout all next",
                    ],
                )],
            ),
            (
                "a user's bind moved off the key",
                user_bind,
                "shortcut(\"My: thing\", \"SUPER + Z\", false)\n",
                &[("SUPER + Tab", &[OVERVIEW]), ("SUPER + Z", &["mine"])],
            ),
            (
                "moved away from a key the user binds",
                user_bind,
                "shortcut(\"Shell: Toggle overview\", \"SUPER + Z\", false)\n",
                &[("SUPER + Tab", &["mine"]), ("SUPER + Z", &[OVERVIEW])],
            ),
            (
                "another shortcut put on the key of a user's bind that moved",
                &format!("{user_bind}{CLOSE_BIND}"),
                "shortcut(\"Window: Close\", \"SUPER + Tab\", false)\nshortcut(\"My: thing\", \"SUPER + Z\", false)\n",
                &[
                    ("SUPER + Tab", &["hl.dsp.window.close"]),
                    ("SUPER + Z", &["mine"]),
                    ("SUPER + Q", &[]),
                ],
            ),
            (
                "moved onto its own key by key code",
                "",
                "shortcut(\"Shell: Toggle overview\", \"SUPER + code:23\", false)\n",
                &[("SUPER + Tab", &[]), ("SUPER + code:23", &[OVERVIEW])],
            ),
            (
                "a shortcut of several binds moved onto its own key by key code",
                "",
                "shortcut(\"Input: Switch keyboard layout\", \"SUPER + code:65\", false)\n",
                &[
                    ("SUPER + Space", &[]),
                    (
                        "SUPER + code:65",
                        &[
                            "hl.dsp.global proscenio:xkbLayoutNext",
                            "hl.dsp.exec_cmd proscenio ipc show >/dev/null 2>&1 || hyprctl switchxkblayout all next",
                        ],
                    ),
                ],
            ),
            (
                "bound by key code under the shell's own description",
                "hl.bind(\"SUPER + code:23\", \"mine\", { description = \"Shell: Toggle overview\" })\n",
                "",
                &[("SUPER + Tab", &[]), ("SUPER + code:23", &["mine"])],
            ),
            (
                "moved onto its own key by key code by hand",
                "",
                "rebind(\"SUPER + Tab\", \"SUPER + code:23\")\n",
                &[("SUPER + Tab", &[]), ("SUPER + code:23", &[OVERVIEW])],
            ),
            (
                "a key without a description moved onto its own key by key code by hand",
                "",
                "rebind(\"XF86MonBrightnessUp\", \"code:232\")\n",
                &[
                    ("XF86MonBrightnessUp", &[]),
                    (
                        "code:232",
                        &["hl.dsp.exec_cmd proscenio ipc call brightness increment"],
                    ),
                ],
            ),
            (
                "moved away from a key the user binds by key code",
                "hl.bind(\"SUPER + code:23\", \"mine\")\n",
                "shortcut(\"Shell: Toggle overview\", \"SUPER + Z\", false)\n",
                &[
                    ("SUPER + Tab", &[]),
                    ("SUPER + code:23", &["mine"]),
                    ("SUPER + Z", &[OVERVIEW]),
                ],
            ),
            (
                "one shell shortcut on the key of another",
                "",
                "shortcut(\"Input: Switch keyboard layout\", \"SUPER + Tab\", false)\nshortcut(\"Shell: Toggle overview\", \"SUPER + Space\", false)\n",
                &[("SUPER + Space", &[OVERVIEW])],
            ),
        ];
        for (name, config_text, shortcut_lines, expected_actions) in cases {
            let config = FakeConfig::new(true, config_text);
            let Some(state) = config.settle(shortcut_lines, true) else {
                return;
            };
            assert!(state.write_count <= 2, "{name}");
            let is_spare_key_bound = state
                .binds
                .iter()
                .any(|bind| bind.keys.starts_with("code:1"));
            assert!(!is_spare_key_bound, "{name}");
            for (keys, actions) in expected_actions {
                assert_eq!(state.actions(keys), *actions, "{name}: {keys}");
            }
        }
    }

    #[test]
    fn the_shortcuts_page_edits_a_key_of_the_shell_below_the_block() {
        let Some(state) = FakeConfig::new(true, "").settle("", true) else {
            return;
        };
        let keys = [Some("SUPER + Z".to_owned()), None];
        let text = with_shortcut(&state.text, "Workspace: Toggle games", Some(&keys));
        let edited_state = FakeConfig::new(true, "").settle(&text, true).unwrap();
        assert_eq!(edited_state.text, text);
        assert_eq!(edited_state.actions("SUPER + Z").len(), 1);
        assert!(edited_state.actions("SUPER + G").is_empty());
        let reset_text = with_shortcut(&text, "Workspace: Toggle games", None);
        assert_eq!(reset_text, state.text);
    }
}
