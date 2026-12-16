use serde_json::Value;
use std::rc::Rc;

use super::{EncryptedStore, Protection};
use crate::core::i18n::tr;
use crate::core::persistent;
use crate::platform::dbus::notify::{self, Notification};

const HAS_REPORTED_UNENCRYPTED: [&str; 2] = ["encryption", "hasReportedUnencrypted"];

pub fn follow(store: &Rc<EncryptedStore>) {
    store
        .subscribe({
            let store = Rc::downgrade(store);
            move || {
                if store
                    .upgrade()
                    .is_some_and(|store| store.protection() == Protection::Unencrypted)
                {
                    report_unencrypted();
                }
            }
        })
        .detach();
    store
        .subscribe_set_aside(|| {
            notify::send(&Notification {
                app: "Shell",
                summary: &tr("Encrypted files could not be opened"),
                body: &tr(
                    "They are damaged or their key is not in your keyring. They were kept with “.unreadable” added to their names, and new files were started.",
                ),
                ..Default::default()
            });
        })
        .detach();
}

fn report_unencrypted() {
    if persistent::read(&HAS_REPORTED_UNENCRYPTED).is_some() {
        return;
    }
    notify::send_then(
        &Notification {
            app: "Shell",
            summary: &tr("Your notes and notifications are not encrypted"),
            body: &tr(
                "No keyring service is running to keep the key, so they are saved as plain files.",
            ),
            ..Default::default()
        },
        |_| persistent::write(&HAS_REPORTED_UNENCRYPTED, Value::Bool(true)),
    );
}
