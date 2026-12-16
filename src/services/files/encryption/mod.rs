mod disk;
mod document;
#[cfg(test)]
pub mod fakes;
mod migration;
pub mod notices;
mod segments;

use gtk4::gio;
use gtk4::glib;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::io;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::core::listeners::{Listeners, Subscription};
use crate::platform::security::keysource::KeySource;
pub use disk::{
    Disk, Folders, Listing, create_private_file, create_private_folder, remove_folder,
    remove_if_present,
};
use disk::{Job, QueuedWrite};
pub use document::Document;
pub use migration::{FileGroup, Merge};
use migration::{Import, OpenResult};
pub use segments::{SealedFile, Segment, SegmentReader, SegmentStream, SegmentWriter};

const REFRESH_PAUSE: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Protection {
    Encrypted,
    Waiting,
    Unencrypted,
}

#[derive(Clone, Copy)]
pub struct Importer {
    pub name: &'static str,
    pub merge: Merge,
    pub read: fn() -> Option<Vec<u8>>,
    pub remove: fn(),
}

#[derive(Default)]
struct JobQueue {
    jobs: VecDeque<Job>,
}

impl JobQueue {
    fn push(&mut self, job: Job) {
        self.jobs
            .retain(|queued_job| queued_job.name() != job.name());
        self.jobs.push_back(job);
    }

    fn find(&self, name: &str) -> Option<Job> {
        self.jobs.iter().find(|job| job.name() == name).cloned()
    }
}

#[derive(Default)]
struct Storage {
    disk: Mutex<Option<Disk>>,
    queue: Mutex<JobQueue>,
    has_set_aside: Arc<AtomicBool>,
}

impl Storage {
    fn lock_disk(&self) -> MutexGuard<'_, Option<Disk>> {
        self.disk.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_queue(&self) -> MutexGuard<'_, JobQueue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run_jobs(&self, disk: &Option<Disk>) {
        let Some(disk) = disk else {
            return;
        };
        let mut failed_jobs: Vec<Job> = Vec::new();
        while let Some(job) = { self.lock_queue().jobs.pop_front() } {
            failed_jobs.retain(|failed_job| failed_job.name() != job.name());
            if let Err(error) = disk.run(&job) {
                eprintln!("{}: {error}", job.name());
                failed_jobs.push(job);
            }
        }
        let mut queue = self.lock_queue();
        for job in failed_jobs {
            if queue.find(job.name()).is_none() {
                queue.push(job);
            }
        }
    }

    fn drain(&self) {
        self.run_jobs(&self.lock_disk());
    }

    fn close(&self) {
        let mut disk = self.lock_disk();
        self.run_jobs(&disk);
        *disk = None;
    }

    fn read(&self, name: &str, max_bytes: u64) -> io::Result<Option<Vec<u8>>> {
        let disk = self.lock_disk();
        let queued_job = self.lock_queue().find(name);
        match queued_job {
            Some(Job::Write { bytes, .. }) => return Ok(Some(bytes.to_vec())),
            Some(Job::Remove { .. }) => return Ok(None),
            None => {}
        }
        let Some(disk) = disk.as_ref() else {
            return Err(io::ErrorKind::WouldBlock.into());
        };
        if disk.has_unconverted_copy(name)? {
            return Err(io::Error::other("its plain file is not encrypted yet"));
        }
        Ok(disk.read(name, max_bytes)?.map(|file| file.bytes))
    }

    fn list(&self, folder: &str) -> io::Result<Listing> {
        match self.lock_disk().as_ref() {
            Some(disk) => disk.list(folder),
            None => Err(io::ErrorKind::WouldBlock.into()),
        }
    }

    fn collect_queued_writes(&self) -> Vec<QueuedWrite> {
        let queue = self.lock_queue();
        queue.jobs.iter().filter_map(Job::to_queued_write).collect()
    }

    fn forget_queued_writes(&self, writes: &[QueuedWrite]) {
        self.lock_queue().jobs.retain(|job| {
            job.to_queued_write()
                .is_none_or(|write| !writes.contains(&write))
        });
    }
}

