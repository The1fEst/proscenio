use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

use super::images::{
    is_stored_image, named_icon, resolve_file_location, resolve_image_location, to_stored_image,
};
use super::{Notification, Notifications};
use crate::services::files::encryption::FileGroup;

pub(super) const FILE_NAME: &str = "cache/notifications.json";

pub(super) const FILE_GROUP: FileGroup = FileGroup {
    folder: "cache",
    contains: |file_name| file_name == "notifications.json",
    merge: Some(merge_history_files),
};

pub(super) type HistoryKey = (u32, i64);

impl Notification {
    pub(super) fn history_key(&self) -> HistoryKey {
        (self.id, self.time_millis)
    }

    fn to_json(&self) -> Value {
        json!({
            "notificationId": self.id,
            "actions": self.actions.iter().map(|(identifier, text)| json!({
                "identifier": identifier,
                "text": text,
            })).collect::<Vec<_>>(),
            "appIcon": self.app_icon,
            "appName": self.app_name,
            "body": self.body,
            "image": self.image,
            "summary": self.summary,
            "time": self.time_millis,
            "urgency": self.urgency.to_string(),
        })
    }

    fn from_json(entry: &Value) -> Option<Self> {
        let string = |key: &str| {
            entry
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let id = entry.get("notificationId").and_then(Value::as_u64)? as u32;
        Some(Notification {
            id,
            actions: Vec::new(),
            reply: None,
            app_icon: string("appIcon"),
            app_name: string("appName"),
            body: string("body"),
            image: to_stored_image(id, string("image")),
            summary: string("summary"),
            time_millis: entry.get("time").and_then(Value::as_i64).unwrap_or(0),
            urgency: string("urgency").parse().unwrap_or(1),
            is_transient: false,
            is_popup: false,
            timeout_millis: 0,
        })
    }
}

impl Notifications {
    pub(super) fn load_history(&self, contents: &[u8]) {
        let unknown_removed_ids = self.unknown_removed_ids.take();
        let (removed_entries, stored_entries): (Vec<_>, Vec<_>) = restore_history(contents)
            .into_iter()
            .partition(|entry| unknown_removed_ids.contains(&entry.id));
        for entry in &removed_entries {
            self.remove_stored_image(&entry.image);
            self.emit_closed(entry.id, 3);
        }
        let recent_entries = self.list.take();
        let list = merge_histories(stored_entries, recent_entries, &self.removed_keys.take());
        let highest_id = list.iter().map(|entry| entry.id).max().unwrap_or(0);
        self.next_id
            .set(self.next_id.get().max(highest_id.saturating_add(1)));
        self.list.replace(list);
        self.trim_history();
        let has_history = !contents.is_empty() || !self.list.borrow().is_empty();
        if has_history && serialize_history(&self.list.borrow()) != contents {
            self.save_history();
        }
        self.announce();
    }

    pub(super) fn save_history(&self) {
        if self.history.is_loaded() {
            self.history.save(serialize_history(&self.list.borrow()));
        }
    }

    pub(super) fn record_unknown_removal(&self, id: u32) {
        if id != 0 && !self.history.is_loaded() {
            self.unknown_removed_ids.borrow_mut().insert(id);
        }
    }

    pub(super) fn record_removal(&self, notification: &Notification) {
        if !self.history.is_loaded() {
            self.removed_keys
                .borrow_mut()
                .insert(notification.history_key());
        }
    }
}

fn parse_history(bytes: &[u8]) -> Vec<Notification> {
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|value| value.as_array().cloned())
        .map(|entries| entries.iter().filter_map(Notification::from_json).collect())
        .unwrap_or_default()
}

fn serialize_history(list: &[Notification]) -> Vec<u8> {
    let entries: Vec<Value> = list.iter().map(Notification::to_json).collect();
    serde_json::to_vec_pretty(&Value::Array(entries)).unwrap_or_default()
}

fn merge_history_files(stored_bytes: &[u8], recent_bytes: &[u8]) -> Vec<u8> {
    serialize_history(&merge_histories(
        parse_history(stored_bytes),
        parse_history(recent_bytes),
        &HashSet::new(),
    ))
}

