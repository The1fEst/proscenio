use serde_json::Value;
use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

use crate::platform::hyprland::gamerules::{self, DisplayChoice, TAG, WORKSPACE};
use crate::platform::hyprland::hypr;
use crate::platform::hyprland::monitorrules;

const FULLSCREEN_MODE: i64 = 2;
const GAMESCOPE_CLASS: &str = "gamescope";

static ARRANGE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Default, PartialEq, Eq)]
struct Arrangement {
    addresses_to_hide: Vec<String>,
    addresses_to_restore: Vec<String>,
    is_target_minimized: bool,
}

impl Arrangement {
    fn is_empty(&self) -> bool {
        self.addresses_to_hide.is_empty()
            && self.addresses_to_restore.is_empty()
            && !self.is_target_minimized
    }
}

fn read_text<'a>(client: &'a Value, pointer: &str) -> &'a str {
    client
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

pub fn find_client<'a>(clients: &'a [Value], address: &str) -> Option<&'a Value> {
    clients
        .iter()
        .find(|client| read_text(client, "/address") == address)
}

pub fn has_game_tag(client: &Value) -> bool {
    client
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| {
            tags.iter()
                .filter_map(Value::as_str)
                .any(|tag| tag.strip_suffix('*').unwrap_or(tag) == TAG)
        })
}

pub fn is_game(client: &Value) -> bool {
    has_game_tag(client) && client.get("mapped").and_then(Value::as_bool) == Some(true)
}

pub fn is_on_games_workspace(client: &Value) -> bool {
    read_text(client, "/workspace/name") == WORKSPACE
}

pub fn is_fullscreen(client: &Value) -> bool {
    client.get("fullscreen").and_then(Value::as_i64) == Some(FULLSCREEN_MODE)
}

pub fn has_games_workspace() -> bool {
    let settings = gamerules::read();
    settings.is_enabled && settings.has_own_workspace
}

fn is_same_game(client: &Value, other_client: &Value) -> bool {
    let read_pid = |client: &Value| client.get("pid").and_then(Value::as_i64);
    if read_pid(client).is_some() && read_pid(client) == read_pid(other_client) {
        return true;
    }
    let class = read_text(client, "/class");
    !class.is_empty() && class != GAMESCOPE_CLASS && class == read_text(other_client, "/class")
}

fn read_fullscreen_addresses(clients: &[Value]) -> HashSet<String> {
    clients
        .iter()
        .filter(|client| is_fullscreen(client))
        .map(|client| read_text(client, "/address").to_owned())
        .collect()
}

