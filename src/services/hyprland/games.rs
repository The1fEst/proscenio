use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;

use crate::core::listeners::{Listeners, Subscription};
use crate::platform::hyprland::gamerules::TAG;
use crate::services::hyprland::hyprstate::{HyprState, Snapshot};

#[derive(Clone)]
pub struct Games {
    addresses: Rc<RefCell<Vec<String>>>,
    listeners: Rc<Listeners>,
}

impl Games {
    pub fn new(hypr: &HyprState) -> Self {
        let games = Games {
            addresses: Rc::new(RefCell::new(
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
        self.addresses.borrow().is_empty()
    }

    pub fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.listeners.add(listener)
    }

    fn refresh(&self, snapshot: &Snapshot) {
        let Some(addresses) = find_games(snapshot) else {
            return;
        };
        if *self.addresses.borrow() == addresses {
            return;
        }
        self.addresses.replace(addresses);
        self.listeners.notify();
    }
}

fn find_games(snapshot: &Snapshot) -> Option<Vec<String>> {
    let clients = snapshot.clients.as_ref()?;
    Some(
        clients
            .iter()
            .filter(|client| is_game(client))
            .filter_map(|client| client.get("address").and_then(Value::as_str))
            .map(str::to_owned)
            .collect(),
    )
}

fn is_game(client: &Value) -> bool {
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

    #[test]
    fn a_mapped_window_is_a_game_while_it_carries_the_tag_set_by_a_rule_or_by_hand() {
        let snapshot = Snapshot {
            clients: Some(vec![
                json!({"address": "0x1", "mapped": true, "tags": ["proscenio-game*"]}),
                json!({"address": "0x2", "mapped": true, "tags": ["video", "proscenio-game"]}),
                json!({"address": "0x3", "mapped": true, "tags": ["proscenio-games*", "game"]}),
                json!({"address": "0x4", "mapped": true, "tags": []}),
                json!({"address": "0x5", "mapped": true}),
                json!({"address": "0x6", "mapped": false, "tags": ["proscenio-game*"]}),
            ]),
            ..Snapshot::default()
        };
        assert_eq!(
            find_games(&snapshot),
            Some(vec!["0x1".to_owned(), "0x2".to_owned()])
        );
    }

    #[test]
    fn a_snapshot_without_windows_read_says_nothing_about_games() {
        assert_eq!(find_games(&Snapshot::default()), None);
    }
}
