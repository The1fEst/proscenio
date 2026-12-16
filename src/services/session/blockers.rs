use serde_json::Value;

const HYPRLAND_DIALOG_CLASS: &str = "hyprland-dialog";
const SHUTDOWN_LOCK: &str = "shutdown";
const BLOCK_MODE: &str = "block";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenWindow {
    pub address: String,
    pub pid: i64,
    pub class: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub class: String,
    pub windows: Vec<OpenWindow>,
}

impl App {
    pub fn newest_window(&self) -> Option<&OpenWindow> {
        self.windows.last()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inhibitor {
    pub who: String,
    pub why: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlockerList {
    pub apps: Vec<App>,
    pub inhibitors: Vec<Inhibitor>,
}

impl BlockerList {
    pub fn is_empty(&self) -> bool {
        self.apps.is_empty() && self.inhibitors.is_empty()
    }
}

pub fn list_process_ids(windows: &[OpenWindow]) -> Vec<i64> {
    let mut pids: Vec<i64> = windows
        .iter()
        .map(|window| window.pid)
        .filter(|pid| *pid > 1)
        .collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

pub fn list_windows(clients: &[Value], own_pid: Option<i64>) -> Vec<OpenWindow> {
    clients
        .iter()
        .filter(|client| client.get("mapped").and_then(Value::as_bool) != Some(false))
        .filter_map(|client| {
            let text = |key: &str| {
                client
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            let window = OpenWindow {
                address: client.get("address")?.as_str()?.to_owned(),
                pid: client.get("pid").and_then(Value::as_i64).unwrap_or(-1),
                class: text("class"),
                title: text("title"),
            };
            let is_nameless = window.class.is_empty() && window.title.is_empty();
            let is_hyprland_dialog = window.class.eq_ignore_ascii_case(HYPRLAND_DIALOG_CLASS);
            (Some(window.pid) != own_pid && !is_nameless && !is_hyprland_dialog).then_some(window)
        })
        .collect()
}

fn shares_app(first: &OpenWindow, second: &OpenWindow) -> bool {
    (first.pid > 0 && first.pid == second.pid)
        || (!first.class.is_empty() && first.class.eq_ignore_ascii_case(&second.class))
}

fn find_root(parents: &[usize], mut index: usize) -> usize {
    while parents[index] != index {
        index = parents[index];
    }
    index
}

pub fn group_apps(windows: Vec<OpenWindow>) -> Vec<App> {
    let mut parents: Vec<usize> = (0..windows.len()).collect();
    for later in 0..windows.len() {
        for earlier in 0..later {
            if shares_app(&windows[earlier], &windows[later]) {
                let (first, second) = (find_root(&parents, earlier), find_root(&parents, later));
                parents[first.max(second)] = first.min(second);
            }
        }
    }
    let mut roots: Vec<usize> = Vec::new();
    let mut apps: Vec<App> = Vec::new();
    for (index, window) in windows.into_iter().enumerate() {
        let app_root = find_root(&parents, index);
        match roots.iter().position(|root| *root == app_root) {
            Some(position) => apps[position].windows.push(window),
            None => {
                roots.push(app_root);
                apps.push(App {
                    class: String::new(),
                    windows: vec![window],
                });
            }
        }
    }
    for app in &mut apps {
        app.class = app
            .windows
            .iter()
            .find(|window| !window.class.is_empty())
            .map(|window| window.class.clone())
            .unwrap_or_default();
    }
    apps
}

pub fn parse_inhibitors(entries: &[(String, String, String, String, u32, u32)]) -> Vec<Inhibitor> {
    entries
        .iter()
        .filter(|(what, _, _, mode, _, _)| {
            mode == BLOCK_MODE && what.split(':').any(|lock| lock == SHUTDOWN_LOCK)
        })
        .map(|(_, who, why, _, _, _)| Inhibitor {
            who: who.clone(),
            why: why.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_window(address: &str, pid: i64, class: &str, title: &str) -> OpenWindow {
        OpenWindow {
            address: address.to_owned(),
            pid,
            class: class.to_owned(),
            title: title.to_owned(),
        }
    }

    #[test]
    fn only_windows_that_can_hold_the_exit_up_are_listed() {
        let clients = [
            json!({"address": "0x1", "pid": 10, "class": "kate", "title": "a.txt", "mapped": true}),
            json!({"address": "0x2", "pid": 77, "class": "dev.fEst.Proscenio", "title": "Settings", "mapped": true}),
            json!({"address": "0x3", "pid": 11, "class": "foot", "title": "", "mapped": false}),
            json!({"address": "0x4", "pid": 12, "class": "", "title": "", "mapped": true}),
            json!({"address": "0x5", "pid": 13, "class": "hyprland-dialog", "title": "Not responding", "mapped": true}),
            json!({"address": "0x6", "pid": 14, "class": "", "title": "untitled", "mapped": true}),
            json!({"address": "0x7", "pid": 15, "class": "foot", "title": "", "mapped": true}),
        ];
        let listed: Vec<String> = list_windows(&clients, Some(77))
            .into_iter()
            .map(|window| window.address)
            .collect();
        assert_eq!(listed, ["0x1", "0x6", "0x7"]);
    }

    #[test]
    fn windows_of_one_process_or_one_class_make_one_app() {
        let apps = group_apps(vec![
            make_window("0x1", 10, "firefox", "Home"),
            make_window("0x2", 20, "kitty", "~"),
            make_window("0x3", 10, "firefox", "News"),
            make_window("0x4", 30, "Kitty", "~/src"),
            make_window("0x5", 10, "xdg-desktop-portal-gtk", "Save changes?"),
        ]);
        let summary: Vec<(&str, Vec<&str>)> = apps
            .iter()
            .map(|app| {
                (
                    app.class.as_str(),
                    app.windows
                        .iter()
                        .map(|window| window.address.as_str())
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("firefox", vec!["0x1", "0x3", "0x5"]),
                ("kitty", vec!["0x2", "0x4"]),
            ]
        );
    }

    #[test]
    fn a_window_joining_two_apps_merges_them() {
        let apps = group_apps(vec![
            make_window("0x1", 10, "a", ""),
            make_window("0x2", 20, "b", ""),
            make_window("0x3", 20, "a", ""),
        ]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].windows.len(), 3);
    }

    #[test]
    fn windows_without_a_process_or_a_class_stay_apart() {
        let apps = group_apps(vec![
            make_window("0x1", -1, "", "one"),
            make_window("0x2", -1, "", "two"),
            make_window("0x3", 0, "", "three"),
        ]);
        assert_eq!(apps.len(), 3);
    }

    #[test]
    fn an_app_is_reached_through_its_newest_window_even_after_two_apps_merge() {
        let apps = group_apps(vec![
            make_window("0x1", 10, "firefox", "Home"),
            make_window("0x2", 20, "other", "Other"),
            make_window("0x3", 20, "firefox", "Save changes?"),
            make_window("0x4", 20, "other", "Last"),
        ]);
        assert_eq!(apps.len(), 1);
        let addresses: Vec<&str> = apps[0]
            .windows
            .iter()
            .map(|window| window.address.as_str())
            .collect();
        assert_eq!(addresses, ["0x1", "0x2", "0x3", "0x4"]);
        assert_eq!(
            apps[0]
                .newest_window()
                .map(|window| window.address.as_str()),
            Some("0x4")
        );
    }

    #[test]
    fn only_block_locks_on_shutdown_are_listed() {
        let entry = |what: &str, mode: &str| {
            (
                what.to_owned(),
                "Backup".to_owned(),
                "Copying files".to_owned(),
                mode.to_owned(),
                1000,
                42,
            )
        };
        let listed = parse_inhibitors(&[
            entry("shutdown", "block"),
            entry("sleep:shutdown", "block"),
            entry("idle:sleep", "block"),
            entry("shutdown", "delay"),
            entry("sleep", "block"),
        ]);
        assert_eq!(listed.len(), 2);
        assert_eq!(
            listed[0],
            Inhibitor {
                who: "Backup".to_owned(),
                why: "Copying files".to_owned()
            }
        );
    }

    #[test]
    fn the_processes_to_stop_are_each_listed_once_and_never_init() {
        let windows = [
            make_window("0x1", 10, "a", ""),
            make_window("0x2", 10, "a", ""),
            make_window("0x3", 1, "b", ""),
            make_window("0x4", -1, "c", ""),
            make_window("0x5", 5, "d", ""),
        ];
        assert_eq!(list_process_ids(&windows), [5, 10]);
    }
}