fn plan_arrangement(clients: &[Value], address: &str) -> Arrangement {
    let Some(target) = find_client(clients, address) else {
        return Arrangement::default();
    };
    let is_target_minimized = hypr::is_minimized_workspace(read_text(target, "/workspace/name"));
    if !is_target_minimized && !is_on_games_workspace(target) {
        return Arrangement::default();
    }
    let addresses_to_hide = clients
        .iter()
        .filter(|client| {
            is_game(client)
                && is_on_games_workspace(client)
                && read_text(client, "/address") != address
                && !is_same_game(client, target)
        })
        .map(|client| read_text(client, "/address").to_owned())
        .collect();
    let addresses_to_restore = clients
        .iter()
        .filter(|client| {
            is_game(client)
                && hypr::is_minimized_workspace(read_text(client, "/workspace/name"))
                && read_text(client, "/address") != address
                && is_same_game(client, target)
        })
        .map(|client| read_text(client, "/address").to_owned())
        .collect();
    Arrangement {
        addresses_to_hide,
        addresses_to_restore,
        is_target_minimized,
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct MonitorPlan {
    monitor_to_focus: Option<String>,
    workspace_monitor: Option<String>,
}

fn plan_monitors(
    display: &DisplayChoice,
    games_monitor: Option<&str>,
    focused_monitor: Option<&str>,
) -> MonitorPlan {
    if *display == DisplayChoice::Automatic {
        return MonitorPlan {
            monitor_to_focus: None,
            workspace_monitor: focused_monitor.or(games_monitor).map(str::to_owned),
        };
    }
    MonitorPlan {
        monitor_to_focus: games_monitor
            .filter(|monitor| focused_monitor != Some(monitor))
            .map(str::to_owned),
        workspace_monitor: games_monitor.map(str::to_owned),
    }
}

fn plan_monitors_on_open(
    settings: &gamerules::Settings,
    games_monitor: Option<&str>,
    main_monitor: Option<&str>,
) -> MonitorPlan {
    let workspace_monitor = if gamerules::is_opening_on_main(settings) {
        main_monitor.or(games_monitor)
    } else {
        games_monitor
    };
    MonitorPlan {
        monitor_to_focus: None,
        workspace_monitor: workspace_monitor.map(str::to_owned),
    }
}

fn find_main_monitor() -> Option<String> {
    let monitors = fetch_list("monitors")?;
    let names: Vec<&str> = monitors
        .iter()
        .map(|monitor| read_text(monitor, "/name"))
        .collect();
    let main = monitorrules::choose_primary(names, &monitorrules::read().primary);
    (!main.is_empty()).then_some(main)
}

fn find_games_monitor(workspaces: &[Value]) -> Option<String> {
    workspaces
        .iter()
        .find(|workspace| read_text(workspace, "/name") == WORKSPACE)
        .map(|workspace| read_text(workspace, "/monitor"))
        .filter(|monitor| !monitor.is_empty())
        .map(str::to_owned)
}

fn find_lost_fullscreen(
    clients: &[Value],
    fullscreen_addresses: &HashSet<String>,
    affected_addresses: &[&str],
) -> Vec<String> {
    affected_addresses
        .iter()
        .filter(|address| fullscreen_addresses.contains(**address))
        .filter(|address| {
            find_client(clients, address).is_some_and(|client| !is_fullscreen(client))
        })
        .map(|address| (*address).to_owned())
        .collect()
}

fn fetch_list(command: &str) -> Option<Vec<Value>> {
    match hypr::json(command) {
        Some(Value::Array(items)) => Some(items),
        _ => None,
    }
}

pub fn fetch_fullscreen_addresses() -> HashSet<String> {
    fetch_list("clients")
        .map(|clients| read_fullscreen_addresses(&clients))
        .unwrap_or_default()
}

pub fn switch_to(address: &str) -> bool {
    arrange(address, None, true)
}

pub fn make_current(address: &str, fullscreen_addresses: &HashSet<String>) {
    arrange(address, Some(fullscreen_addresses), false);
}

fn arrange(
    address: &str,
    fullscreen_addresses: Option<&HashSet<String>>,
    should_follow_focus: bool,
) -> bool {
    let _guard = ARRANGE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(clients) = fetch_list("clients") else {
        return false;
    };
    let fullscreen_addresses = fullscreen_addresses
        .cloned()
        .unwrap_or_else(|| read_fullscreen_addresses(&clients));
    let Some(target) = find_client(&clients, address) else {
        return false;
    };
    if !is_on_games_workspace(target)
        && !hypr::is_minimized_workspace(read_text(target, "/workspace/name"))
    {
        return false;
    }
    let arrangement = plan_arrangement(&clients, address);
    let games_monitor = fetch_list("workspaces")
        .as_deref()
        .and_then(find_games_monitor);
    let monitor_plan = if should_follow_focus {
        plan_monitors(
            &gamerules::read().display,
            games_monitor.as_deref(),
            hypr::focused_monitor().as_deref(),
        )
    } else {
        let settings = gamerules::read();
        let main_monitor = gamerules::is_opening_on_main(&settings)
            .then(find_main_monitor)
            .flatten();
        plan_monitors_on_open(&settings, games_monitor.as_deref(), main_monitor.as_deref())
    };
    let is_moving = games_monitor.is_some() && games_monitor != monitor_plan.workspace_monitor;
    if arrangement.is_empty() && !is_moving {
        return false;
    }
    if let Some(name) = &monitor_plan.monitor_to_focus {
        hypr::focus_monitor(name);
    }
    if is_moving && let Some(name) = &monitor_plan.workspace_monitor {
        hypr::move_workspace_to_monitor(WORKSPACE, name);
    }
    for hidden_address in &arrangement.addresses_to_hide {
        let workspace = hypr::format_minimized_workspace(hidden_address);
        if !hypr::move_to_special_workspace(hidden_address, &workspace, false) {
            eprintln!("games: cannot move {hidden_address} to {workspace}");
        }
    }
    let incoming_addresses = arrangement
        .addresses_to_restore
        .iter()
        .map(String::as_str)
        .chain(arrangement.is_target_minimized.then_some(address));
    for incoming_address in incoming_addresses {
        if !hypr::move_to_special_workspace(incoming_address, WORKSPACE, false) {
            eprintln!("games: cannot move {incoming_address} to {WORKSPACE}");
        }
    }
    if !is_moving
        && let Some(monitor) = monitor_plan.workspace_monitor
        && fetch_list("workspaces")
            .as_deref()
            .and_then(find_games_monitor)
            .is_some_and(|current_monitor| current_monitor != monitor)
    {
        hypr::move_workspace_to_monitor(WORKSPACE, &monitor);
    }
    let affected_addresses: Vec<&str> = arrangement
        .addresses_to_hide
        .iter()
        .map(String::as_str)
        .chain([address])
        .collect();
    if let Some(clients) = fetch_list("clients") {
        for windowed_address in
            find_lost_fullscreen(&clients, &fullscreen_addresses, &affected_addresses)
        {
            hypr::enter_fullscreen(&windowed_address);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn build_client(address: &str, workspace: &str, pid: i64, class: &str) -> Value {
        json!({
            "address": address,
            "mapped": true,
            "class": class,
            "pid": pid,
            "workspace": {"name": workspace},
            "tags": ["proscenio-game*"],
            "fullscreen": 2,
        })
    }

    fn build_addresses(addresses: &[&str]) -> HashSet<String> {
        addresses
            .iter()
            .map(|address| (*address).to_owned())
            .collect()
    }

    #[test]
    fn a_mapped_window_is_a_game_while_it_carries_the_tag_set_by_a_rule_or_by_hand() {
        for (is_mapped, tags, is_expected) in [
            (true, json!(["proscenio-game*"]), true),
            (true, json!(["video", "proscenio-game"]), true),
            (true, json!(["proscenio-games*", "game"]), false),
            (true, json!([]), false),
            (true, Value::Null, false),
            (false, json!(["proscenio-game*"]), false),
        ] {
            let client = json!({"mapped": is_mapped, "tags": tags});
            assert_eq!(is_game(&client), is_expected, "{client}");
        }
    }

    #[test]
    fn windows_are_one_game_by_process_or_by_class_except_the_class_every_gamescope_game_shares() {
        for (first_window, second_window, is_expected) in [
            (("a", 1), ("b", 1), true),
            (("a", 1), ("a", 2), true),
            (("a", 1), ("b", 2), false),
            (("gamescope", 1), ("gamescope", 2), false),
            (("gamescope", 1), ("gamescope", 1), true),
            (("", 1), ("", 2), false),
        ] {
            assert_eq!(
                is_same_game(
                    &build_client("0x1", "", first_window.1, first_window.0),
                    &build_client("0x2", "", second_window.1, second_window.0)
                ),
                is_expected,
                "{first_window:?} {second_window:?}"
            );
        }
    }

    #[test]
    fn the_other_games_on_the_games_workspace_are_put_away_for_a_game_that_comes_in() {
        let minimized_workspace = "special:minimized-0x3";
        for (target, expected_arrangement) in [
            (
                "0x1",
                Arrangement {
                    addresses_to_hide: vec!["0x2".to_owned()],
                    addresses_to_restore: vec!["0xa".to_owned()],
                    is_target_minimized: false,
                },
            ),
            (
                "0x3",
                Arrangement {
                    addresses_to_hide: ["0x1", "0x2", "0x5", "0x6"].map(str::to_owned).to_vec(),
                    addresses_to_restore: vec!["0x8".to_owned()],
                    is_target_minimized: true,
                },
            ),
            ("0x4", Arrangement::default()),
            ("0x9", Arrangement::default()),
        ] {
            let clients = vec![
                build_client("0x1", WORKSPACE, 1, "a"),
                build_client("0x2", WORKSPACE, 2, "b"),
                build_client("0x3", minimized_workspace, 3, "c"),
                build_client("0x4", "2", 4, "d"),
                build_client("0x5", WORKSPACE, 1, "e"),
                build_client("0x6", WORKSPACE, 6, "a"),
                build_client("0x8", "special:minimized-0x8", 3, "f"),
                build_client("0xa", "special:minimized-0xa", 1, "g"),
                json!({"address": "0x7", "mapped": true, "workspace": {"name": WORKSPACE}, "tags": []}),
            ];
            assert_eq!(
                plan_arrangement(&clients, target),
                expected_arrangement,
                "{target}"
            );
        }
    }

    #[test]
    fn a_game_is_shown_on_the_focused_monitor_with_automatic_and_on_its_own_monitor_otherwise() {
        let build_plan =
            |monitor_to_focus: Option<&str>, workspace_monitor: Option<&str>| MonitorPlan {
                monitor_to_focus: monitor_to_focus.map(str::to_owned),
                workspace_monitor: workspace_monitor.map(str::to_owned),
            };
        let named = DisplayChoice::Named("DP-2".to_owned());
        for (display, games_monitor, focused_monitor, expected_plan) in [
            (
                DisplayChoice::Automatic,
                Some("DP-2"),
                Some("DP-1"),
                build_plan(None, Some("DP-1")),
            ),
            (
                DisplayChoice::Automatic,
                Some("DP-2"),
                Some("DP-2"),
                build_plan(None, Some("DP-2")),
            ),
            (
                DisplayChoice::Automatic,
                None,
                Some("DP-1"),
                build_plan(None, Some("DP-1")),
            ),
            (
                DisplayChoice::Automatic,
                Some("DP-2"),
                None,
                build_plan(None, Some("DP-2")),
            ),
            (
                DisplayChoice::Main,
                Some("DP-2"),
                Some("DP-1"),
                build_plan(Some("DP-2"), Some("DP-2")),
            ),
            (
                named.clone(),
                Some("DP-2"),
                None,
                build_plan(Some("DP-2"), Some("DP-2")),
            ),
            (
                named.clone(),
                Some("DP-2"),
                Some("DP-2"),
                build_plan(None, Some("DP-2")),
            ),
            (named, None, Some("DP-1"), build_plan(None, None)),
        ] {
            assert_eq!(
                plan_monitors(&display, games_monitor, focused_monitor),
                expected_plan,
                "{display:?} {games_monitor:?} {focused_monitor:?}"
            );
        }
    }

    #[test]
    fn an_opened_game_brings_an_automatic_workspace_to_the_main_display() {
        let build_settings = |display: DisplayChoice, is_silent: bool| gamerules::Settings {
            is_enabled: true,
            has_own_workspace: true,
            is_silent,
            display,
            ..gamerules::Settings::default()
        };
        let named = DisplayChoice::Named("DP-2".to_owned());
        for (settings, games_monitor, main_monitor, expected_monitor) in [
            (
                build_settings(DisplayChoice::Automatic, false),
                Some("DP-2"),
                Some("DP-1"),
                Some("DP-1"),
            ),
            (
                build_settings(DisplayChoice::Automatic, false),
                Some("DP-2"),
                None,
                Some("DP-2"),
            ),
            (
                build_settings(DisplayChoice::Automatic, true),
                Some("DP-2"),
                Some("DP-1"),
                Some("DP-2"),
            ),
            (
                build_settings(DisplayChoice::Main, false),
                Some("DP-2"),
                Some("DP-1"),
                Some("DP-2"),
            ),
            (
                build_settings(named, false),
                Some("DP-2"),
                Some("DP-1"),
                Some("DP-2"),
            ),
        ] {
            assert_eq!(
                plan_monitors_on_open(&settings, games_monitor, main_monitor),
                MonitorPlan {
                    monitor_to_focus: None,
                    workspace_monitor: expected_monitor.map(str::to_owned),
                },
                "{settings:?} {games_monitor:?} {main_monitor:?}"
            );
        }
    }

    #[test]
    fn the_games_workspace_is_remembered_by_its_monitor() {
        let workspaces = vec![
            json!({"name": "1", "monitor": "DP-1"}),
            json!({"name": WORKSPACE, "monitor": "DP-2"}),
        ];
        assert_eq!(find_games_monitor(&workspaces), Some("DP-2".to_owned()));
        assert_eq!(find_games_monitor(&workspaces[..1]), None);
        assert_eq!(
            find_games_monitor(&[json!({"name": WORKSPACE, "monitor": ""})]),
            None
        );
    }

    #[test]
    fn fullscreen_is_given_back_only_to_an_affected_window_that_had_it_and_lost_it() {
        let mut windowed_client = build_client("0x2", WORKSPACE, 2, "b");
        windowed_client["fullscreen"] = json!(0);
        let mut other_windowed_client = build_client("0x3", WORKSPACE, 3, "c");
        other_windowed_client["fullscreen"] = json!(0);
        let clients = vec![
            build_client("0x1", WORKSPACE, 1, "a"),
            windowed_client,
            other_windowed_client,
        ];
        let fullscreen_addresses = build_addresses(&["0x1", "0x2"]);
        assert_eq!(
            find_lost_fullscreen(
                &clients,
                &fullscreen_addresses,
                &["0x1", "0x2", "0x3", "0x9"]
            ),
            vec!["0x2".to_owned()]
        );
        assert_eq!(
            read_fullscreen_addresses(&clients),
            build_addresses(&["0x1"])
        );
    }
}
