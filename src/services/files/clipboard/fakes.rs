use gtk4::glib;
use std::io::Read;
use std::ops::Deref;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::storage::tests::ROOMY_LIMITS;
use super::{ClipboardHistory, FILE_GROUP, HELD_LIMITS, Limits, TIMEOUTS};
use crate::platform::wayland::fakes::{FakeCompositor, FakeContent};
use crate::services::files::encryption::EncryptedStore;
use crate::services::files::encryption::fakes::{FakeKeySource, ScratchFolder, run_until};

pub const SESSION: &str = "session";
pub const TEXT: &str = "text/plain";

pub struct HistoryGuard {
    history: Rc<ClipboardHistory>,
    context: glib::MainContext,
}

impl Deref for HistoryGuard {
    type Target = Rc<ClipboardHistory>;

    fn deref(&self) -> &Self::Target {
        &self.history
    }
}

impl Drop for HistoryGuard {
    // A worker thread that ends after its main context is gone drops the waiting future there, and glib aborts.
    fn drop(&mut self) {
        if !std::thread::panicking() {
            run_until(&self.context, || Rc::strong_count(&self.history) == 1);
        }
    }
}

pub struct Fixture {
    pub context: glib::MainContext,
    pub scratch: ScratchFolder,
    pub source: Arc<FakeKeySource>,
    pub store: Rc<EncryptedStore>,
    pub compositor: FakeCompositor,
    pub history: HistoryGuard,
}

impl Fixture {
    pub fn new(source: FakeKeySource) -> Self {
        Self::new_undecided(source).with_recording()
    }

    pub fn new_undecided(source: FakeKeySource) -> Self {
        let compositor = FakeCompositor::new();
        Self::build(
            ScratchFolder::new("history"),
            Arc::new(source),
            compositor,
            SESSION,
            ROOMY_LIMITS,
        )
    }

    fn build(
        scratch: ScratchFolder,
        source: Arc<FakeKeySource>,
        compositor: FakeCompositor,
        session: &str,
        limits: Limits,
    ) -> Self {
        let context = glib::MainContext::new();
        let store = EncryptedStore::new(
            source.clone(),
            scratch.folders(),
            vec![FILE_GROUP],
            Vec::new(),
        );
        let held_limits = Limits {
            entry_count: 2,
            ..HELD_LIMITS
        };
        let history = context
            .with_thread_default(|| {
                let history = ClipboardHistory::start(
                    &store,
                    scratch.folders(),
                    session.to_owned(),
                    compositor.connect(),
                    limits,
                    held_limits,
                    TIMEOUTS,
                );
                store.start();
                history.unwrap()
            })
            .unwrap();
        Fixture {
            history: HistoryGuard {
                history,
                context: context.clone(),
            },
            context,
            scratch,
            source,
            store,
            compositor,
        }
    }

    fn with_recording(self) -> Self {
        self.set_recording(true);
        self
    }

    pub fn set_recording(&self, should_record: bool) {
        self.context
            .with_thread_default(|| self.history.set_recording(should_record))
            .unwrap();
    }

    pub fn restart(self, session: &str) -> Self {
        self.rebuild(session, ROOMY_LIMITS).with_recording()
    }

    pub fn restart_undecided(self) -> Self {
        self.rebuild(SESSION, ROOMY_LIMITS)
    }

    pub fn restart_with_limits(self, limits: Limits) -> Self {
        self.rebuild(SESSION, limits).with_recording()
    }

    fn rebuild(self, session: &str, limits: Limits) -> Self {
        let Fixture {
            scratch,
            source,
            compositor,
            store,
            history,
            context,
        } = self;
        context
            .with_thread_default(|| {
                drop(history);
                drop(store);
            })
            .unwrap();
        compositor.clear();
        Self::build(scratch, source, compositor, session, limits)
    }

    pub fn run<T>(&self, action: impl Future<Output = T>) -> T {
        self.context
            .with_thread_default(|| self.context.block_on(action))
            .unwrap()
    }

    pub fn run_until(&self, condition: impl Fn() -> bool) {
        run_until(&self.context, condition);
    }

    pub fn list(&self) -> Vec<String> {
        let entries = self.run(self.history.list());
        entries.into_iter().map(|entry| entry.preview).collect()
    }

    pub fn copy_text(&self, text: &str) {
        let content = FakeContent::Bytes(text.as_bytes().to_vec());
        self.compositor.copy(&[(TEXT, content)]);
        self.wait_for_top(text);
    }

    pub fn wait_for_top(&self, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.list().first().is_none_or(|preview| preview != text) {
            assert!(Instant::now() < deadline, "the copy was never stored");
        }
        self.run_until(|| self.history.tracker.borrow().restorable_entry().is_some());
    }

    pub fn wait_for_own_offer(&self) {
        self.run_until(|| self.compositor.client_mime_types().is_some());
    }

    pub fn wait_for_empty_selection(&self) {
        self.run_until(|| self.history.tracker.borrow().is_empty());
    }

    pub fn refresh_store(&self) {
        self.context
            .with_thread_default(|| self.store.refresh())
            .unwrap();
    }

    pub fn wait_until_open(&self) {
        self.run_until(|| self.history.main_storage.borrow().is_some());
    }

    pub fn wait_until_idle(&self) {
        self.run_until(|| Rc::strong_count(&self.history) == 1);
    }

    pub fn paste(&self, mime_type: &str) -> Vec<u8> {
        self.receive(self.compositor.paste(mime_type))
    }

    pub fn receive(&self, mut reader: std::io::PipeReader) -> Vec<u8> {
        let receiver = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes).unwrap();
            bytes
        });
        self.run_until(|| receiver.is_finished());
        receiver.join().unwrap()
    }
}
