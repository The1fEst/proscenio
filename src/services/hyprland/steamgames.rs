use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Component, Path};
use std::rc::Rc;

use crate::core::listeners::{Listeners, Subscription};
use crate::platform::hyprland::gamerules::{self, Settings, WORKSPACE};
use crate::platform::hyprland::hypr;
use crate::services::hyprland::games::is_game;
use crate::services::hyprland::hyprstate::{HyprState, Snapshot};

const PROC: &str = "/proc";
const APP_ID_VARIABLE: &str = "SteamAppId";
const STEAM_FOLDERS: [&str; 2] = ["steamapps", "compatibilitytools.d"];

#[derive(Debug, PartialEq)]
struct SteamWindow {
    address: String,
    class: String,
}

#[derive(Clone)]
pub struct SteamGameDetector {
    examined_addresses: Rc<RefCell<HashSet<String>>>,
    listeners: Rc<Listeners>,
}

impl SteamGameDetector {
    pub fn new(hypr: &HyprState) -> Self {
        let detector = SteamGameDetector {
            examined_addresses: Rc::default(),
            listeners: Rc::default(),
        };
        detector.detect(&hypr.snapshot());
        hypr.subscribe({
            let detector = detector.clone();
            let hypr = hypr.clone();
            move || detector.detect(&hypr.snapshot())
        })
        .detach();
        detector
    }

    pub fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.listeners.add(listener)
    }

    fn detect(&self, snapshot: &Snapshot) {
        let Some(clients) = snapshot.clients.as_ref() else {
            return;
        };
        let settings = gamerules::read();
        let windows = find_steam_windows(
            clients,
            &settings,
            &mut self.examined_addresses.borrow_mut(),
            Path::new(PROC),
        );
        if windows.is_empty() {
            return;
        }
        let result = gamerules::update(|stored| {
            for window in &windows {
                if !stored.game_classes.contains(&window.class) {
                    stored.game_classes.push(window.class.clone());
                }
            }
        });
        match result {
            Ok(is_changed) => {
                if is_changed {
                    hypr::request("reload");
                }
            }
            Err(error) => {
                eprintln!("games: cannot add a Steam game: {error}");
                return;
            }
        }
        if settings.has_own_workspace {
            for window in &windows {
                hypr::move_to_special_workspace(&window.address, WORKSPACE, !settings.is_silent);
            }
        }
        self.listeners.notify();
    }
}

fn find_steam_windows(
    clients: &[Value],
    settings: &Settings,
    examined_addresses: &mut HashSet<String>,
    proc_root: &Path,
) -> Vec<SteamWindow> {
    if !settings.is_enabled {
        examined_addresses.clear();
        return Vec::new();
    }
    let addresses: HashSet<&str> = clients
        .iter()
        .filter_map(|client| client.get("address").and_then(Value::as_str))
        .collect();
    examined_addresses.retain(|address| addresses.contains(address.as_str()));
    let mut windows = Vec::new();
    for client in clients {
        let read_text = |key: &str| client.get(key).and_then(Value::as_str).unwrap_or_default();
        let (address, class) = (read_text("address"), read_text("class"));
        let is_open = client.get("mapped").and_then(Value::as_bool) == Some(true);
        if !is_open
            || is_game(client)
            || address.is_empty()
            || class.is_empty()
            || !examined_addresses.insert(address.to_owned())
        {
            continue;
        }
        let is_listed = settings
            .game_classes
            .iter()
            .chain(&settings.excluded_classes)
            .any(|listed| listed == class);
        if is_listed {
            continue;
        }
        let pid = client.get("pid").and_then(Value::as_u64);
        if pid.is_some_and(|pid| is_steam_process(proc_root, pid)) {
            windows.push(SteamWindow {
                address: address.to_owned(),
                class: class.to_owned(),
            });
        }
    }
    windows
}

