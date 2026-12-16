use gtk4::glib;
use gtk4::glib::IntoGStr;
use serde_json::Value;

use crate::panels::dock::preview::Target;
use crate::platform::hyprland::hypr;
use crate::services::hyprland::fullscreen::is_on_shown_workspace;

pub(super) const SEPARATOR: &str = "SEPARATOR";

#[derive(Clone)]
pub(super) struct Window {
    pub(super) address: String,
    pub(super) class: String,
    pub(super) title: String,
    pub(super) is_active: bool,
    pub(super) is_minimized: bool,
    pub(super) is_urgent: bool,
}

pub(super) struct Entry {
    pub(super) id: String,
    pub(super) windows: Vec<Window>,
}

pub(super) struct WindowList {
    pub(super) focused_address: String,
    pub(super) clients: Vec<Value>,
    pub(super) shown_special_workspaces: Option<Vec<String>>,
    pub(super) monitors: Vec<Value>,
}

pub(super) fn fetch_windows() -> WindowList {
    let focused_address = hypr::json("activewindow")
        .and_then(|value| {
            value
                .get("address")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();
    let clients = match hypr::json("clients") {
        Some(Value::Array(clients)) => clients,
        _ => Vec::new(),
    };
    let monitors = match hypr::json("monitors") {
        Some(Value::Array(monitors)) => Some(monitors),
        _ => None,
    };
    let shown_special_workspaces = monitors.as_ref().map(|monitors| {
        monitors
            .iter()
            .filter_map(|monitor| monitor.pointer("/specialWorkspace/name")?.as_str())
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect()
    });
    WindowList {
        focused_address,
        clients,
        shown_special_workspaces,
        monitors: monitors.unwrap_or_default(),
    }
}

pub(super) fn is_monitor_idle(windows: &WindowList, connector: &str) -> bool {
    let Some(monitor) = windows
        .monitors
        .iter()
        .find(|monitor| monitor.get("name").and_then(Value::as_str) == Some(connector))
    else {
        return true;
    };
    !windows.clients.iter().any(|client| {
        client.get("mapped").and_then(Value::as_bool) != Some(false)
            && is_on_shown_workspace(monitor, client)
    })
}

const MINIMIZED_WORKSPACE: &str = "special:minimized";

fn is_minimized(client: &Value, shown_special_workspaces: &[String]) -> bool {
    client.pointer("/workspace/name").and_then(Value::as_str) == Some(MINIMIZED_WORKSPACE)
        && !shown_special_workspaces
            .iter()
            .any(|name| name == MINIMIZED_WORKSPACE)
}

#[derive(Debug, PartialEq, Eq)]
enum FocusAction {
    Focus,
    Restore,
}

fn choose_focus_action(client: &Value) -> FocusAction {
    let workspace_name = client.pointer("/workspace/name").and_then(Value::as_str);
    if workspace_name == Some(MINIMIZED_WORKSPACE) {
        FocusAction::Restore
    } else {
        FocusAction::Focus
    }
}

pub(super) fn focus_window(address: &str) {
    let is_window =
        |client: &&Value| client.get("address").and_then(Value::as_str) == Some(address);
    let restore_workspace_id = hypr::json("clients")
        .as_ref()
        .and_then(Value::as_array)
        .and_then(|clients| clients.iter().find(is_window))
        .filter(|client| choose_focus_action(client) == FocusAction::Restore)
        .and_then(|_| hypr::json("monitors"))
        .and_then(|monitors| {
            monitors
                .as_array()?
                .iter()
                .find(|monitor| monitor.get("focused").and_then(Value::as_bool) == Some(true))?
                .pointer("/activeWorkspace/id")?
                .as_i64()
        });
    if let Some(id) = restore_workspace_id {
        hypr::move_to_workspace(address, id as i32);
    }
    hypr::focus_window(address);
}

pub(super) fn collect_entries(
    pinned_ids: &[String],
    ignore_patterns: &[glib::Regex],
    windows: &WindowList,
    is_urgent_address: impl Fn(&str) -> bool,
) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for id in pinned_ids {
        let id = id.to_lowercase();
        if entries.iter().any(|entry| entry.id == id) {
            continue;
        }
        entries.push(Entry {
            id,
            windows: Vec::new(),
        });
    }
    if !pinned_ids.is_empty() {
        entries.push(Entry {
            id: SEPARATOR.to_owned(),
            windows: Vec::new(),
        });
    }

    for client in &windows.clients {
        if client.get("mapped").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let class = client
            .get("class")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if class.as_str().run_with_gstr(|class| {
            ignore_patterns.iter().any(|pattern| {
                pattern
                    .match_(class, glib::RegexMatchFlags::empty())
                    .is_ok_and(|match_info| match_info.matches())
            })
        }) {
            continue;
        }
        let address = client
            .get("address")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let id = class.to_lowercase();
        let place = match entries.iter().position(|entry| entry.id == id) {
            Some(place) => place,
            None => {
                entries.push(Entry {
                    id: id.clone(),
                    windows: Vec::new(),
                });
                entries.len() - 1
            }
        };
        let is_active = address == windows.focused_address;
        let title = client
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let is_urgent = is_urgent_address(&address);
        entries[place].windows.push(Window {
            address,
            class,
            title,
            is_active,
            is_minimized: windows
                .shown_special_workspaces
                .as_deref()
                .is_some_and(|shown| is_minimized(client, shown)),
            is_urgent,
        });
    }
    entries
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DotStyle {
    Urgent,
    Active,
    Idle,
    Minimized,
}

pub(super) fn choose_dot_styles(windows: &[Window], max_count: usize) -> Vec<DotStyle> {
    let urgent_count = windows.iter().filter(|window| window.is_urgent).count();
    let non_urgent_windows = || windows.iter().filter(|window| !window.is_urgent);
    let shown_count = non_urgent_windows()
        .filter(|window| !window.is_minimized)
        .count();
    let minimized_count = non_urgent_windows().count() - shown_count;
    let shown_style = if non_urgent_windows().any(|window| window.is_active && !window.is_minimized)
    {
        DotStyle::Active
    } else {
        DotStyle::Idle
    };
    let urgent_dots = urgent_count.min(max_count);
    let free_slots = max_count - urgent_dots;
    let hollow_slots = usize::from(minimized_count > 0);
    let shown_dots = shown_count.min(free_slots.saturating_sub(hollow_slots));
    let minimized_dots = minimized_count.min(free_slots - shown_dots);
    std::iter::repeat_n(DotStyle::Urgent, urgent_dots)
        .chain(std::iter::repeat_n(shown_style, shown_dots))
        .chain(std::iter::repeat_n(DotStyle::Minimized, minimized_dots))
        .collect()
}

pub(super) fn targets(windows: &[Window]) -> Vec<Target> {
    windows
        .iter()
        .map(|window| Target {
            address: window.address.clone(),
            title: window.title.clone(),
            is_minimized: window.is_minimized,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_taskbar_groups_mapped_windows_by_class_after_the_pins_and_skips_ignored_ones() {
        let client = |address: &str, class: &str, is_mapped: bool| {
            serde_json::json!({
                "address": address,
                "class": class,
                "title": "",
                "mapped": is_mapped,
            })
        };
        let ignore_patterns = [glib::Regex::new(
            "^Steam_App",
            glib::RegexCompileFlags::CASELESS,
            glib::RegexMatchFlags::empty(),
        )
        .unwrap()
        .unwrap()];
        let entries = collect_entries(
            &["Firefox".to_owned()],
            &ignore_patterns,
            &WindowList {
                focused_address: "0x2".to_owned(),
                clients: vec![
                    client("0x1", "firefox", true),
                    client("0x2", "kitty", true),
                    client("0x3", "steam_app_42", true),
                    client("0x4", "kitty", false),
                ],
                shown_special_workspaces: None,
                monitors: Vec::new(),
            },
            |_| false,
        );
        let summary: Vec<(&str, Vec<(&str, bool)>)> = entries
            .iter()
            .map(|entry| {
                (
                    entry.id.as_str(),
                    entry
                        .windows
                        .iter()
                        .map(|window| (window.address.as_str(), window.is_active))
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("firefox", vec![("0x1", false)]),
                (SEPARATOR, vec![]),
                ("kitty", vec![("0x2", true)]),
            ]
        );
    }

    #[test]
    fn only_a_window_on_the_hidden_minimized_workspace_is_minimized() {
        let client = |address: &str, workspace_type: &str, workspace: &str| {
            serde_json::json!({
                "address": address,
                "class": "kitty",
                "mapped": true,
                "workspace": {"type": workspace_type, "name": workspace},
            })
        };
        let minimized_states = |shown_special_workspaces: Option<Vec<String>>| {
            let entries = collect_entries(
                &[],
                &[],
                &WindowList {
                    focused_address: String::new(),
                    clients: vec![
                        client("0x1", "normal", "1"),
                        client("0x2", "special", "special:minimized"),
                        client("0x3", "special", "special:magic"),
                    ],
                    shown_special_workspaces,
                    monitors: Vec::new(),
                },
                |_| false,
            );
            entries[0]
                .windows
                .iter()
                .map(|window| (window.address.clone(), window.is_minimized))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            minimized_states(Some(vec!["special:magic".to_owned()])),
            [
                ("0x1".to_owned(), false),
                ("0x2".to_owned(), true),
                ("0x3".to_owned(), false)
            ]
        );
        assert_eq!(
            minimized_states(Some(Vec::new())),
            [
                ("0x1".to_owned(), false),
                ("0x2".to_owned(), true),
                ("0x3".to_owned(), false)
            ]
        );
        assert_eq!(
            minimized_states(Some(vec!["special:minimized".to_owned()])),
            [
                ("0x1".to_owned(), false),
                ("0x2".to_owned(), false),
                ("0x3".to_owned(), false)
            ]
        );
        assert!(
            minimized_states(None)
                .iter()
                .all(|(_, is_minimized)| !is_minimized)
        );
    }

    #[test]
    fn a_monitor_is_idle_while_no_mapped_window_is_on_the_workspaces_it_shows() {
        let make_special_workspace =
            |name: &str| serde_json::json!({"address": name, "type": "special", "name": name});
        let empty_workspace = serde_json::json!({"address": "", "type": "", "name": ""});
        let client = |workspace: Value, is_mapped: bool| serde_json::json!({"mapped": is_mapped, "workspace": workspace});
        let make_normal_workspace = |id: i64| serde_json::json!({"id": id, "name": id.to_string()});
        let is_idle = |client: Value| {
            is_monitor_idle(
                &WindowList {
                    focused_address: "0x1".to_owned(),
                    clients: vec![client],
                    shown_special_workspaces: None,
                    monitors: vec![
                        serde_json::json!({"name": "DP-1", "activeWorkspace": {"id": 1}, "specialWorkspace": make_special_workspace("special:games")}),
                        serde_json::json!({"name": "DP-2", "activeWorkspace": {"id": 2}, "specialWorkspace": empty_workspace}),
                        serde_json::json!({"name": "HDMI-A-1", "activeWorkspace": {"id": 3}, "specialWorkspace": make_special_workspace("special:magic")}),
                    ],
                },
                "DP-2",
            )
        };
        assert!(is_idle(client(make_normal_workspace(1), true)));
        assert!(is_idle(client(
            make_special_workspace("special:games"),
            true
        )));
        assert!(is_idle(client(make_normal_workspace(2), false)));
        assert!(!is_idle(client(make_normal_workspace(2), true)));

        let is_hdmi_idle = |client: Value| {
            is_monitor_idle(
                &WindowList {
                    focused_address: "0x1".to_owned(),
                    clients: vec![client],
                    shown_special_workspaces: None,
                    monitors: vec![
                        serde_json::json!({"name": "HDMI-A-1", "activeWorkspace": {"id": 3}, "specialWorkspace": make_special_workspace("special:magic")}),
                    ],
                },
                "HDMI-A-1",
            )
        };
        assert!(!is_hdmi_idle(client(
            make_special_workspace("special:magic"),
            true
        )));
        assert!(is_hdmi_idle(client(
            make_special_workspace("special:games"),
            true
        )));
    }

    #[test]
    fn only_a_window_on_the_minimized_workspace_is_restored_when_focused() {
        let action = |workspace: &str| {
            choose_focus_action(&serde_json::json!({"workspace": {"name": workspace}}))
        };
        assert_eq!(action("special:minimized"), FocusAction::Restore);
        assert_eq!(action("special:magic"), FocusAction::Focus);
        assert_eq!(action("2"), FocusAction::Focus);
        assert_eq!(
            choose_focus_action(&serde_json::json!({})),
            FocusAction::Focus
        );
    }

    #[test]
    fn minimized_dots_come_last_and_the_dots_beyond_the_limit_are_dropped() {
        let window = |is_active: bool, is_minimized: bool| Window {
            address: String::new(),
            class: String::new(),
            title: String::new(),
            is_active,
            is_minimized,
            is_urgent: false,
        };
        let styles = |windows: &[Window]| choose_dot_styles(windows, 3);
        assert_eq!(styles(&[]), []);
        assert_eq!(styles(&[window(false, false)]), [DotStyle::Idle]);
        assert_eq!(
            styles(&[window(false, true), window(true, false)]),
            [DotStyle::Active, DotStyle::Minimized]
        );
        assert_eq!(
            styles(&[
                window(false, true),
                window(false, true),
                window(false, false),
                window(false, false),
            ]),
            [DotStyle::Idle, DotStyle::Idle, DotStyle::Minimized]
        );
        assert_eq!(
            styles(&[
                window(false, false),
                window(false, false),
                window(false, false),
                window(false, true),
            ]),
            [DotStyle::Idle, DotStyle::Idle, DotStyle::Minimized]
        );
        assert_eq!(
            styles(&[window(true, true), window(false, false)]),
            [DotStyle::Idle, DotStyle::Minimized]
        );
    }

    #[test]
    fn urgent_windows_are_marked_and_take_the_first_dots() {
        let client = |address: &str| serde_json::json!({"address": address, "class": "kitty", "mapped": true});
        let entries = collect_entries(
            &[],
            &[],
            &WindowList {
                focused_address: String::new(),
                clients: vec![client("0x1"), client("0x2")],
                shown_special_workspaces: None,
                monitors: Vec::new(),
            },
            |address| address == "0x2",
        );
        let urgent: Vec<bool> = entries[0]
            .windows
            .iter()
            .map(|window| window.is_urgent)
            .collect();
        assert_eq!(urgent, [false, true]);

        let window = |is_minimized: bool, is_urgent: bool| Window {
            address: String::new(),
            class: String::new(),
            title: String::new(),
            is_active: false,
            is_minimized,
            is_urgent,
        };
        let styles = |windows: &[Window]| choose_dot_styles(windows, 3);
        assert_eq!(
            styles(&[window(false, false), window(true, true)]),
            [DotStyle::Urgent, DotStyle::Idle]
        );
        assert_eq!(
            styles(&[
                window(false, false),
                window(false, false),
                window(false, false),
                window(false, true),
            ]),
            [DotStyle::Urgent, DotStyle::Idle, DotStyle::Idle]
        );
        assert_eq!(
            styles(&[
                window(false, true),
                window(false, true),
                window(false, true),
                window(false, true),
            ]),
            [DotStyle::Urgent; 3]
        );
    }
}
