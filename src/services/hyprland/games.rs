use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;

use crate::core::listeners::{Listeners, Subscription};
use crate::platform::hyprland::gamerules::TAG;
use crate::services::hyprland::fullscreen::is_on_shown_workspace;
use crate::services::hyprland::hyprstate::{HyprState, Snapshot};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Game {
    pub address: String,
    pub class: String,
    pub title: String,
    pub workspace: String,
    pub visible_monitor: Option<String>,
    pub is_last_focused: bool,
}

impl Game {
    fn is_visible_on(&self, monitor: &str) -> bool {
        self.visible_monitor.as_deref() == Some(monitor)
    }

    pub fn is_focused_on(&self, monitor: &str) -> bool {
        self.is_last_focused && self.is_visible_on(monitor)
    }
}

#[derive(Clone)]
pub struct Games {
    games: Rc<RefCell<Vec<Game>>>,
    listeners: Rc<Listeners>,
}

impl Games {
    pub fn new(hypr: &HyprState) -> Self {
        let games = Games {
            games: Rc::new(RefCell::new(
                find_games(&hypr.snapshot()).unwrap_or_default(),
            )),
            listeners: Rc::default(),
        };
        hypr.subscribe({
            let games = games.clone();
            let hypr = hypr.clone();
            move || games.refresh(&hypr.snapshot())
        })
        .detach();
        games
    }

    pub fn is_empty(&self) -> bool {
        self.games.borrow().is_empty()
    }

    pub fn is_on_screen(&self, monitor: &str) -> bool {
        self.games
            .borrow()
            .iter()
            .any(|game| game.is_visible_on(monitor))
    }

    pub fn is_any_on_screen(&self) -> bool {
        self.games
            .borrow()
            .iter()
            .any(|game| game.visible_monitor.is_some())
    }

    pub fn list(&self) -> Vec<Game> {
        self.games.borrow().clone()
    }

    #[cfg(test)]
    pub fn new_detached(games: Vec<Game>) -> Self {
        Games {
            games: Rc::new(RefCell::new(games)),
            listeners: Rc::default(),
        }
    }

    #[cfg(test)]
    pub fn replace_all(&self, games: Vec<Game>) {
        self.games.replace(games);
        self.listeners.notify();
    }

    pub fn fetch(&self) -> Vec<Game> {
        self.refresh(&Snapshot::fetch());
        self.list()
    }

    pub fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.listeners.add(listener)
    }

    fn refresh(&self, snapshot: &Snapshot) {
        let Some(games) = find_games(snapshot) else {
            return;
        };
        if *self.games.borrow() == games {
            return;
        }
        self.games.replace(games);
        self.listeners.notify();
    }
}

fn find_games(snapshot: &Snapshot) -> Option<Vec<Game>> {
    let clients = snapshot.clients.as_ref()?;
    let monitors = snapshot.monitors.as_ref()?;
    let mut game_clients: Vec<&Value> = clients.iter().filter(|client| is_game(client)).collect();
    game_clients.sort_by_key(|client| read_focus_rank(client));
    Some(
        game_clients
            .into_iter()
            .map(|client| read_game(client, monitors))
            .collect(),
    )
}

fn read_focus_rank(client: &Value) -> u64 {
    client
        .get("focusHistoryID")
        .and_then(Value::as_u64)
        .unwrap_or(u64::MAX)
}

fn read_game(client: &Value, monitors: &[Value]) -> Game {
    let read_text = |pointer: &str| {
        client
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    Game {
        address: read_text("/address"),
        class: read_text("/class"),
        title: read_text("/title"),
        workspace: read_text("/workspace/name"),
        visible_monitor: monitors
            .iter()
            .find(|monitor| is_on_shown_workspace(monitor, client))
            .and_then(|monitor| monitor.get("name"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        is_last_focused: read_focus_rank(client) == 0,
    }
}

pub fn is_game(client: &Value) -> bool {
    let has_tag = client
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| {
            tags.iter()
                .filter_map(Value::as_str)
                .any(|tag| tag.strip_suffix('*').unwrap_or(tag) == TAG)
        });
    has_tag && client.get("mapped").and_then(Value::as_bool) == Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn build_client(address: &str, workspace: Value, focus_id: i64) -> Value {
        json!({
            "address": address,
            "mapped": true,
            "class": "steam_app_620",
            "title": "Portal 2",
            "workspace": workspace,
            "focusHistoryID": focus_id,
            "tags": ["proscenio-game*"],
        })
    }

    fn build_special(name: &str) -> Value {
        json!({"address": name, "type": "special", "name": name})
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
    fn games_are_listed_by_last_focus_with_the_monitor_that_shows_them() {
        let snapshot = Snapshot {
            monitors: Some(vec![
                json!({"name": "DP-1", "activeWorkspace": {"id": 1},
                    "specialWorkspace": build_special("special:proscenio-games")}),
                json!({"name": "DP-2", "activeWorkspace": {"id": 12},
                    "specialWorkspace": {"address": "", "type": "", "name": ""}}),
            ]),
            clients: Some(vec![
                build_client("0x1", build_special("special:magic"), -1),
                build_client("0x2", json!({"id": 12, "name": "12"}), 3),
                json!({"address": "0x3", "mapped": true, "focusHistoryID": 1, "tags": []}),
                build_client("0x4", build_special("special:proscenio-games"), 0),
            ]),
            ..Snapshot::default()
        };
        let build_game =
            |address: &str, workspace: &str, monitor: Option<&str>, is_last_focused: bool| Game {
                address: address.to_owned(),
                class: "steam_app_620".to_owned(),
                title: "Portal 2".to_owned(),
                workspace: workspace.to_owned(),
                visible_monitor: monitor.map(str::to_owned),
                is_last_focused,
            };
        assert_eq!(
            find_games(&snapshot),
            Some(vec![
                build_game("0x4", "special:proscenio-games", Some("DP-1"), true),
                build_game("0x2", "12", Some("DP-2"), false),
                build_game("0x1", "special:magic", None, false),
            ])
        );
    }

    #[test]
    fn a_game_is_on_screen_only_on_the_monitor_that_shows_it() {
        let build_game = |monitor: Option<&str>, is_last_focused: bool| Game {
            visible_monitor: monitor.map(str::to_owned),
            is_last_focused,
            ..Game::default()
        };
        let games = Games::new_detached(vec![
            build_game(Some("DP-1"), false),
            build_game(None, true),
        ]);
        assert!(games.is_on_screen("DP-1"));
        assert!(!games.is_on_screen("DP-2"));
        assert!(!Games::new_detached(vec![build_game(None, true)]).is_on_screen("DP-1"));
        assert!(!Games::new_detached(Vec::new()).is_on_screen("DP-1"));
    }

    #[test]
    fn a_snapshot_without_windows_or_monitors_read_says_nothing_about_games() {
        let clients = vec![build_client("0x1", json!({"id": 1, "name": "1"}), 0)];
        for snapshot in [
            Snapshot::default(),
            Snapshot {
                clients: Some(clients),
                ..Snapshot::default()
            },
        ] {
            assert_eq!(find_games(&snapshot), None);
        }
    }
}
