use std::sync::Arc;

use super::*;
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
            None,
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

    pub fn run<T>(&self, action: impl FnOnce() -> T) -> T {
        self.context.with_thread_default(action).unwrap()
    }
}

pub fn new_detached() -> Notifications {
    let scratch = ScratchFolder::new("detached");
    new_with_store(&EncryptedStore::new(
        Arc::new(FakeKeySource::new_locked()),
        scratch.folders(),
        FILE_GROUPS.to_vec(),
        None,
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
        app_names: Rc::default(),
        app_names_document: Document::new(store, appnames::FILE_NAME),
    }
}
