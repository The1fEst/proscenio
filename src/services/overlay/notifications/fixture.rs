use std::sync::Arc;

use super::*;
use crate::services::files::encryption::Protection;
use crate::services::files::encryption::fakes::{FakeKeySource, ScratchFolder, run_until};

pub struct Fixture {
    pub context: glib::MainContext,
    pub scratch: ScratchFolder,
    pub source: Arc<FakeKeySource>,
    pub store: Rc<EncryptedStore>,
    pub notifications: Notifications,
}

impl Fixture {
    pub fn new(name: &str, source: FakeKeySource) -> Self {
        let scratch = ScratchFolder::new(name);
        let source = Arc::new(source);
        let store = EncryptedStore::new(
            source.clone(),
            scratch.folders(),
            FILE_GROUPS.to_vec(),
            Vec::new(),
        );
        Fixture {
            context: glib::MainContext::new(),
            scratch,
            source,
            notifications: new_with_store(&store),
            store,
        }
    }

    pub fn start(&self) {
        self.run(|| {
            self.notifications.follow_store();
            self.store.start();
        });
        run_until(&self.context, || self.store.is_idle());
    }

    pub fn reopen(&self, protection: Protection) {
        self.run(|| self.store.refresh());
        run_until(&self.context, || {
            self.store.is_idle()
                && self.store.protection() == protection
                && self.notifications.history.is_loaded() == (protection != Protection::Waiting)
        });
    }

    pub fn run<T>(&self, action: impl FnOnce() -> T) -> T {
        self.context.with_thread_default(action).unwrap()
    }

    pub fn receive(&self, id: u32, time_millis: i64, body: &str) {
        let mut entry = sample_group(&[false]).notifications.remove(0);
        (entry.id, entry.time_millis) = (id, time_millis);
        (entry.app_icon, entry.body) = ("chat".to_owned(), body.to_owned());
        self.run(|| {
            self.notifications.list.borrow_mut().push(entry);
            self.notifications.save_history();
            self.notifications.remember_app("Chat");
        });
    }

    pub fn collect_bodies(&self) -> Vec<String> {
        let list = self.notifications.list.borrow();
        list.iter().map(|entry| entry.body.clone()).collect()
    }
}

pub fn new_detached() -> Notifications {
    let scratch = ScratchFolder::new("detached");
    new_with_store(&EncryptedStore::new(
        Arc::new(FakeKeySource::new_locked()),
        scratch.folders(),
        FILE_GROUPS.to_vec(),
        Vec::new(),
    ))
}

fn new_with_store(store: &Rc<EncryptedStore>) -> Notifications {
    Notifications {
        list: Rc::default(),
        unread_count: Rc::default(),
        is_silent: Rc::default(),
        silent_deadline: Deadline::new(SILENT_UNTIL, None, || {}),
        unread_ids: Rc::default(),
        next_id: Rc::new(Cell::new(1)),
        is_inhibited: Rc::default(),
        is_sharing: Rc::default(),
        games: Games::new_detached(Vec::new()),
        games_watch: Rc::default(),
        connection: None,
        listeners: Rc::default(),
        timers: Rc::default(),
        drafts: Rc::default(),
        applied_image_requests: Rc::default(),
        next_image_request: Rc::default(),
        recent_arrival_millis: Rc::default(),
        sound_limiter: Rc::default(),
        store: store.clone(),
        history: Document::new(store, history::FILE_NAME),
        removed_keys: Rc::default(),
        unknown_removed_ids: Rc::default(),
        app_names: Rc::default(),
        app_names_document: Document::new(store, appnames::FILE_NAME),
    }
}