pub struct EncryptedStore {
    source: Arc<dyn KeySource>,
    folders: Folders,
    groups: Vec<FileGroup>,
    importers: Vec<Importer>,
    storage: Arc<Storage>,
    disk: RefCell<Option<Disk>>,
    protection: Cell<Protection>,
    opening_count: Cell<u64>,
    is_refreshing: Cell<bool>,
    needs_refresh: Cell<bool>,
    is_draining: Cell<bool>,
    has_new_jobs: Cell<bool>,
    has_failed_read: Cell<bool>,
    listeners: Listeners,
    set_aside_listeners: Listeners,
}

impl EncryptedStore {
    pub fn new(
        source: Arc<dyn KeySource>,
        folders: Folders,
        groups: Vec<FileGroup>,
        importers: Vec<Importer>,
    ) -> Rc<Self> {
        Rc::new(EncryptedStore {
            source,
            folders,
            groups,
            importers,
            storage: Arc::default(),
            disk: RefCell::new(None),
            protection: Cell::new(Protection::Waiting),
            opening_count: Cell::new(0),
            is_refreshing: Cell::new(false),
            needs_refresh: Cell::new(false),
            is_draining: Cell::new(false),
            has_new_jobs: Cell::new(false),
            has_failed_read: Cell::new(false),
            listeners: Listeners::default(),
            set_aside_listeners: Listeners::default(),
        })
    }

    pub fn start(self: &Rc<Self>) {
        let store = Rc::downgrade(self);
        self.source.watch(Box::new(move || {
            if let Some(store) = store.upgrade() {
                store.refresh();
            }
        }));
        self.refresh();
    }

    pub fn protection(&self) -> Protection {
        self.protection.get()
    }

    pub fn disk(&self) -> Option<Disk> {
        self.disk.borrow().clone()
    }

    pub fn key_source(&self) -> Arc<dyn KeySource> {
        self.source.clone()
    }

    pub fn opening_count(&self) -> u64 {
        self.opening_count.get()
    }

