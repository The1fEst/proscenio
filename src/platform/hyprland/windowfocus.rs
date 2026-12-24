use serde_json::Value;

use crate::platform::hyprland::gameswitch;
use crate::platform::hyprland::hypr;

#[derive(Debug, PartialEq, Eq)]
enum FocusAction {
    Focus,
    Restore,
    ReturnToGames,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct RevealPlan {
    monitor_to_focus: Option<String>,
    special_to_hide: Option<String>,
}

fn is_minimized(client: &Value) -> bool {
    client
        .pointer("/workspace/name")
        .and_then(Value::as_str)
        .is_some_and(hypr::is_minimized_workspace)
}

fn choose_focus_action(client: &Value, has_games_workspace: impl FnOnce() -> bool) -> FocusAction {
    if !is_minimized(client) {
        FocusAction::Focus
    } else if gameswitch::is_game(client) && has_games_workspace() {
        FocusAction::ReturnToGames
    } else {
        FocusAction::Restore
    }
}

fn is_focused(monitor: &Value) -> bool {
    monitor.get("focused").and_then(Value::as_bool) == Some(true)
}

fn fetch_clients() -> Vec<Value> {
    match hypr::json("clients") {
        Some(Value::Array(clients)) => clients,
        _ => Vec::new(),
    }
}

pub fn focus_window(address: &str) {
    let clients = fetch_clients();
    if let Some(client) = gameswitch::find_client(&clients, address) {
        match choose_focus_action(client, gameswitch::has_games_workspace) {
            FocusAction::Focus => {}
            FocusAction::Restore => restore_to_active_workspace(address),
            FocusAction::ReturnToGames => {
                gameswitch::switch_to(address);
            }
        }
    }
    hypr::focus_window(address);
}

fn restore_to_active_workspace(address: &str) {
    let selector = hypr::json("monitors").and_then(|monitors| {
        let monitor = monitors
            .as_array()?
            .iter()
            .find(|monitor| is_focused(monitor))?;
        hypr::format_workspace_selector(monitor.get("activeWorkspace")?)
    });
    if let Some(selector) = selector {
        hypr::move_to_workspace(address, selector);
    }
}

pub fn reveal_window(address: &str) {
    let mut clients = fetch_clients();
    let is_game = gameswitch::find_client(&clients, address).is_some_and(gameswitch::is_game);
    if is_game && gameswitch::has_games_workspace() && gameswitch::switch_to(address) {
        clients = fetch_clients();
    }
    let plan = gameswitch::find_client(&clients, address)
        .zip(hypr::json("monitors").as_ref().and_then(Value::as_array))
        .map(|(client, monitors)| plan_reveal(client, monitors))
        .unwrap_or_default();
    if let Some(name) = plan.monitor_to_focus {
        hypr::focus_monitor(&name);
    }
    if let Some(name) = plan.special_to_hide {
        hypr::toggle_special_workspace(&name);
    }
    focus_window(address);
}

// Hyprland opens a special workspace on the focused monitor, taking it from the monitor it belongs
// to, and switching to a regular workspace leaves an open special workspace on top.
fn plan_reveal(client: &Value, monitors: &[Value]) -> RevealPlan {
    let is_restored = is_minimized(client);
    let monitor = monitors.iter().find(|monitor| {
        if is_restored {
            is_focused(monitor)
        } else {
            monitor.get("id").is_some() && monitor.get("id") == client.get("monitor")
        }
    });
    let Some(monitor) = monitor else {
        return RevealPlan::default();
    };
    let is_on_special = !is_restored
        && client
            .pointer("/workspace/name")
            .and_then(Value::as_str)
            .is_some_and(|name| name.starts_with(hypr::SPECIAL_PREFIX));
    let special_to_hide = monitor
        .pointer("/specialWorkspace/name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty() && !is_on_special)
        .map(str::to_owned);
    let needs_focus = !is_focused(monitor) && (is_on_special || special_to_hide.is_some());
    RevealPlan {
        monitor_to_focus: monitor
            .get("name")
            .and_then(Value::as_str)
            .filter(|_| needs_focus)
            .map(str::to_owned),
        special_to_hide,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_minimized_game_returns_to_the_games_workspace_and_any_other_minimized_window_is_restored()
    {
        let build_client = |workspace: &str, tags: Value| json!({"mapped": true, "tags": tags, "workspace": {"name": workspace}});
        let game_tags = json!(["proscenio-game*"]);
        for (workspace, tags, has_games_workspace, expected_action) in [
            (
                "special:minimized",
                game_tags.clone(),
                true,
                FocusAction::ReturnToGames,
            ),
            (
                "special:minimized-0x1",
                game_tags.clone(),
                true,
                FocusAction::ReturnToGames,
            ),
            (
                "special:minimized-0x1",
                game_tags.clone(),
                false,
                FocusAction::Restore,
            ),
            (
                "special:minimized",
                game_tags.clone(),
                false,
                FocusAction::Restore,
            ),
            ("special:minimized", json!([]), true, FocusAction::Restore),
            (
                "special:minimized-0x1",
                json!([]),
                true,
                FocusAction::Restore,
            ),
            (
                "special:proscenio-games",
                game_tags.clone(),
                true,
                FocusAction::Focus,
            ),
            ("special:magic", json!([]), true, FocusAction::Focus),
            ("2", game_tags.clone(), true, FocusAction::Focus),
        ] {
            assert_eq!(
                choose_focus_action(&build_client(workspace, tags.clone()), || {
                    has_games_workspace
                }),
                expected_action,
                "{workspace} {tags} {has_games_workspace}"
            );
        }
        assert_eq!(choose_focus_action(&json!({}), || true), FocusAction::Focus);
    }

    #[test]
    fn a_window_is_revealed_on_its_own_monitor_from_under_an_open_special_workspace() {
        let build_monitors = |first_special: &str, second_special: &str| {
            [
                json!({"id": 0, "name": "DP-1", "focused": true,
                    "specialWorkspace": {"name": first_special}}),
                json!({"id": 1, "name": "DP-2", "focused": false,
                    "specialWorkspace": {"name": second_special}}),
            ]
        };
        let games_workspace = "special:proscenio-games";
        for (monitor_id, workspace, specials, monitor_to_focus, special_to_hide) in [
            (0, "3", ("", ""), None, None),
            (0, "3", ("special:magic", ""), None, Some("special:magic")),
            (1, "13", ("special:magic", ""), None, None),
            (
                1,
                "13",
                ("", games_workspace),
                Some("DP-2"),
                Some(games_workspace),
            ),
            (0, games_workspace, ("", ""), None, None),
            (0, games_workspace, ("special:magic", ""), None, None),
            (1, games_workspace, ("", ""), Some("DP-2"), None),
            (
                1,
                games_workspace,
                ("", games_workspace),
                Some("DP-2"),
                None,
            ),
            (1, hypr::MINIMIZED_WORKSPACE, ("", ""), None, None),
            (1, "special:minimized-0x1", ("", ""), None, None),
            (
                1,
                "special:minimized-0x1",
                (games_workspace, ""),
                None,
                Some(games_workspace),
            ),
            (
                1,
                hypr::MINIMIZED_WORKSPACE,
                (games_workspace, ""),
                None,
                Some(games_workspace),
            ),
        ] {
            let client = json!({"monitor": monitor_id, "workspace": {"name": workspace}});
            assert_eq!(
                plan_reveal(&client, &build_monitors(specials.0, specials.1)),
                RevealPlan {
                    monitor_to_focus: monitor_to_focus.map(str::to_owned),
                    special_to_hide: special_to_hide.map(str::to_owned),
                },
                "{workspace} on {monitor_id} with {specials:?}"
            );
        }
        let client = json!({"monitor": -1, "workspace": {"name": games_workspace}});
        assert_eq!(
            plan_reveal(&client, &build_monitors("", "")),
            RevealPlan::default()
        );
    }
}
