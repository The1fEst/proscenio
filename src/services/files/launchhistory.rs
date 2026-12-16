use std::cell::RefCell;
use std::rc::Rc;

use super::encryption::{Document, EncryptedStore, FileGroup};
use crate::core::frecency::{self, UsageHistory};

const FILE_NAME: &str = "state/frecency.json";

pub const FILE_GROUP: FileGroup = FileGroup {
    folder: "state",
    contains: |file_name| file_name == "frecency.json",
    merge: Some(frecency::merge_files),
};

pub struct LaunchHistory {
    document: Rc<Document>,
    history: RefCell<UsageHistory>,
    unsaved_history: RefCell<UsageHistory>,
}

impl LaunchHistory {
    pub fn new(store: &Rc<EncryptedStore>) -> Rc<Self> {
        let launch_history = Rc::new(LaunchHistory {
            document: Document::new(store, FILE_NAME),
            history: RefCell::default(),
            unsaved_history: RefCell::default(),
        });
        launch_history.document.follow({
            let launch_history = Rc::downgrade(&launch_history);
            move |contents| {
                if let Some(launch_history) = launch_history.upgrade() {
                    launch_history.load(&contents.unwrap_or_default());
                }
            }
        });
        launch_history
    }

    pub fn score(&self, id: &str, now_secs: u64) -> f64 {
        self.history.borrow().score(id, now_secs)
    }

    pub fn record(&self, id: &str) {
        let now_secs = frecency::now_secs();
        self.history.borrow_mut().record(id, now_secs);
        if self.document.is_loaded() {
            self.save();
        } else {
            self.unsaved_history.borrow_mut().record(id, now_secs);
        }
    }

    fn load(&self, contents: &[u8]) {
        let mut history = UsageHistory::parse(contents);
        let unsaved_history = self.unsaved_history.take();
        let has_unsaved_launches = !unsaved_history.is_empty();
        history.merge(unsaved_history, frecency::now_secs());
        self.history.replace(history);
        if has_unsaved_launches {
            self.save();
        }
    }

    fn save(&self) {
        self.document.save(self.history.borrow().serialize());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::files::encryption::fakes::{FakeKeySource, ScratchFolder, run_until};
    use gtk4::glib;
    use std::sync::Arc;

    #[test]
    fn launches_made_while_locked_add_to_the_stored_counts_once() {
        let scratch = ScratchFolder::new("launches");
        let now_secs = frecency::now_secs();
        let mut stored_history = UsageHistory::default();
        for id in ["browser", "browser", "editor"] {
            stored_history.record(id, now_secs);
        }
        scratch.write(FILE_NAME, &stored_history.serialize());
        let source = Arc::new(FakeKeySource::new_locked());
        let store = EncryptedStore::new(
            source.clone(),
            scratch.folders(),
            vec![FILE_GROUP],
            Vec::new(),
        );
        let context = glib::MainContext::new();
        let launch_history = context
            .with_thread_default(|| {
                let launch_history = LaunchHistory::new(&store);
                store.start();
                launch_history.record("browser");
                launch_history.record("player");
                launch_history
            })
            .unwrap();
        run_until(&context, || store.is_idle());
        assert_eq!(launch_history.score("editor", now_secs), 0.0);
        assert!(launch_history.score("player", now_secs) > 0.0);
        assert_eq!(scratch.read(FILE_NAME), stored_history.serialize());

        let read_counts = || {
            let contents = context
                .with_thread_default(|| context.block_on(store.read(FILE_NAME, u64::MAX)))
                .unwrap();
            let history = UsageHistory::parse(&contents.unwrap().unwrap());
            ["browser", "editor", "player"].map(|id| history.count(id))
        };
        source.unlock();
        context.with_thread_default(|| store.refresh()).unwrap();
        run_until(&context, || {
            store.is_idle() && launch_history.document.is_loaded()
        });
        assert_eq!(read_counts(), [3, 1, 1]);
        context
            .with_thread_default(|| launch_history.record("editor"))
            .unwrap();
        run_until(&context, || store.is_idle());
        assert_eq!(read_counts(), [3, 2, 1]);
        assert_eq!(scratch.list_files(), ["state/frecency.json.enc"]);
    }
}