    pub fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.listeners.add(listener)
    }

    pub fn subscribe_set_aside(&self, listener: impl Fn() + 'static) -> Subscription {
        self.set_aside_listeners.add(listener)
    }

    pub fn retry(self: &Rc<Self>) {
        self.refresh();
        self.drain();
        if self.has_failed_read.take() {
            self.listeners.notify();
        }
    }

    pub fn refresh(self: &Rc<Self>) {
        if self.protection.get() == Protection::Encrypted {
            return;
        }
        if self.is_refreshing.replace(true) {
            self.needs_refresh.set(true);
            return;
        }
        let store = self.clone();
        glib::spawn_future_local(async move {
            store.reopen().await;
            if store.needs_refresh.get() {
                glib::timeout_future(REFRESH_PAUSE).await;
            }
            store.is_refreshing.set(false);
            if store.needs_refresh.take() {
                store.refresh();
            }
        });
    }

    async fn reopen(self: &Rc<Self>) {
        if self.protection.get() == Protection::Unencrypted {
            let source = self.source.clone();
            let is_absent = gio::spawn_blocking(move || source.is_absent())
                .await
                .unwrap_or(true);
            if is_absent {
                return;
            }
            self.protection.set(Protection::Waiting);
            self.disk.replace(None);
            self.listeners.notify();
        }
        let (source, folders) = (self.source.clone(), self.folders.clone());
        let (groups, storage) = (self.groups.clone(), self.storage.clone());
        let imports: Vec<Import> = self
            .importers
            .iter()
            .filter_map(|importer| {
                Some(Import {
                    name: importer.name,
                    bytes: (importer.read)()?,
                    merge: importer.merge,
                })
            })
            .collect();
        let result = gio::spawn_blocking(move || {
            storage.close();
            let queued_writes = storage.collect_queued_writes();
            let OpenResult {
                disk,
                imported_names,
            } = migration::open(
                source.as_ref(),
                &folders,
                &groups,
                &imports,
                &queued_writes,
                &storage.has_set_aside,
            )
            .inspect_err(|error| eprintln!("encrypted files: {error}"))
            .ok()??;
            storage.forget_queued_writes(&queued_writes);
            *storage.lock_disk() = Some(disk.clone());
            Some((disk, imported_names))
        })
        .await;
        self.announce_set_aside();
        let Ok(Some((disk, imported_names))) = result else {
            return;
        };
        for importer in &self.importers {
            if imported_names.contains(&importer.name) {
                (importer.remove)();
            }
        }
        self.protection.set(if disk.is_encrypted() {
            Protection::Encrypted
        } else {
            Protection::Unencrypted
        });
        self.disk.replace(Some(disk));
        self.opening_count.set(self.opening_count.get() + 1);
        self.drain();
        self.listeners.notify();
    }

    pub fn write(self: &Rc<Self>, name: &str, bytes: Vec<u8>) {
        self.submit(Job::Write {
            name: name.to_owned(),
            bytes: glib::Bytes::from_owned(bytes),
        });
    }

    pub fn remove(self: &Rc<Self>, name: &str) {
        self.submit(Job::Remove {
            name: name.to_owned(),
        });
    }

    pub async fn read(self: &Rc<Self>, name: &str, max_bytes: u64) -> io::Result<Option<Vec<u8>>> {
        let (storage, name) = (self.storage.clone(), name.to_owned());
        let result = gio::spawn_blocking(move || storage.read(&name, max_bytes))
            .await
            .unwrap_or_else(|_| Err(io::Error::other("the read panicked")));
        self.announce_set_aside();
        result
    }

    pub async fn list(&self, folder: &'static str) -> io::Result<Listing> {
        let storage = self.storage.clone();
        gio::spawn_blocking(move || storage.list(folder))
            .await
            .unwrap_or_else(|_| Err(io::Error::other("the listing panicked")))
    }

    pub fn request_reload(&self) {
        self.has_failed_read.set(true);
    }

    #[cfg(test)]
    pub fn is_idle(&self) -> bool {
        !self.is_refreshing.get()
            && !self.is_draining.get()
            && (self.protection.get() == Protection::Waiting
                || !self.has_new_jobs.get()
                || self.storage.lock_queue().jobs.is_empty())
    }

    pub fn finish_writes(&self) {
        self.storage.drain();
    }

    fn submit(self: &Rc<Self>, job: Job) {
        self.storage.lock_queue().push(job);
        self.has_new_jobs.set(true);
        self.drain();
    }

    fn drain(self: &Rc<Self>) {
        if self.protection.get() == Protection::Waiting
            || self.storage.lock_queue().jobs.is_empty()
            || self.is_draining.replace(true)
        {
            return;
        }
        self.has_new_jobs.set(false);
        let store = self.clone();
        glib::spawn_future_local(async move {
            let storage = store.storage.clone();
            let _ = gio::spawn_blocking(move || storage.drain()).await;
            store.is_draining.set(false);
            if store.has_new_jobs.get() {
                store.drain();
            }
        });
    }

    pub fn announce_set_aside(&self) {
        if self.storage.has_set_aside.swap(false, Ordering::Relaxed) {
            self.set_aside_listeners.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fakes::{FakeKeySource, ScratchFolder, count_lines, run_until};
    use super::*;
    use std::cell::RefCell;

    const LOG: &str = "state/log.txt";

    struct Fixture {
        context: glib::MainContext,
        scratch: ScratchFolder,
        source: Arc<FakeKeySource>,
        store: Rc<EncryptedStore>,
    }

    impl Fixture {
        fn new(name: &str, source: FakeKeySource) -> Self {
            let scratch = ScratchFolder::new(name);
            let source = Arc::new(source);
            let store = EncryptedStore::new(
                source.clone(),
                scratch.folders(),
                fakes::build_groups(),
                Vec::new(),
            );
            Fixture {
                context: glib::MainContext::new(),
                scratch,
                source,
                store,
            }
        }

        fn run<T>(&self, action: impl FnOnce() -> T) -> T {
            self.context.with_thread_default(action).unwrap()
        }

        fn refresh(&self) {
            self.run(|| self.store.refresh());
            self.settle();
        }

        fn settle(&self) {
            run_until(&self.context, || self.store.is_idle());
        }

        fn write(&self, name: &str, text: &str) {
            self.run(|| self.store.write(name, text.as_bytes().to_vec()));
        }

        fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
            self.run(|| self.context.block_on(self.store.read(name, 1000)))
        }
    }

    struct Follower {
        document: Rc<Document>,
        loads: Rc<RefCell<Vec<Option<Vec<u8>>>>>,
    }

    impl Follower {
        fn new(fixture: &Fixture) -> Self {
            let document = Document::new(&fixture.store, LOG);
            let loads: Rc<RefCell<Vec<Option<Vec<u8>>>>> = Rc::default();
            fixture.run(|| {
                document.follow({
                    let loads = loads.clone();
                    move |contents| loads.borrow_mut().push(contents)
                })
            });
            Follower { document, loads }
        }
    }

    #[test]
    fn the_protection_follows_the_key_source() {
        let fixture = Fixture::new("protection", FakeKeySource::new_locked());
        fixture.refresh();
        assert_eq!(fixture.store.protection(), Protection::Waiting);
        fixture.source.remove_service();
        fixture.refresh();
        assert_eq!(fixture.store.protection(), Protection::Unencrypted);
        fixture.source.lock();
        fixture.refresh();
        assert_eq!(fixture.store.protection(), Protection::Waiting);
        fixture.source.unlock();
        fixture.refresh();
        assert_eq!(fixture.store.protection(), Protection::Encrypted);
        fixture.source.remove_service();
        fixture.refresh();
        assert_eq!(fixture.store.protection(), Protection::Encrypted);
    }

    #[test]
    fn nothing_reaches_the_disk_while_the_keyring_is_locked() {
        let fixture = Fixture::new("held", FakeKeySource::new_locked());
        fixture.refresh();
        fixture.write(LOG, "held");
        fixture.write("state/notes/1.txt", "gone");
        fixture.run(|| fixture.store.remove("state/notes/1.txt"));
        fixture.refresh();
        assert!(fixture.scratch.list_files().is_empty());
        assert_eq!(fixture.read(LOG).unwrap().as_deref(), Some(&b"held"[..]));
        assert_eq!(fixture.read("state/notes/1.txt").unwrap(), None);
        assert!(fixture.read("state/notes/2.txt").is_err());

        fixture.source.unlock();
        fixture.refresh();
        assert_eq!(fixture.scratch.list_files(), ["state/log.txt.enc"]);
        assert_eq!(fixture.read(LOG).unwrap().as_deref(), Some(&b"held"[..]));
        assert!(!fixture.scratch.contains_text("held"));
    }

    #[test]
    fn the_newest_write_wins_and_a_restart_writes_what_is_queued() {
        let fixture = Fixture::new("queue", FakeKeySource::new_unlocked());
        fixture.refresh();
        fixture.write(LOG, "first");
        fixture.write(LOG, "second");
        fixture.store.finish_writes();
        assert_eq!(fixture.scratch.list_files(), ["state/log.txt.enc"]);
        fixture.settle();
        assert_eq!(fixture.read(LOG).unwrap().as_deref(), Some(&b"second"[..]));
        fixture.run(|| fixture.store.remove(LOG));
        fixture.settle();
        assert!(fixture.scratch.list_files().is_empty());
    }

    #[test]
    fn a_failed_write_is_kept_and_tried_again() {
        let fixture = Fixture::new("failed-write", FakeKeySource::new_unlocked());
        fixture.refresh();
        fixture.scratch.write("state", b"a file in the way");
        fixture.write(LOG, "kept");
        fixture.settle();
        assert_eq!(fixture.read(LOG).unwrap().as_deref(), Some(&b"kept"[..]));
        std::fs::remove_file(fixture.scratch.path("state")).unwrap();
        fixture.run(|| fixture.store.retry());
        fixture.settle();
        assert_eq!(fixture.scratch.list_files(), ["state/log.txt.enc"]);
    }

    #[test]
    fn a_file_that_could_not_be_encrypted_is_not_taken_for_a_missing_one() {
        let fixture = Fixture::new("unconverted", FakeKeySource::new_unlocked());
        fixture.scratch.write(LOG, b"plain");
        fixture.scratch.write("state/log.txt.enc.tmp/blocking", b"");
        fixture.refresh();
        assert_eq!(fixture.store.protection(), Protection::Encrypted);
        assert!(fixture.read(LOG).is_err());
        assert_eq!(fixture.scratch.read(LOG), b"plain");
    }

    #[test]
    fn a_failed_write_gives_way_to_a_newer_one_in_the_same_run() {
        let scratch = ScratchFolder::new("superseded");
        let disk = Some(Disk::new(scratch.folders(), None, Arc::default()));
        let storage = Storage::default();
        let build_job = |name: &str, text: &'static str| Job::Write {
            name: name.to_owned(),
            bytes: glib::Bytes::from_static(text.as_bytes()),
        };
        scratch.write("state/log.txt/blocking", b"");
        storage.lock_queue().jobs = [build_job(LOG, "older"), build_job(LOG, "newer")].into();
        storage.run_jobs(&disk);
        let texts: Vec<String> = storage
            .collect_queued_writes()
            .iter()
            .map(|write| String::from_utf8(write.bytes.to_vec()).unwrap())
            .collect();
        assert_eq!(texts, ["newer"]);
    }

    #[test]
    fn a_write_that_failed_without_a_service_is_merged_not_written_over_the_stored_file() {
        let fixture = Fixture::new("failed-plain", FakeKeySource::new_unlocked());
        fixture.refresh();
        fixture.write(LOG, "stored\n");
        fixture.settle();

        let source = Arc::new(FakeKeySource::new_absent());
        source.set_keys(&fixture.source.keys());
        let store = EncryptedStore::new(
            source.clone(),
            fixture.scratch.folders(),
            fakes::build_groups(),
            Vec::new(),
        );
        let fixture = Fixture {
            source,
            store,
            ..fixture
        };
        fixture.refresh();
        let blocking_path = fixture.scratch.path("state/log.txt.tmp");
        std::fs::create_dir(&blocking_path).unwrap();
        fixture.write(LOG, "recent\n");
        fixture.settle();
        fixture.source.lock();
        fixture.refresh();
        std::fs::remove_dir(&blocking_path).unwrap();

        fixture.source.unlock();
        fixture.refresh();
        assert_eq!(
            fixture.read(LOG).unwrap().as_deref(),
            Some(&b"stored\nrecent\n"[..])
        );
        assert_eq!(fixture.scratch.list_files(), ["state/log.txt.enc"]);
    }

    #[test]
    fn a_document_that_could_not_be_read_is_read_again() {
        let fixture = Fixture::new("failed-read", FakeKeySource::new_unlocked());
        fixture.refresh();
        fixture.write(LOG, "stored\n");
        fixture.settle();
        let (path, moved_path) = (
            fixture.scratch.path("state/log.txt.enc"),
            fixture.scratch.path("state/moved"),
        );
        std::fs::rename(&path, &moved_path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let follower = Follower::new(&fixture);
        run_until(&fixture.context, || fixture.store.has_failed_read.get());
        assert!(!follower.document.is_loaded());

        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&moved_path, &path).unwrap();
        fixture.run(|| fixture.store.retry());
        run_until(&fixture.context, || follower.document.is_loaded());
        assert_eq!(*follower.loads.borrow(), [Some(b"stored\n".to_vec())]);
    }

    #[test]
    fn a_document_loads_once_per_opening_and_saves_only_once_loaded() {
        let fixture = Fixture::new("document", FakeKeySource::new_locked());
        fixture.scratch.write("state/log.txt", b"stored\n");
        let follower = Follower::new(&fixture);
        fixture.refresh();
        fixture.run(|| follower.document.save(b"early".to_vec()));
        assert!(follower.loads.borrow().is_empty());

        fixture.source.unlock();
        fixture.refresh();
        run_until(&fixture.context, || follower.document.is_loaded());
        assert_eq!(*follower.loads.borrow(), [Some(b"stored\n".to_vec())]);
        fixture.run(|| follower.document.save(b"saved\n".to_vec()));
        fixture.settle();
        assert_eq!(fixture.read(LOG).unwrap().as_deref(), Some(&b"saved\n"[..]));
    }

    #[test]
    fn a_late_service_takes_over_what_was_written_without_it() {
        let fixture = Fixture::new("late", FakeKeySource::new_absent());
        let follower = Follower::new(&fixture);
        fixture.refresh();
        run_until(&fixture.context, || follower.document.is_loaded());
        fixture.run(|| follower.document.save(b"plain\n".to_vec()));
        fixture.settle();
        assert_eq!(fixture.scratch.list_files(), ["state/log.txt"]);

        fixture.source.lock();
        fixture.run(|| fixture.store.retry());
        fixture.settle();
        assert!(!follower.document.is_loaded());
        fixture.run(|| follower.document.save(b"while locked\n".to_vec()));
        fixture.write("state/notes/1.txt", "held");
        fixture.store.finish_writes();
        assert_eq!(fixture.scratch.list_files(), ["state/log.txt"]);
        assert_eq!(fixture.scratch.read("state/log.txt"), b"plain\n");

        fixture.source.unlock();
        fixture.refresh();
        run_until(&fixture.context, || follower.document.is_loaded());
        assert_eq!(
            fixture.scratch.list_files(),
            ["state/log.txt.enc", "state/notes/1.txt.enc"]
        );
        assert_eq!(*follower.loads.borrow(), [None, Some(b"plain\n".to_vec())]);
    }

    #[test]
    fn a_tampered_file_is_announced_and_kept() {
        let fixture = Fixture::new("announced", FakeKeySource::new_unlocked());
        fixture.refresh();
        fixture.write(LOG, "line\n");
        fixture.settle();
        fixture.scratch.flip_last_byte("state/log.txt.enc");
        let announcement_count = Rc::new(Cell::new(0));
        let _subscription = fixture.store.subscribe_set_aside({
            let announcement_count = announcement_count.clone();
            move || announcement_count.set(announcement_count.get() + 1)
        });
        assert_eq!(
            fixture.read(LOG).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(announcement_count.get(), 1);
        assert_eq!(fixture.read(LOG).unwrap(), None);
        assert_eq!(announcement_count.get(), 1);
        assert_eq!(
            fixture.scratch.list_files(),
            ["state/log.txt.enc.unreadable"]
        );
    }

    #[test]
    fn an_import_is_taken_over_once_the_store_opens() {
        thread_local! {
            static NAMES: RefCell<Option<Vec<u8>>> = RefCell::new(Some(b"a\nb\n".to_vec()));
        }
        let scratch = ScratchFolder::new("import");
        let source = Arc::new(FakeKeySource::new_locked());
        let store = EncryptedStore::new(
            source.clone(),
            scratch.folders(),
            fakes::build_groups(),
            vec![Importer {
                name: LOG,
                merge: fakes::append,
                read: || NAMES.with_borrow(Clone::clone),
                remove: || NAMES.set(None),
            }],
        );
        let fixture = Fixture {
            context: glib::MainContext::new(),
            scratch,
            source,
            store,
        };
        fixture.refresh();
        assert!(NAMES.with_borrow(Option::is_some));
        fixture.source.unlock();
        fixture.refresh();
        assert!(NAMES.with_borrow(Option::is_none));
        assert_eq!(count_lines(&fixture.read(LOG).unwrap().unwrap()), 2);
    }
}
