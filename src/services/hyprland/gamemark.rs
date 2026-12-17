use serde_json::Value;

use crate::platform::hyprland::gamerules::{self, Settings, WORKSPACE};
use crate::platform::hyprland::gameswitch::{self, is_game};
use crate::platform::hyprland::hypr;
use crate::platform::hyprland::windowfocus::reveal_window;
use crate::services::hyprland::steamgames::is_steam_pid;

#[derive(Debug, PartialEq)]
pub struct GameWindow {
    pub address: String,
    pub class: String,
}

#[derive(Debug, PartialEq)]
enum Action {
    OpenSettings,
    Mark(GameWindow),
    Unmark {
        window: GameWindow,
        is_excluded: bool,
    },
}

pub fn add_games(windows: &[GameWindow], settings: &Settings, should_follow: bool) -> bool {
    let result = gamerules::update(|stored| {
        for window in windows {
            stored
                .excluded_classes
                .retain(|class| *class != window.class);
            if !stored.game_classes.contains(&window.class) {
                stored.game_classes.push(window.class.clone());
            }
        }
    });
    match result {
        Ok(true) => {
            hypr::request("reload");
        }
        Ok(false) => {}
        Err(error) => {
            eprintln!("games: cannot add a game: {error}");
            return false;
        }
    }
    if settings.has_own_workspace {
        let fullscreen_addresses = gameswitch::fetch_fullscreen_addresses();
        for window in windows {
            if !hypr::move_to_special_workspace(&window.address, WORKSPACE, should_follow) {
                eprintln!("games: cannot move {} to {WORKSPACE}", window.address);
                continue;
            }
            gameswitch::make_current(&window.address, &fullscreen_addresses);
        }
    }
    true
}

pub fn toggle(on_games_off: impl FnOnce()) {
    let Some(client) = hypr::json("activewindow") else {
        return;
    };
    let settings = gamerules::read();
    match choose_action(
        &client,
        &settings,
        u64::from(std::process::id()),
        is_steam_pid,
    ) {
        Some(Action::OpenSettings) => on_games_off(),
        Some(Action::Mark(window)) => {
            add_games(&[window], &settings, true);
        }
        Some(Action::Unmark {
            window,
            is_excluded,
        }) => remove_game(&client, &window, is_excluded),
        None => {}
    }
}

fn choose_action(
    client: &Value,
    settings: &Settings,
    own_pid: u64,
    is_steam_process: impl FnOnce(u64) -> bool,
) -> Option<Action> {
    let read_text = |key: &str| client.get(key).and_then(Value::as_str).unwrap_or_default();
    let (address, class) = (read_text("address"), read_text("class"));
    let pid = client.get("pid").and_then(Value::as_u64);
    if address.is_empty() || class.is_empty() || pid == Some(own_pid) {
        return None;
    }
    if !settings.is_enabled || !settings.has_own_workspace {
        return Some(Action::OpenSettings);
    }
    let window = GameWindow {
        address: address.to_owned(),
        class: class.to_owned(),
    };
    if !is_game(client) {
        return Some(Action::Mark(window));
    }
    let is_excluded = gamerules::is_built_in_class(class) || pid.is_some_and(is_steam_process);
    Some(Action::Unmark {
        window,
        is_excluded,
    })
}

fn find_active_workspace(client: &Value, monitors: &[Value]) -> Option<i64> {
    monitors
        .iter()
        .find(|monitor| monitor.get("id").is_some() && monitor.get("id") == client.get("monitor"))?
        .pointer("/activeWorkspace/id")?
        .as_i64()
}