fn is_steam_process(proc_root: &Path, pid: u64) -> bool {
    let folder = proc_root.join(pid.to_string());
    let has_app_id = std::fs::read(folder.join("environ")).is_ok_and(|environ| {
        environ
            .split(|byte| *byte == 0)
            .filter_map(|entry| entry.strip_prefix(format!("{APP_ID_VARIABLE}=").as_bytes()))
            .any(|value| {
                std::str::from_utf8(value)
                    .ok()
                    .and_then(|value| value.parse::<u64>().ok())
                    .is_some_and(|app_id| app_id != 0)
            })
    });
    has_app_id
        && std::fs::read_link(folder.join("exe")).is_ok_and(|executable| {
            executable.components().any(|component| {
                matches!(component, Component::Normal(name) if STEAM_FOLDERS.iter().any(|steam_folder| name == *steam_folder))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    fn build_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "proscenio-steamgames-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn build_process(root: &Path, pid: u64, environ: &str, executable: &str) {
        let folder = root.join(pid.to_string());
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("environ"), environ).unwrap();
        let _ = std::fs::remove_file(folder.join("exe"));
        symlink(executable, folder.join("exe")).unwrap();
    }

    fn build_client(address: &str, class: &str, pid: u64, tags: Value) -> Value {
        json!({"address": address, "class": class, "pid": pid, "mapped": true, "tags": tags})
    }

    fn build_settings() -> Settings {
        Settings {
            is_enabled: true,
            ..Settings::default()
        }
    }

    #[test]
    fn a_process_is_a_steam_game_by_its_app_id_and_where_its_executable_lies() {
        let root = build_root("process");
        let library = "/home/u/.local/share/Steam/steamapps/common/dota 2 beta/dota2";
        let proton = "/home/u/.steam/root/compatibilitytools.d/GE-Proton/files/bin/wine64";
        for (pid, environ, executable, is_expected) in [
            (1, "A=b\0SteamAppId=570\0C=d\0", library, true),
            (2, "SteamAppId=570\0", proton, true),
            (3, "SteamAppId=570\0", "/usr/bin/firefox", false),
            (
                4,
                "SteamAppId=570\0",
                "/home/u/steamapps-notes/firefox",
                false,
            ),
            (5, "SteamAppId=0\0", library, false),
            (6, "SteamAppId=\0", library, false),
            (7, "SteamAppId=abc\0", library, false),
            (8, "XSteamAppId=570\0", library, false),
            (9, "A=b\0", library, false),
        ] {
            build_process(&root, pid, environ, executable);
            assert_eq!(is_steam_process(&root, pid), is_expected, "{pid}");
        }
        assert!(!is_steam_process(&root, 99));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_untagged_open_windows_of_steam_processes_with_an_unlisted_class_are_found() {
        let root = build_root("filter");
        let library = "/steamapps/common/game";
        for pid in 1..=7 {
            build_process(&root, pid, "SteamAppId=570\0", library);
        }
        build_process(&root, 8, "A=b\0", library);
        let mut unmapped = build_client("0x9", "unmapped", 1, json!([]));
        unmapped["mapped"] = json!(false);
        let clients = vec![
            build_client("0x1", "dota2", 1, json!([])),
            build_client("0x2", "tagged", 2, json!(["proscenio-game*"])),
            build_client("0x3", "known", 3, json!([])),
            build_client("0x4", "excluded", 4, json!([])),
            build_client("0x5", "", 5, json!([])),
            build_client("0x6", "browser", 8, json!([])),
            build_client("0x7", "nopid", 0, json!([])),
            unmapped,
        ];
        let settings = Settings {
            game_classes: vec!["known".to_owned()],
            excluded_classes: vec!["excluded".to_owned()],
            ..build_settings()
        };
        assert_eq!(
            find_steam_windows(&clients, &settings, &mut HashSet::new(), &root),
            vec![SteamWindow {
                address: "0x1".to_owned(),
                class: "dota2".to_owned()
            }]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_window_is_examined_once_while_recognition_stays_on() {
        let root = build_root("once");
        let clients = vec![build_client("0x1", "dota2", 1, json!([]))];
        let mut examined_addresses = HashSet::new();
        build_process(&root, 1, "A=b\0", "/steamapps/game");
        assert!(
            find_steam_windows(&clients, &build_settings(), &mut examined_addresses, &root)
                .is_empty()
        );
        build_process(&root, 1, "SteamAppId=570\0", "/steamapps/game");
        assert!(
            find_steam_windows(&clients, &build_settings(), &mut examined_addresses, &root)
                .is_empty()
        );
        assert!(
            find_steam_windows(
                &clients,
                &Settings::default(),
                &mut examined_addresses,
                &root
            )
            .is_empty()
        );
        assert_eq!(
            find_steam_windows(&clients, &build_settings(), &mut examined_addresses, &root).len(),
            1
        );
        assert!(
            find_steam_windows(&[], &build_settings(), &mut examined_addresses, &root).is_empty()
        );
        assert!(examined_addresses.is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_window_without_a_class_is_looked_at_again_when_it_gets_one() {
        let root = build_root("late-class");
        build_process(&root, 1, "SteamAppId=570\0", "/steamapps/game");
        let mut examined_addresses = HashSet::new();
        let mut clients = vec![build_client("0x1", "", 1, json!([]))];
        let settings = build_settings();
        assert!(find_steam_windows(&clients, &settings, &mut examined_addresses, &root).is_empty());
        clients[0]["class"] = json!("dota2");
        assert_eq!(
            find_steam_windows(&clients, &settings, &mut examined_addresses, &root).len(),
            1
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn nothing_is_read_while_recognition_is_off() {
        let clients = vec![build_client("0x1", "dota2", 1, json!([]))];
        let mut examined_addresses = HashSet::new();
        let root = Path::new("/nonexistent");
        assert!(
            find_steam_windows(
                &clients,
                &Settings::default(),
                &mut examined_addresses,
                root
            )
            .is_empty()
        );
        assert!(examined_addresses.is_empty());
    }
}
