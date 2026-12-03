use serde_json::Value;
use std::collections::HashSet;

use super::REGION_RADIUS;
use crate::platform::hyprland::hypr;

#[derive(Clone)]
pub(super) struct Target {
    pub(super) bounds: [f64; 4],
    pub(super) label: String,
    pub(super) radius: f64,
}

fn intersection_over_union(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    let left = a[0].max(b[0]);
    let top = a[1].max(b[1]);
    let right = (a[0] + a[2]).min(b[0] + b[2]);
    let bottom = (a[1] + a[3]).min(b[1] + b[3]);
    let intersection = (right - left).max(0.0) * (bottom - top).max(0.0);
    let union = a[2] * a[3] + b[2] * b[3] - intersection;
    if union > 0.0 {
        intersection / union
    } else {
        0.0
    }
}

fn pair(value: &Value, key: &str) -> (f64, f64) {
    let list = value.get(key).and_then(Value::as_array);
    let read_number = |index: usize| {
        list.and_then(|list| list.get(index))
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
    };
    (read_number(0), read_number(1))
}

#[derive(Default)]
pub(super) struct TitleBars {
    height: f64,
    addresses: HashSet<String>,
}

impl TitleBars {
    pub(super) fn read() -> Self {
        let Some(height) = hypr::option_int("plugin:proscenio_hyprland:bars:height") else {
            return Self::default();
        };
        Self {
            height: height as f64,
            addresses: hypr::json("proscenio_hyprland bars")
                .and_then(|reply| serde_json::from_value(reply).ok())
                .unwrap_or_default(),
        }
    }
}

fn window_area(client: &Value, title_bars: &TitleBars) -> ((f64, f64), (f64, f64)) {
    let (position, size) = (pair(client, "at"), pair(client, "size"));
    let has_title_bar = client
        .get("address")
        .and_then(Value::as_str)
        .is_some_and(|address| title_bars.addresses.contains(address));
    if has_title_bar {
        let height = title_bars.height;
        ((position.0, position.1 - height), (size.0, size.1 + height))
    } else {
        (position, size)
    }
}

fn is_fullscreen(client: &Value) -> bool {
    client
        .get("fullscreen")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        > 0
}

fn order_by_stacking(mut clients: Vec<Value>) -> Vec<Value> {
    let is_floating =
        |client: &Value| client.get("floating").and_then(Value::as_bool) == Some(true);
    let is_over_fullscreen = |client: &Value| {
        is_floating(client)
            && client.get("allowedOverFullscreen").and_then(Value::as_bool) == Some(true)
    };
    if clients.iter().any(is_fullscreen) {
        clients.retain(|client| is_fullscreen(client) || is_over_fullscreen(client));
    }
    clients.sort_by_key(|client| {
        let focus_history_id = client
            .get("focusHistoryID")
            .and_then(Value::as_i64)
            .unwrap_or(i64::MAX);
        (
            is_fullscreen(client),
            !is_floating(client),
            if is_floating(client) {
                focus_history_id
            } else {
                0
            },
        )
    });
    clients
}

fn order_by_workspace_stack(
    clients: Vec<Value>,
    active_workspace_name: &str,
    special_workspace_name: Option<&str>,
) -> Vec<Value> {
    let order_on_workspace = |workspace_name: &str| {
        order_by_stacking(
            clients
                .iter()
                .filter(|client| {
                    client.pointer("/workspace/name").and_then(Value::as_str)
                        == Some(workspace_name)
                })
                .cloned()
                .collect(),
        )
    };
    let mut stack = special_workspace_name
        .map(order_on_workspace)
        .unwrap_or_default();
    if !stack.iter().any(is_fullscreen) {
        stack.extend(order_on_workspace(active_workspace_name));
    }
    stack
}

