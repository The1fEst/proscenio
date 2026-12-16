use serde_json::Value;

use super::Notifications;
use crate::core::persistent;
use crate::services::files::encryption::{FileGroup, Importer};

const LEGACY_STATE_KEY: &str = "notificationApps";
pub(super) const FILE_NAME: &str = "state/notification-apps.json";

pub(super) const FILE_GROUP: FileGroup = FileGroup {
    folder: "state",
    contains: |file_name| file_name == "notification-apps.json",
    merge: Some(merge_app_name_files),
};

pub const IMPORTER: Importer = Importer {
    name: FILE_NAME,
    merge: merge_app_name_files,
    read: || persistent::read(&[LEGACY_STATE_KEY]).map(|names| names.to_string().into_bytes()),
    remove: || persistent::remove(LEGACY_STATE_KEY),
};

impl Notifications {
    pub(super) fn load_app_names(&self, contents: &[u8]) {
        let names = merge_app_names(parse_app_names(contents), &self.app_names.borrow());
        let is_changed = serialize_app_names(&names) != contents;
        self.app_names.replace(names);
        if is_changed && !self.app_names.borrow().is_empty() {
            self.save_app_names();
        }
        self.announce();
    }

    fn save_app_names(&self) {
        self.app_names_document
            .save(serialize_app_names(&self.app_names.borrow()));
    }

    pub fn known_apps(&self) -> Vec<String> {
        self.app_names.borrow().clone()
    }

    pub(super) fn remember_app(&self, app_name: &str) {
        if app_name.is_empty() || self.app_names.borrow().iter().any(|name| name == app_name) {
            return;
        }
        let names = merge_app_names(self.known_apps(), &[app_name.to_owned()]);
        self.app_names.replace(names);
        self.save_app_names();
    }
}

fn parse_app_names(bytes: &[u8]) -> Vec<String> {
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|name| name.as_str().map(str::to_owned))
        .collect()
}

fn serialize_app_names(names: &[String]) -> Vec<u8> {
    Value::from(names).to_string().into_bytes()
}

fn merge_app_names(mut names: Vec<String>, added_names: &[String]) -> Vec<String> {
    for name in added_names {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    names.sort_by_key(|name| name.to_lowercase());
    names
}

fn merge_app_name_files(stored_bytes: &[u8], recent_bytes: &[u8]) -> Vec<u8> {
    serialize_app_names(&merge_app_names(
        parse_app_names(stored_bytes),
        &parse_app_names(recent_bytes),
    ))
}

#[cfg(test)]
mod tests {
    use super::super::fixture::Fixture;
    use super::*;
    use crate::services::files::encryption::fakes::{FakeKeySource, run_until};

    #[test]
    fn app_names_seen_while_locked_join_the_stored_ones() {
        let fixture = Fixture::new("names-locked", FakeKeySource::new_locked());
        fixture
            .scratch
            .write("state/notification-apps.json", br#"["Browser"]"#);
        fixture.start();
        fixture.run(|| fixture.notifications.remember_app("Chat"));
        assert_eq!(fixture.notifications.known_apps(), ["Chat"]);
        assert_eq!(
            fixture.scratch.list_files(),
            ["state/notification-apps.json"]
        );

        fixture.source.unlock();
        fixture.run(|| fixture.store.refresh());
        run_until(&fixture.context, || {
            fixture.store.is_idle() && fixture.notifications.app_names_document.is_loaded()
        });
        run_until(&fixture.context, || fixture.store.is_idle());
        assert_eq!(fixture.notifications.known_apps(), ["Browser", "Chat"]);
        assert_eq!(
            fixture.scratch.list_files(),
            ["state/notification-apps.json.enc"]
        );
        let contents = fixture.run(|| {
            fixture
                .context
                .block_on(fixture.store.read(FILE_NAME, 1000))
        });
        assert_eq!(
            contents.unwrap().as_deref(),
            Some(&br#"["Browser","Chat"]"#[..])
        );
    }

    #[test]
    fn app_names_merge_without_doubles_in_alphabetical_order() {
        let stored_bytes = serialize_app_names(&["Zed".to_owned(), "chat".to_owned()]);
        let recent_bytes = serialize_app_names(&["chat".to_owned(), "Browser".to_owned()]);
        assert_eq!(
            parse_app_names(&merge_app_name_files(&stored_bytes, &recent_bytes)),
            ["Browser", "chat", "Zed"]
        );
        assert_eq!(
            merge_app_name_files(&stored_bytes, b"null"),
            br#"["chat","Zed"]"#
        );
    }
}