fn merge_histories(
    stored_entries: Vec<Notification>,
    recent_entries: Vec<Notification>,
    removed_keys: &HashSet<HistoryKey>,
) -> Vec<Notification> {
    let recent_keys: HashSet<HistoryKey> = recent_entries
        .iter()
        .map(Notification::history_key)
        .collect();
    let mut used_ids: HashSet<u32> = recent_entries.iter().map(|entry| entry.id).collect();
    let mut list: Vec<Notification> = stored_entries
        .into_iter()
        .filter(|entry| {
            let key = entry.history_key();
            !recent_keys.contains(&key) && !removed_keys.contains(&key)
        })
        .collect();
    let mut colliding_entries = Vec::new();
    for entry in &mut list {
        if !used_ids.insert(entry.id) {
            colliding_entries.push(entry);
        }
    }
    for entry in colliding_entries {
        entry.id = (1..=u32::MAX)
            .find(|id| !used_ids.contains(id))
            .unwrap_or(entry.id);
        used_ids.insert(entry.id);
    }
    list.extend(recent_entries);
    list
}

fn restore_history(bytes: &[u8]) -> Vec<Notification> {
    let mut list = parse_history(bytes);
    drop_missing_files(&mut list);
    let mut icons: HashMap<String, String> = HashMap::new();
    for notification in list.iter_mut().filter(|entry| entry.app_icon.is_empty()) {
        notification.app_icon = icons
            .entry(notification.app_name.clone())
            .or_insert_with(|| named_icon(&notification.app_name))
            .clone();
    }
    list
}

