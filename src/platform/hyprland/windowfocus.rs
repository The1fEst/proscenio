use serde_json::Value;

use crate::platform::hyprland::hypr;

pub const MINIMIZED_WORKSPACE: &str = "special:minimized";

#[derive(Debug, PartialEq, Eq)]
enum FocusAction {
    Focus,
    Restore,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct RevealPlan {
    monitor_to_focus: Option<String>,
    special_to_hide: Option<String>,
}

fn choose_focus_action(client: &Value) -> FocusAction {
    let workspace_name = client.pointer("/workspace/name").and_then(Value::as_str);
    if workspace_name == Some(MINIMIZED_WORKSPACE) {
        FocusAction::Restore
    } else {
        FocusAction::Focus
    }
}

fn find_client<'a>(clients: &'a Value, address: &str) -> Option<&'a Value> {
    clients
        .as_array()?
        .iter()
        .find(|client| client.get("address").and_then(Value::as_str) == Some(address))
}

fn is_focused(monitor: &Value) -> bool {
    monitor.get("focused").and_then(Value::as_bool) == Some(true)
}

pub fn focus_window(address: &str) {
    let restore_workspace_id = hypr::json("clients")
        .as_ref()
        .and_then(|clients| find_client(clients, address))
        .filter(|client| choose_focus_action(client) == FocusAction::Restore)
        .and_then(|_| hypr::json("monitors"))
        .and_then(|monitors| {
            monitors
                .as_array()?
                .iter()
                .find(|monitor| is_focused(monitor))?
                .pointer("/activeWorkspace/id")?
                .as_i64()
        });
    if let Some(id) = restore_workspace_id {
        hypr::move_to_workspace(address, id as i32);
    }
    hypr::focus_window(address);
}

pub fn reveal_window(address: &str) {
    let plan = hypr::json("clients")
        .as_ref()
        .and_then(|clients| find_client(clients, address))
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
    let is_restored = choose_focus_action(client) == FocusAction::Restore;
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
    fn only_a_window_on_the_minimized_workspace_is_restored_when_focused() {
        let choose_action =
            |workspace: &str| choose_focus_action(&json!({"workspace": {"name": workspace}}));
        assert_eq!(choose_action("special:minimized"), FocusAction::Restore);
        assert_eq!(choose_action("special:magic"), FocusAction::Focus);
        assert_eq!(choose_action("2"), FocusAction::Focus);
        assert_eq!(choose_focus_action(&json!({})), FocusAction::Focus);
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
            (1, MINIMIZED_WORKSPACE, ("", ""), None, None),
            (
                1,
                MINIMIZED_WORKSPACE,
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