pub(super) fn targets(
    name: &str,
    offset: (f64, f64),
    title_bars: &TitleBars,
) -> (Vec<Target>, Vec<Target>) {
    let monitor = hypr::json("monitors")
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .find(|entry| entry.get("name").and_then(Value::as_str) == Some(name));
    let active_workspace_name = monitor
        .as_ref()
        .and_then(|entry| entry.pointer("/activeWorkspace/name"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let special_workspace_name = monitor
        .as_ref()
        .and_then(|entry| entry.pointer("/specialWorkspace/name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let bounds = |position: (f64, f64), size: (f64, f64)| {
        [position.0 - offset.0, position.1 - offset.1, size.0, size.1]
    };
    let number = |value: &Value, key: &str| value.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    let layers: Vec<Target> = hypr::json("layers")
        .and_then(|value| value.get(name)?.pointer("/levels/2")?.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|layer| {
            let namespace = layer.get("namespace")?.as_str()?.to_owned();
            if [":bar", ":verticalBar", ":dock"]
                .iter()
                .any(|excluded| namespace.contains(excluded))
            {
                return None;
            }
            Some(Target {
                bounds: bounds(
                    (number(layer, "x"), number(layer, "y")),
                    (number(layer, "w"), number(layer, "h")),
                ),
                label: namespace,
                radius: REGION_RADIUS,
            })
        })
        .collect();
    let clients = order_by_workspace_stack(
        hypr::json("clients")
            .and_then(|value| value.as_array().cloned())
            .unwrap_or_default(),
        &active_workspace_name,
        special_workspace_name.as_deref(),
    );
    let default_rounding = hypr::option_int("decoration:rounding").unwrap_or(0) as f64;
    let window_rounding = |client: &Value| {
        if client
            .get("fullscreen")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            >= 2
        {
            return 0.0;
        }
        client
            .get("address")
            .and_then(Value::as_str)
            .and_then(|address| hypr::request(&format!("getprop address:{address} rounding")))
            .and_then(|reply| reply.trim().parse::<f64>().ok())
            .unwrap_or(default_rounding)
    };
    let windows = clients
        .iter()
        .map(|client| Target {
            bounds: {
                let (position, size) = window_area(client, title_bars);
                bounds(position, size)
            },
            label: client
                .get("class")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            radius: window_rounding(client),
        })
        .filter(|window| {
            layers
                .iter()
                .all(|layer| intersection_over_union(&window.bounds, &layer.bounds) <= 0.0)
        })
        .collect();
    (windows, layers)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn build_stacked_client(
        class: &str,
        floating: bool,
        fullscreen: i64,
        allowed_over_fullscreen: bool,
        focus_history_id: i64,
    ) -> Value {
        json!({
            "class": class,
            "floating": floating,
            "fullscreen": fullscreen,
            "allowedOverFullscreen": allowed_over_fullscreen,
            "focusHistoryID": focus_history_id,
        })
    }

    #[test]
    fn fullscreen_window_hides_what_is_not_allowed_over_it() {
        let cases = [
            (
                "no fullscreen",
                vec![
                    build_stacked_client("tiled", false, 0, false, 3),
                    build_stacked_client("back", true, 0, false, 2),
                    build_stacked_client("front", true, 0, false, 0),
                ],
                vec!["front", "back", "tiled"],
            ),
            (
                "tiled fullscreen",
                vec![
                    build_stacked_client("sibling", false, 0, false, 2),
                    build_stacked_client("full", false, 2, false, 0),
                    build_stacked_client("hidden", true, 0, false, 1),
                ],
                vec!["full"],
            ),
            (
                "allowed over fullscreen",
                vec![
                    build_stacked_client("full", false, 2, false, 0),
                    build_stacked_client("pinned", true, 0, true, 1),
                    build_stacked_client("hidden", true, 0, false, 2),
                ],
                vec!["pinned", "full"],
            ),
            (
                "floating fullscreen",
                vec![
                    build_stacked_client("full", true, 2, false, 0),
                    build_stacked_client("pinned", true, 0, true, 1),
                    build_stacked_client("tiled", false, 0, false, 2),
                ],
                vec!["pinned", "full"],
            ),
            (
                "maximized",
                vec![
                    build_stacked_client("full", false, 1, false, 1),
                    build_stacked_client("sibling", false, 0, false, 0),
                ],
                vec!["full"],
            ),
        ];
        for (name, clients, expected) in cases {
            let ordered = order_by_stacking(clients);
            let classes: Vec<&str> = ordered
                .iter()
                .map(|client| client["class"].as_str().unwrap())
                .collect();
            assert_eq!(classes, expected, "{name}");
        }
    }

    #[test]
    fn special_workspace_windows_come_first_and_fullscreen_applies_per_workspace() {
        let build_client = |class: &str,
                            workspace: &str,
                            fullscreen: i64,
                            focus_history_id: i64| {
            let mut client = build_stacked_client(class, true, fullscreen, false, focus_history_id);
            client["workspace"] = match workspace.strip_prefix("special:") {
                Some(_) => json!({ "address": workspace, "type": "special", "name": workspace }),
                None => json!({ "id": workspace.parse::<i64>().unwrap(), "name": workspace }),
            };
            client
        };
        let cases = [
            (
                "special above normal",
                vec![
                    build_client("normal", "6", 0, 0),
                    build_client("special", "special:magic", 0, 1),
                    build_client("elsewhere", "7", 0, 2),
                ],
                Some("special:magic"),
                vec!["special", "normal"],
            ),
            (
                "special hidden",
                vec![
                    build_client("normal", "6", 0, 0),
                    build_client("special", "special:magic", 0, 1),
                ],
                None,
                vec!["normal"],
            ),
            (
                "normal fullscreen keeps special",
                vec![
                    build_client("full", "6", 2, 0),
                    build_client("special", "special:magic", 0, 1),
                ],
                Some("special:magic"),
                vec!["special", "full"],
            ),
            (
                "special fullscreen drops normal",
                vec![
                    build_client("normal", "6", 0, 0),
                    build_client("full", "special:magic", 2, 1),
                    build_client("hidden", "special:magic", 0, 2),
                ],
                Some("special:magic"),
                vec!["full"],
            ),
        ];
        for (name, clients, special_workspace_name, expected) in cases {
            let ordered = order_by_workspace_stack(clients, "6", special_workspace_name);
            let classes: Vec<&str> = ordered
                .iter()
                .map(|client| client["class"].as_str().unwrap())
                .collect();
            assert_eq!(classes, expected, "{name}");
        }
    }

    #[test]
    fn title_bar_extends_a_window_upward_only_when_the_plugin_lists_it() {
        let build_client =
            |address: Value| json!({ "at": [100, 200], "size": [800, 600], "address": address });
        let listed_bars = TitleBars {
            height: 40.0,
            addresses: HashSet::from(["0x1a".to_owned()]),
        };
        let bare = ((100.0, 200.0), (800.0, 600.0));
        let with_bar = ((100.0, 160.0), (800.0, 640.0));
        let cases = [
            ("listed", json!("0x1a"), &listed_bars, with_bar),
            ("not listed", json!("0x2b"), &listed_bars, bare),
            ("no address", Value::Null, &listed_bars, bare),
            ("no plugin", json!("0x1a"), &TitleBars::default(), bare),
        ];
        for (name, address, title_bars, expected) in cases {
            assert_eq!(
                window_area(&build_client(address), title_bars),
                expected,
                "{name}"
            );
        }
    }
}