fn drop_missing_files(list: &mut [Notification]) {
    for notification in list {
        if !is_stored_image(&notification.image) {
            notification.image = resolve_image_location(&notification.image).unwrap_or_default();
        }
        notification.app_icon = resolve_file_location(std::mem::take(&mut notification.app_icon));
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixture::Fixture;
    use super::*;
    use crate::services::files::encryption::Protection;
    use crate::services::files::encryption::fakes::{FakeKeySource, run_until};
    use crate::services::overlay::notifications::sample_group;

    const STORED_HISTORY: &str = r#"[
        {"notificationId": 1, "appIcon": "chat", "appName": "Chat", "body": "stored one", "time": 10, "urgency": "1"},
        {"notificationId": 2, "appIcon": "chat", "appName": "Chat", "body": "stored two", "time": 20, "urgency": "1"}
    ]"#;

    fn build_history(keys: &[HistoryKey], body: &str) -> Vec<Notification> {
        let mut list = sample_group(&vec![false; keys.len()]).notifications;
        for (entry, (id, time_millis)) in list.iter_mut().zip(keys) {
            (entry.id, entry.time_millis) = (*id, *time_millis);
            entry.body = body.to_owned();
        }
        list
    }

    fn describe(list: &[Notification]) -> Vec<(u32, i64, &str)> {
        list.iter()
            .map(|entry| (entry.id, entry.time_millis, entry.body.as_str()))
            .collect()
    }

    #[test]
    fn a_merge_keeps_the_order_and_gives_colliding_ids_away() {
        let stored_entries = build_history(&[(1, 10), (2, 20), (3, 30), (3, 31)], "stored");
        let recent_entries = build_history(&[(3, 40), (1, 50)], "recent");
        assert_eq!(
            describe(&merge_histories(
                stored_entries,
                recent_entries,
                &HashSet::new()
            )),
            [
                (4, 10, "stored"),
                (2, 20, "stored"),
                (5, 30, "stored"),
                (6, 31, "stored"),
                (3, 40, "recent"),
                (1, 50, "recent"),
            ]
        );
    }

    #[test]
    fn a_merge_leaves_out_what_is_already_there_or_was_removed_meanwhile() {
        let stored_entries = build_history(&[(1, 10), (2, 20), (3, 30)], "stored");
        let recent_entries = build_history(&[(2, 20), (4, 40)], "recent");
        let removed_keys = HashSet::from([(3, 30)]);
        assert_eq!(
            describe(&merge_histories(
                stored_entries,
                recent_entries,
                &removed_keys
            )),
            [(1, 10, "stored"), (2, 20, "recent"), (4, 40, "recent")]
        );
    }

    #[test]
    fn two_history_files_become_one_and_a_broken_one_adds_nothing() {
        let stored_entries = serialize_history(&build_history(&[(1, 10)], "stored"));
        let recent_entries = serialize_history(&build_history(&[(1, 20)], "recent"));
        assert_eq!(
            describe(&parse_history(&merge_history_files(
                &stored_entries,
                &recent_entries
            ))),
            [(2, 10, "stored"), (1, 20, "recent")]
        );
        assert_eq!(
            merge_history_files(&stored_entries, b"{ broken"),
            stored_entries
        );
    }

    #[test]
    fn a_restored_notification_drops_files_that_are_gone() {
        let folder =
            std::env::temp_dir().join(format!("proscenio-restored-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let existing_path = folder.join("kept.png").to_string_lossy().into_owned();
        std::fs::write(&existing_path, b"png").unwrap();
        let missing_path = folder.join("gone.png").to_string_lossy().into_owned();
        let mut list = sample_group(&[false, false, false]).notifications;
        (list[0].image, list[0].app_icon) = (existing_path.clone(), missing_path.clone());
        (list[1].image, list[1].app_icon) = (missing_path.clone(), existing_path.clone());
        (list[2].image, list[2].app_icon) = ("audio-x-generic".to_owned(), "My App".to_owned());
        list.push(list[2].clone());
        list[3].image = "~/pic.png".to_owned();
        list.push(list[2].clone());
        list[4].image = "cache/notifications/3-17.png".to_owned();
        drop_missing_files(&mut list);
        let pairs: Vec<(&str, &str)> = list
            .iter()
            .map(|entry| (entry.image.as_str(), entry.app_icon.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                (existing_path.as_str(), ""),
                ("", existing_path.as_str()),
                ("audio-x-generic", "My App"),
                ("", "My App"),
                ("cache/notifications/3-17.png", "My App")
            ]
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn an_unlocked_keyring_brings_the_history_back_under_the_new_arrivals() {
        let fixture = Fixture::new("history-locked", FakeKeySource::new_locked());
        fixture
            .scratch
            .write("cache/notifications.json", STORED_HISTORY.as_bytes());
        fixture.start();
        fixture.receive(1, 30, "new one");
        fixture.receive(9, 40, "dismissed");
        fixture.run(|| {
            fixture
                .notifications
                .store
                .write("cache/notifications/1-5.png", b"a secret image".to_vec());
            fixture.notifications.dismiss(9);
        });
        assert_eq!(fixture.collect_bodies(), ["new one"]);
        assert_eq!(fixture.scratch.list_files(), ["cache/notifications.json"]);

        fixture.source.unlock();
        fixture.reopen(Protection::Encrypted);
        run_until(&fixture.context, || {
            fixture.store.is_idle() && fixture.notifications.app_names_document.is_loaded()
        });
        assert_eq!(
            fixture.collect_bodies(),
            ["stored one", "stored two", "new one"]
        );
        let list = fixture.notifications.list.borrow().clone();
        let ids: Vec<u32> = list.iter().map(|entry| entry.id).collect();
        assert_eq!(ids, [3, 2, 1]);
        assert!(fixture.notifications.next_id.get() > 3);
        assert_eq!(
            fixture.scratch.list_files(),
            [
                "cache/notifications.json.enc",
                "cache/notifications/1-5.png.enc",
                "state/notification-apps.json.enc",
            ]
        );
        for text in ["stored", "new one", "a secret image", "Chat"] {
            assert!(!fixture.scratch.contains_text(text), "{text}");
        }
    }

    #[test]
    fn notifications_closed_or_replaced_before_the_history_loads_stay_gone() {
        let fixture = Fixture::new("history-closed", FakeKeySource::new_locked());
        fixture.scratch.write(
            "cache/notifications.json",
            STORED_HISTORY
                .replace(
                    "\"body\": \"stored one\"",
                    "\"body\": \"stored one\", \"image\": \"cache/notifications/1-5.png\"",
                )
                .as_bytes(),
        );
        fixture
            .scratch
            .write("cache/notifications/1-5.png", b"image");
        fixture.start();
        fixture.run(|| fixture.notifications.discard(1, 3));
        fixture.run(|| fixture.notifications.record_unknown_removal(2));
        fixture.receive(9, 30, "replacement");

        fixture.source.unlock();
        fixture.reopen(Protection::Encrypted);
        run_until(&fixture.context, || fixture.store.is_idle());
        assert_eq!(fixture.collect_bodies(), ["replacement"]);
        let file_names = fixture.scratch.list_files();
        assert!(
            !file_names.iter().any(|name| name.contains("1-5")),
            "{file_names:?}"
        );
    }

    #[test]
    fn a_keyring_that_appears_late_neither_doubles_nor_revives_notifications() {
        let fixture = Fixture::new("history-late", FakeKeySource::new_absent());
        fixture.start();
        fixture.receive(1, 10, "kept");
        fixture.receive(2, 20, "dismissed while locked");
        fixture.receive(3, 30, "replaced while locked");
        fixture.reopen(Protection::Unencrypted);
        assert!(fixture.scratch.contains_text("dismissed while locked"));

        fixture.source.lock();
        fixture.reopen(Protection::Waiting);
        fixture.run(|| {
            fixture.notifications.dismiss(2);
            let replaced_entry = fixture.notifications.list.borrow_mut().remove(1);
            fixture.notifications.record_removal(&replaced_entry);
        });
        fixture.receive(3, 50, "replacement");

        fixture.source.unlock();
        fixture.reopen(Protection::Encrypted);
        assert_eq!(fixture.collect_bodies(), ["kept", "replacement"]);
    }
}