fn remove_game(client: &Value, window: &GameWindow, is_excluded: bool) {
    let monitors = hypr::json("monitors");
    let Some(workspace) = monitors
        .as_ref()
        .and_then(Value::as_array)
        .and_then(|monitors| find_active_workspace(client, monitors))
    else {
        eprintln!(
            "games: cannot find the workspace to return {} to",
            window.address
        );
        return;
    };
    let result = gamerules::update(|stored| {
        stored.game_classes.retain(|class| *class != window.class);
        if is_excluded && !stored.excluded_classes.contains(&window.class) {
            stored.excluded_classes.push(window.class.clone());
        }
    });
    match result {
        Ok(true) => {
            hypr::request("reload");
        }
        Ok(false) => {}
        Err(error) => {
            eprintln!("games: cannot remove a game: {error}");
            return;
        }
    }
    if client.pointer("/workspace/id").and_then(Value::as_i64) == Some(workspace) {
        return;
    }
    if hypr::move_to_workspace(&window.address, workspace as i32) {
        reveal_window(&window.address);
    } else {
        eprintln!(
            "games: cannot move {} to workspace {workspace}",
            window.address
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const OWN_PID: u64 = 7;

    fn build_client(class: &str, pid: u64, tags: Value) -> Value {
        json!({"address": "0x1", "class": class, "pid": pid, "mapped": true, "tags": tags})
    }

    fn build_settings() -> Settings {
        Settings {
            is_enabled: true,
            has_own_workspace: true,
            ..Settings::default()
        }
    }

    fn build_window(class: &str) -> GameWindow {
        GameWindow {
            address: "0x1".to_owned(),
            class: class.to_owned(),
        }
    }

    fn choose(client: &Value, settings: &Settings, is_steam: bool) -> Option<Action> {
        choose_action(client, settings, OWN_PID, |_| is_steam)
    }

    #[test]
    fn a_window_that_is_not_a_game_is_marked() {
        assert_eq!(
            choose(
                &build_client("dota2", 1, json!([])),
                &build_settings(),
                false
            ),
            Some(Action::Mark(build_window("dota2")))
        );
    }

    #[test]
    fn a_game_is_unmarked_and_excluded_only_when_the_rules_would_bring_it_back() {
        let tagged = json!(["proscenio-game*"]);
        for (class, is_steam, is_excluded) in [
            ("dota2", false, false),
            ("dota2", true, true),
            ("steam_app_620", false, true),
            ("gamescope", false, true),
        ] {
            assert_eq!(
                choose(
                    &build_client(class, 1, tagged.clone()),
                    &build_settings(),
                    is_steam
                ),
                Some(Action::Unmark {
                    window: build_window(class),
                    is_excluded
                }),
                "{class} {is_steam}"
            );
        }
    }

    #[test]
    fn a_window_of_a_class_in_both_lists_is_marked_again() {
        let settings = Settings {
            game_classes: vec!["dota2".to_owned()],
            excluded_classes: vec!["dota2".to_owned()],
            ..build_settings()
        };
        assert_eq!(
            choose(&build_client("dota2", 1, json!([])), &settings, false),
            Some(Action::Mark(build_window("dota2")))
        );
    }

    #[test]
    fn switched_off_games_open_the_settings_instead_of_marking() {
        for settings in [
            Settings::default(),
            Settings {
                has_own_workspace: true,
                ..Settings::default()
            },
            Settings {
                is_enabled: true,
                ..Settings::default()
            },
        ] {
            for tags in [json!([]), json!(["proscenio-game*"])] {
                assert_eq!(
                    choose(&build_client("dota2", 1, tags), &settings, false),
                    Some(Action::OpenSettings)
                );
            }
        }
    }

    #[test]
    fn nothing_happens_without_a_window_a_class_or_for_the_shells_own_window() {
        let mut no_address = build_client("dota2", 1, json!([]));
        no_address["address"] = json!("");
        for client in [
            json!({}),
            no_address,
            build_client("", 1, json!([])),
            build_client("dev.fEst.Proscenio", OWN_PID, json!([])),
        ] {
            for settings in [build_settings(), Settings::default()] {
                assert_eq!(choose(&client, &settings, false), None, "{client}");
            }
        }
    }

    #[test]
    fn the_workspace_to_return_to_is_the_one_shown_on_the_monitor_of_the_window() {
        let monitors = vec![
            json!({"id": 0, "activeWorkspace": {"id": 1}}),
            json!({"id": 1, "activeWorkspace": {"id": 12}}),
        ];
        assert_eq!(
            find_active_workspace(&json!({"monitor": 1}), &monitors),
            Some(12)
        );
        assert_eq!(
            find_active_workspace(&json!({"monitor": 5}), &monitors),
            None
        );
        assert_eq!(find_active_workspace(&json!({}), &monitors), None);
    }
}
