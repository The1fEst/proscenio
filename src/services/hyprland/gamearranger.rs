use gtk4::{gio, glib};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use crate::platform::hyprland::gameswitch::{
    self, has_game_tag, is_fullscreen, is_game, is_on_games_workspace,
};
use crate::services::hyprland::hyprstate::HyprState;

#[derive(Default)]
struct Tracker {
    is_started: bool,
    known_addresses: HashSet<String>,
    fullscreen_addresses: HashSet<String>,
}

fn read_address(client: &Value) -> &str {
    client
        .get("address")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

impl Tracker {
    fn observe(&mut self, clients: &[Value]) -> Vec<String> {
        let has_newcomer = clients.iter().any(|client| {
            has_game_tag(client)
                && is_on_games_workspace(client)
                && !self.known_addresses.contains(read_address(client))
        });
        let games: Vec<&Value> = clients.iter().filter(|client| is_game(client)).collect();
        let present_addresses: HashSet<String> = games
            .iter()
            .map(|game| read_address(game).to_owned())
            .collect();
        self.fullscreen_addresses
            .retain(|address| present_addresses.contains(address));
        for game in &games {
            if is_fullscreen(game) {
                self.fullscreen_addresses
                    .insert(read_address(game).to_owned());
            } else if !has_newcomer {
                self.fullscreen_addresses.remove(read_address(game));
            }
        }
        let opened_addresses = games
            .iter()
            .filter(|game| {
                is_on_games_workspace(game) && !self.known_addresses.contains(read_address(game))
            })
            .map(|game| read_address(game).to_owned())
            .collect();
        let seeded_addresses: Vec<String> = clients
            .iter()
            .filter(|client| {
                has_game_tag(client)
                    && (!self.is_started || self.known_addresses.contains(read_address(client)))
            })
            .map(|client| read_address(client).to_owned())
            .collect();
        self.known_addresses = present_addresses;
        self.known_addresses.extend(seeded_addresses);
        if std::mem::replace(&mut self.is_started, true) {
            opened_addresses
        } else {
            Vec::new()
        }
    }
}

pub fn start(hypr: &HyprState) {
    let tracker = Rc::new(RefCell::new(Tracker::default()));
    let observe = {
        let hypr = hypr.clone();
        move || {
            let snapshot = hypr.snapshot();
            let Some(clients) = snapshot.clients.as_ref() else {
                return;
            };
            let opened_addresses = tracker.borrow_mut().observe(clients);
            if opened_addresses.is_empty() {
                return;
            }
            let fullscreen_addresses = tracker.borrow().fullscreen_addresses.clone();
            glib::spawn_future_local(async move {
                let _ = gio::spawn_blocking(move || {
                    if !gameswitch::has_games_workspace() {
                        return;
                    }
                    for address in opened_addresses {
                        gameswitch::make_current(&address, &fullscreen_addresses);
                    }
                })
                .await;
            });
        }
    };
    observe();
    hypr.subscribe(observe).detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::hyprland::gamerules::WORKSPACE;
    use serde_json::json;

    fn build_client(address: &str, workspace: &str, is_mapped: bool, fullscreen: i64) -> Value {
        json!({
            "address": address,
            "mapped": is_mapped,
            "workspace": {"name": workspace},
            "tags": ["proscenio-game*"],
            "fullscreen": fullscreen,
        })
    }

    fn build_addresses(addresses: &[&str]) -> HashSet<String> {
        addresses
            .iter()
            .map(|address| (*address).to_owned())
            .collect()
    }

    #[test]
    fn the_games_present_at_the_start_are_not_opened_ones() {
        let mut tracker = Tracker::default();
        let opened_addresses = tracker.observe(&[build_client("0x1", WORKSPACE, true, 2)]);
        assert!(opened_addresses.is_empty());
        assert_eq!(tracker.fullscreen_addresses, build_addresses(&["0x1"]));
        assert!(
            tracker
                .observe(&[build_client("0x1", WORKSPACE, true, 2)])
                .is_empty()
        );
    }

    #[test]
    fn a_game_opening_on_the_games_workspace_is_reported_once_and_the_fullscreen_it_took_is_remembered()
     {
        let mut tracker = Tracker::default();
        tracker.observe(&[build_client("0x1", WORKSPACE, true, 2)]);
        let steps: [(Vec<Value>, Vec<&str>, &[&str]); 4] = [
            (
                vec![
                    build_client("0x1", WORKSPACE, true, 0),
                    build_client("0x2", WORKSPACE, false, 0),
                ],
                vec![],
                &["0x1"],
            ),
            (
                vec![
                    build_client("0x1", WORKSPACE, true, 0),
                    build_client("0x2", WORKSPACE, true, 2),
                ],
                vec!["0x2"],
                &["0x1", "0x2"],
            ),
            (
                vec![
                    build_client("0x1", WORKSPACE, true, 0),
                    build_client("0x2", WORKSPACE, true, 2),
                ],
                vec![],
                &["0x2"],
            ),
            (
                vec![build_client("0x2", WORKSPACE, true, 2)],
                vec![],
                &["0x2"],
            ),
        ];
        for (clients, expected_opened, expected_fullscreen) in steps {
            assert_eq!(tracker.observe(&clients), expected_opened);
            assert_eq!(
                tracker.fullscreen_addresses,
                build_addresses(expected_fullscreen)
            );
        }
    }

    #[test]
    fn a_game_still_loading_at_the_start_is_not_opened_when_it_maps() {
        let mut tracker = Tracker::default();
        tracker.observe(&[
            build_client("0x1", WORKSPACE, true, 2),
            build_client("0x2", WORKSPACE, false, 0),
        ]);
        let loading_clients = [
            build_client("0x1", WORKSPACE, true, 2),
            build_client("0x2", WORKSPACE, false, 0),
        ];
        assert!(tracker.observe(&loading_clients).is_empty());
        let opened_addresses = tracker.observe(&[
            build_client("0x1", WORKSPACE, true, 2),
            build_client("0x2", WORKSPACE, true, 0),
        ]);
        assert!(opened_addresses.is_empty());
    }

    #[test]
    fn a_game_taken_out_of_fullscreen_on_purpose_is_not_remembered_as_fullscreen() {
        let mut tracker = Tracker::default();
        tracker.observe(&[build_client("0x1", WORKSPACE, true, 2)]);
        tracker.observe(&[build_client("0x1", WORKSPACE, true, 0)]);
        assert!(tracker.fullscreen_addresses.is_empty());
    }

    #[test]
    fn only_a_game_that_appears_on_the_games_workspace_is_opened() {
        let mut tracker = Tracker::default();
        tracker.observe(&[]);
        assert!(
            tracker
                .observe(&[
                    build_client("0x1", "2", true, 0),
                    build_client("0x2", "special:minimized-0x2", true, 0),
                ])
                .is_empty()
        );
        assert_eq!(
            tracker.observe(&[
                build_client("0x1", "2", true, 0),
                build_client("0x2", WORKSPACE, true, 0),
            ]),
            Vec::<String>::new()
        );
        assert_eq!(
            tracker.observe(&[
                build_client("0x1", "2", true, 0),
                build_client("0x2", WORKSPACE, true, 0),
                build_client("0x3", WORKSPACE, true, 0),
            ]),
            vec!["0x3".to_owned()]
        );
    }
}
