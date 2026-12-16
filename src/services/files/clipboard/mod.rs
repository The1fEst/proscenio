#[cfg(test)]
mod allocations;
mod cliphist;
mod entry;
mod entryfile;
#[cfg(test)]
pub mod fakes;
mod index;
mod mimetypes;
mod selection;
mod storage;
mod thumbnail;
mod transfer;

use gtk4::gio;
use gtk4::glib;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use wayland_client::Connection;

use cliphist::DatabaseImporter;
pub use entry::{Entry, EntryId};
use entryfile::EntryReader;
use index::Limits;
use selection::{Action, OfferKind, SelectionTracker};
pub use storage::FILE_GROUP;
use storage::{EntryStorage, report};
use transfer::{StopSender, Timeouts};

use super::encryption::{Disk, EncryptedStore, Folders, create_private_folder, remove_folder};
use crate::core::config::{self, Config};
use crate::core::listeners::{Listeners, Subscription};
use crate::core::watch::{self, Watch};
use crate::platform::security::filecipher::FileCipher;
use crate::platform::security::keysource::Key;
use crate::platform::wayland::datacontrol::{SelectionDevice, SelectionEvent, SelectionOffer};

const MEBIBYTE: u64 = 1024 * 1024;
const ENTRY_BYTES: u64 = 64 * MEBIBYTE;
const HELD_LIMITS: Limits = Limits {
    entry_count: 50,
    total_bytes: 64 * MEBIBYTE,
    entry_bytes: ENTRY_BYTES,
};
const NO_LIMITS: Limits = Limits {
    entry_count: usize::MAX,
    total_bytes: u64::MAX,
    entry_bytes: u64::MAX,
};
const TIMEOUTS: Timeouts = Timeouts {
    inactivity: Duration::from_secs(10),
    capture: Duration::from_secs(60),
    paste_inactivity: Duration::from_secs(300),
};
const RESTORE_DELAY: Duration = Duration::from_millis(100);
// An editor may empty the config file before it writes it again. Applying the defaults it stands for in
// between would evict entries for good and record copies for someone who turned that off.
const SETTINGS_DELAY: Duration = Duration::from_secs(1);
const HELD_FOLDER: &str = "cache/clipboard-held";
const LAST_ENTRY_FILE_NAME: &str = "clipboard-entry";

pub fn start(store: &Rc<EncryptedStore>) -> Option<Rc<ClipboardHistory>> {
    let session = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default();
    let largest_limits = build_limits(
        config::CLIPBOARD_ENTRY_LIMIT_RANGE.1 as usize,
        config::CLIPBOARD_SIZE_LIMIT_RANGE_MEGABYTES.1 as u64,
    );
    let result = Connection::connect_to_env()
        .map_err(io::Error::other)
        .and_then(|connection| {
            let folders = Folders::for_shell();
            ClipboardHistory::start(
                store,
                folders,
                session,
                connection,
                largest_limits,
                HELD_LIMITS,
                TIMEOUTS,
            )
        });
    let history = report(result)?;
    history
        .importer
        .replace(Some(Arc::new(DatabaseImporter::for_user())));
    history.follow_config(config::config_path());
    Some(history)
}

#[derive(Clone, Copy, PartialEq)]
struct Settings {
    limits: Limits,
    should_record: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum RecordingState {
    Undecided,
    On,
    Off,
}

fn read_settings(config_path: &Path) -> Option<Settings> {
    let text = match std::fs::read_to_string(config_path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return None,
        text => text.unwrap_or_default(),
    };
    let config = Config::parse(&toml_edit::de::from_str(&text).ok()?);
    Some(Settings {
        limits: build_limits(
            config.clipboard_entry_limit,
            config.clipboard_size_limit_megabytes,
        ),
        should_record: config.should_record_clipboard,
    })
}

fn build_limits(entry_count: usize, total_megabytes: u64) -> Limits {
    let total_bytes = total_megabytes * MEBIBYTE;
    Limits {
        entry_count,
        total_bytes,
        entry_bytes: ENTRY_BYTES.min(total_bytes),
    }
}

pub struct ClipboardHistory {
    store: Rc<EncryptedStore>,
    main_storage: RefCell<Option<Arc<EntryStorage>>>,
    held_storage: Arc<EntryStorage>,
    limits: Cell<Limits>,
    held_limits: Limits,
    settings_change_count: Cell<u64>,
    config_watch: RefCell<Option<Watch>>,
    recording_state: Cell<RecordingState>,
    capture_permission: RefCell<Arc<AtomicBool>>,
    deferred_offer: RefCell<Option<SelectionOffer>>,
    has_applied_settings: Cell<bool>,
    importer: RefCell<Option<Arc<DatabaseImporter>>>,
    has_started_import: Cell<bool>,
    import_permission: Arc<AtomicBool>,
    prepared_opening_count: Cell<u64>,
    has_pending_clear: Cell<bool>,
    pending_choice: RefCell<Option<EntryId>>,
    device: RefCell<Option<Rc<SelectionDevice>>>,
    tracker: RefCell<SelectionTracker>,
    stop_sender: RefCell<Option<StopSender>>,
    offered_readers: RefCell<HashMap<u64, Arc<EntryReader>>>,
    last_entry: RefCell<Option<EntryId>>,
    last_entry_path: PathBuf,
    session: String,
    timeouts: Timeouts,
    listeners: Listeners,
    store_subscription: RefCell<Option<Subscription>>,
}

impl ClipboardHistory {
    fn start(
        store: &Rc<EncryptedStore>,
        folders: Folders,
        session: String,
        connection: Connection,
        limits: Limits,
        held_limits: Limits,
        timeouts: Timeouts,
    ) -> io::Result<Rc<Self>> {
        // What is copied while the keyring is locked goes to disk under a key that only this process knows.
        let held_cipher = FileCipher::new(Key::generate()?);
        let last_entry_path = folders.runtime.join(LAST_ENTRY_FILE_NAME);
        remove_folder(&folders.runtime.join(storage::SCRATCH_FOLDER))?;
        create_private_folder(&folders.runtime)?;
        let held_disk = Disk::new(folders, Some(held_cipher), Arc::default());
        held_disk.remove_folder(HELD_FOLDER)?;
        let last_entry = read_last_entry(&last_entry_path, &session);
        let history = Rc::new(ClipboardHistory {
            store: store.clone(),
            main_storage: RefCell::new(None),
            held_storage: Arc::new(EntryStorage::new(
                held_disk,
                HELD_FOLDER,
                held_limits.cap(limits),
            )),
            limits: Cell::new(limits),
            held_limits,
            settings_change_count: Cell::new(0),
            config_watch: RefCell::new(None),
            recording_state: Cell::new(RecordingState::Undecided),
            capture_permission: RefCell::new(Arc::new(AtomicBool::new(true))),
            deferred_offer: RefCell::new(None),
            has_applied_settings: Cell::new(false),
            importer: RefCell::new(None),
            has_started_import: Cell::new(false),
            import_permission: Arc::new(AtomicBool::new(true)),
            prepared_opening_count: Cell::new(0),
            has_pending_clear: Cell::new(false),
            pending_choice: RefCell::new(None),
            device: RefCell::new(None),
            tracker: RefCell::new(SelectionTracker::new(last_entry.clone())),
            stop_sender: RefCell::new(None),
            offered_readers: RefCell::default(),
            last_entry: RefCell::new(last_entry),
            last_entry_path,
            session,
            timeouts,
            listeners: Listeners::default(),
            store_subscription: RefCell::new(None),
        });
        let weak = Rc::downgrade(&history);
        let device = SelectionDevice::watch(connection, move |event| {
            if let Some(history) = weak.upgrade() {
                history.handle_event(event);
            }
        })
        .ok_or_else(|| io::Error::other("the compositor has no ext-data-control-v1"))?;
        history.device.replace(Some(device));
        let weak = Rc::downgrade(&history);
        history
            .store_subscription
            .replace(Some(store.subscribe(move || {
                if let Some(history) = weak.upgrade() {
                    history.follow_store();
                }
            })));
        history.follow_store();
        Ok(history)
    }
}

impl ClipboardHistory {
    pub fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.listeners.add(listener)
    }

    pub fn find_selected(&self) -> Option<EntryId> {
        self.tracker.borrow().restorable_entry().cloned()
    }

    pub async fn list(&self) -> Vec<Entry> {
        let storages = self.storages();
        let entries = self
            .run_blocking(move || {
                let mut entries: Vec<Entry> = Vec::new();
                for storage in storages {
                    let mut stored_entries = report(storage.list()).unwrap_or_default();
                    entries.retain(|entry| {
                        stored_entries
                            .iter()
                            .all(|stored_entry| stored_entry.id != entry.id)
                    });
                    entries.append(&mut stored_entries);
                }
                entries.sort_by_key(|entry| std::cmp::Reverse(entry.time_ms));
                Ok(entries)
            })
            .await;
        report(entries).unwrap_or_default()
    }

    pub async fn read_thumbnail(&self, id: &EntryId) -> Option<Vec<u8>> {
        let id = id.clone();
        self.find_in_storages(move |storage| storage.read_thumbnail(&id))
            .await
    }

    pub async fn copy(&self, id: &EntryId) -> bool {
        self.pending_choice.replace(Some(id.clone()));
        let Some(reader) = self.open_entry(id).await else {
            return false;
        };
        let is_current = self.pending_choice.borrow().as_ref() == Some(id);
        if !is_current || !self.offer(reader) {
            return false;
        }
        let id = id.clone();
        self.change_storages(move |storage| storage.move_to_top(&id))
            .await;
        true
    }

    pub async fn delete(&self, id: &EntryId) {
        self.forget_selection(|entry| entry == id);
        let id = id.clone();
        self.change_storages(move |storage| storage.remove(&id))
            .await;
    }

    pub async fn clear(&self) {
        self.has_pending_clear
            .set(self.main_storage.borrow().is_none());
        self.stop_sender.take();
        self.deferred_offer.take();
        self.tracker.borrow_mut().forget_capture();
        self.forget_selection(|_| true);
        self.import_permission.store(false, Ordering::SeqCst);
        let importer = self.importer.borrow().clone();
        let removal = importer
            .map(|importer| gio::spawn_blocking(move || report(importer.remove_database())));
        self.change_storages(EntryStorage::clear).await;
        if let Some(removal) = removal {
            let _ = removal.await;
        }
    }
}

impl ClipboardHistory {
    async fn change_storages(
        &self,
        change: impl Fn(&EntryStorage) -> io::Result<()> + Send + 'static,
    ) {
        let storages = self.storages();
        let result = self
            .run_blocking(move || {
                for storage in storages {
                    report(change(&storage));
                }
                Ok(())
            })
            .await;
        report(result);
        self.listeners.notify();
    }

    async fn find_in_storages<T: Send + 'static>(
        &self,
        find: impl Fn(&EntryStorage) -> io::Result<Option<T>> + Send + 'static,
    ) -> Option<T> {
        let storages = self.storages();
        let result = self
            .run_blocking(move || {
                let mut result = Ok(None);
                for storage in storages {
                    match find(&storage) {
                        Ok(None) => {}
                        Ok(value) => return Ok(value),
                        Err(error) => result = Err(error),
                    }
                }
                result
            })
            .await;
        report(result).flatten()
    }

    fn storages(&self) -> Vec<Arc<EntryStorage>> {
        let main_storage = self.main_storage.borrow().clone();
        [self.held_storage.clone()]
            .into_iter()
            .chain(main_storage)
            .collect()
    }

    fn follow_config(self: &Rc<Self>, config_path: PathBuf) {
        self.schedule_settings(config_path.clone());
        let history = Rc::downgrade(self);
        self.config_watch
            .replace(Some(watch::config(config::CLIPBOARD_HISTORY, move || {
                if let Some(history) = history.upgrade() {
                    history.schedule_settings(config_path.clone());
                }
            })));
    }

    fn schedule_settings(self: &Rc<Self>, config_path: PathBuf) {
        let change_count = self.settings_change_count.get() + 1;
        self.settings_change_count.set(change_count);
        let mut last_settings = self.check_settings(&config_path);
        let history = self.clone();
        glib::spawn_future_local(async move {
            loop {
                glib::timeout_future(SETTINGS_DELAY).await;
                if history.settings_change_count.get() != change_count {
                    return;
                }
                let settings = history.check_settings(&config_path);
                if let Some(settings) = settings
                    && last_settings == Some(settings)
                {
                    history.set_recording(settings.should_record);
                    if settings.limits != history.limits.get() {
                        history.apply_limits(settings.limits).await;
                    }
                    history.has_applied_settings.set(true);
                    history.start_import();
                    return;
                }
                last_settings = settings;
            }
        });
    }

    fn check_settings(self: &Rc<Self>, config_path: &Path) -> Option<Settings> {
        let settings = read_settings(config_path)?;
        if !settings.should_record {
            self.set_recording(false);
        }
        Some(settings)
    }

    fn set_recording(self: &Rc<Self>, should_record: bool) {
        let state = if should_record {
            RecordingState::On
        } else {
            RecordingState::Off
        };
        if self.recording_state.replace(state) == state {
            return;
        }
        let deferred_offer = self.deferred_offer.take();
        if should_record {
            match deferred_offer {
                Some(offer) => self.handle_event(SelectionEvent::Offered(offer)),
                None => self.schedule_restore(),
            }
            return;
        }
        self.capture_permission
            .replace(Arc::new(AtomicBool::new(true)))
            .store(false, Ordering::SeqCst);
        self.stop_sender.take();
        let mut tracker = self.tracker.borrow_mut();
        tracker.forget_capture();
        tracker.forget_abandoned();
        drop(tracker);
        self.update_last_entry();
    }

    async fn apply_limits(&self, limits: Limits) {
        self.limits.set(limits);
        self.held_storage.set_limits(self.held_limits.cap(limits));
        if let Some(main_storage) = self.main_storage.borrow().as_ref() {
            main_storage.set_limits(limits);
        }
        self.change_storages(EntryStorage::evict).await;
    }

    fn follow_store(self: &Rc<Self>) {
        let Some(disk) = self.store.disk() else {
            if self.main_storage.take().is_some() {
                self.listeners.notify();
            }
            return;
        };
        let opening_count = self.store.opening_count();
        if self.prepared_opening_count.replace(opening_count) == opening_count {
            return;
        }
        let history = self.clone();
        glib::spawn_future_local(async move {
            let storage = Arc::new(EntryStorage::new(disk, storage::FOLDER, NO_LIMITS));
            let result = history
                .run_blocking({
                    let storage = storage.clone();
                    move || storage.prepare()
                })
                .await;
            report(result);
            while history.has_pending_clear.take() {
                let storage = storage.clone();
                report(history.run_blocking(move || storage.clear()).await);
            }
            if history.store.opening_count() != opening_count || history.store.disk().is_none() {
                return;
            }
            storage.set_limits(history.limits.get());
            history.main_storage.replace(Some(storage));
            history.schedule_restore();
            history.change_storages(EntryStorage::evict).await;
            history.adopt_held_entries().await;
            history.listeners.notify();
            history.start_import();
        });
    }

    fn start_import(self: &Rc<Self>) {
        let (Some(importer), Some(storage)) = (
            self.importer.borrow().clone(),
            self.main_storage.borrow().clone(),
        ) else {
            return;
        };
        if !self.has_applied_settings.get()
            || !storage.disk.is_encrypted()
            || self.has_started_import.replace(true)
        {
            return;
        }
        let key_source = self.store.key_source();
        let permission = self.import_permission.clone();
        let history = self.clone();
        glib::spawn_future_local(async move {
            history.adopt_held_entries().await;
            let result = history
                .run_blocking(move || {
                    let is_permitted = || permission.load(Ordering::SeqCst);
                    importer.import(&storage, key_source.as_ref(), is_permitted)
                })
                .await;
            report(result);
            history.listeners.notify();
        });
    }

    async fn adopt_held_entries(&self) {
        let Some(main_storage) = self.main_storage.borrow().clone() else {
            return;
        };
        let held_storage = self.held_storage.clone();
        let result = self
            .run_blocking(move || main_storage.adopt(&held_storage))
            .await;
        report(result);
    }

    fn handle_event(self: &Rc<Self>, event: SelectionEvent) {
        match event {
            SelectionEvent::Offered(offer) => {
                self.stop_sender.take();
                self.deferred_offer.take();
                let recording_state = self.recording_state.get();
                let kind = if mimetypes::is_own(&offer.mime_types) {
                    OfferKind::Own
                } else if recording_state != RecordingState::On
                    || mimetypes::is_secret(&offer.mime_types)
                {
                    OfferKind::Unread
                } else {
                    OfferKind::Data
                };
                if kind != OfferKind::Own {
                    self.pending_choice.take();
                }
                let action = self.tracker.borrow_mut().apply_offer(kind);
                self.update_last_entry();
                if let Some(Action::StartCapture(capture_number)) = action {
                    self.start_capture(capture_number, offer);
                } else if kind == OfferKind::Unread && recording_state == RecordingState::Undecided
                {
                    self.deferred_offer.replace(Some(offer));
                }
            }
            SelectionEvent::Emptied => {
                self.deferred_offer.take();
                let action = self.tracker.borrow_mut().apply_empty();
                if self.recording_state.get() == RecordingState::Off {
                    self.tracker.borrow_mut().forget_abandoned();
                }
                self.update_last_entry();
                self.follow_action(action);
            }
            SelectionEvent::Requested {
                source_number,
                mime_type,
                destination,
            } => {
                let reader = self.offered_readers.borrow().get(&source_number).cloned();
                if let Some(reader) = reader {
                    self.paste(reader, mime_type, destination);
                }
            }
            SelectionEvent::Canceled { source_number } => {
                let mut offered_readers = self.offered_readers.borrow_mut();
                offered_readers.remove(&source_number);
                if offered_readers.is_empty() {
                    self.tracker.borrow_mut().disown();
                }
            }
            SelectionEvent::Disconnected => {
                eprintln!("clipboard history: the compositor ended the connection");
                self.device.take();
                self.stop_sender.take();
                self.deferred_offer.take();
                self.offered_readers.take();
                self.tracker.borrow_mut().forget_capture();
                self.forget_selection(|_| true);
            }
        }
    }

    fn paste(self: &Rc<Self>, reader: Arc<EntryReader>, mime_type: String, destination: OwnedFd) {
        let storages = self.storages();
        let timeout = self.timeouts.paste_inactivity;
        let history = self.clone();
        glib::spawn_future_local(async move {
            let id = reader.entry.id.clone();
            let result = history
                .run_blocking(move || {
                    let result = match reader.stream(&mime_type) {
                        Ok(Some(stream)) => transfer::paste(stream, destination, timeout),
                        Ok(None) => Ok(()),
                        Err(error) => Err(error),
                    };
                    match &result {
                        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
                        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                            for storage in storages {
                                report(storage.set_aside(&reader.entry.id));
                            }
                        }
                        _ => {}
                    }
                    result
                })
                .await;
            if let Err(error) = &result
                && error.kind() == io::ErrorKind::InvalidData
            {
                history.forget_selection(|entry| *entry == id);
            }
            report(result);
        });
    }

    fn start_capture(self: &Rc<Self>, capture_number: u64, offer: SelectionOffer) {
        let permission = self.capture_permission.borrow().clone();
        let Some((stop_sender, stop_receiver)) = report(transfer::create_stop_signal(permission))
        else {
            self.tracker
                .borrow_mut()
                .apply_capture(capture_number, None);
            return;
        };
        self.stop_sender.replace(Some(stop_sender));
        let main_storage = self.main_storage.borrow().clone();
        let storage = main_storage.unwrap_or_else(|| self.held_storage.clone());
        let timeouts = self.timeouts;
        let history = self.clone();
        glib::spawn_future_local(async move {
            let result = history
                .run_blocking(move || {
                    transfer::capture(
                        &offer.mime_types,
                        |name| offer.request(name),
                        &stop_receiver,
                        &storage,
                        &timeouts,
                    )
                })
                .await;
            let entry = report(result).flatten();
            let is_stored = entry.is_some();
            let action = history
                .tracker
                .borrow_mut()
                .apply_capture(capture_number, entry);
            history.update_last_entry();
            history.follow_action(action);
            if is_stored {
                history.adopt_held_entries().await;
                history.listeners.notify();
            }
        });
    }

    fn follow_action(self: &Rc<Self>, action: Option<Action>) {
        match action {
            Some(Action::FinishCapture) => {
                if let Some(stop_sender) = self.stop_sender.take() {
                    stop_sender.keep_finished();
                }
            }
            Some(Action::RestoreEntry) => self.schedule_restore(),
            Some(Action::StartCapture(_)) | None => {}
        }
    }

    fn schedule_restore(self: &Rc<Self>) {
        let Some(id) = self.tracker.borrow().abandoned_entry().cloned() else {
            return;
        };
        let history = self.clone();
        glib::spawn_future_local(async move {
            // A program that replaces its own copy may withdraw the old one first.
            glib::timeout_future(RESTORE_DELAY).await;
            history.restore_entry(&id).await;
        });
    }

    async fn restore_entry(&self, id: &EntryId) {
        let is_abandoned = || {
            self.recording_state.get() == RecordingState::On
                && self.tracker.borrow().abandoned_entry() == Some(id)
        };
        if !is_abandoned() {
            return;
        }
        if let Some(reader) = self.open_entry(id).await
            && is_abandoned()
        {
            self.offer(reader);
        }
    }

    async fn open_entry(&self, id: &EntryId) -> Option<EntryReader> {
        let id = id.clone();
        self.find_in_storages(move |storage| storage.open_entry(&id))
            .await
    }

    fn offer(&self, reader: EntryReader) -> bool {
        let Some(device) = self.device.borrow().clone() else {
            return false;
        };
        self.stop_sender.take();
        let mut mime_types = reader.entry.mime_types.clone();
        mime_types.push(mimetypes::OWN_MARKER.to_owned());
        let source_number = device.offer(&mime_types);
        self.tracker.borrow_mut().own(reader.entry.id.clone());
        self.offered_readers
            .borrow_mut()
            .insert(source_number, Arc::new(reader));
        self.update_last_entry();
        true
    }

    fn forget_selection(&self, is_forgotten: impl Fn(&EntryId) -> bool) {
        self.pending_choice
            .borrow_mut()
            .take_if(|id| is_forgotten(id));
        let was_own = self.tracker.borrow_mut().forget(is_forgotten);
        if was_own {
            self.offered_readers.take();
            if let Some(device) = self.device.borrow().as_ref() {
                device.withdraw_offer();
            }
        }
        self.update_last_entry();
    }

    fn update_last_entry(&self) {
        let entry = self.find_selected();
        let result = match &entry {
            Some(entry) => {
                std::fs::write(&self.last_entry_path, format!("{}\n{entry}", self.session))
            }
            None => std::fs::remove_file(&self.last_entry_path),
        };
        match result {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => drop(report(result)),
        }
        if self.last_entry.replace(entry.clone()) != entry {
            self.listeners.notify();
        }
    }

    async fn run_blocking<T: Send + 'static>(
        &self,
        task: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let result = gio::spawn_blocking(task)
            .await
            .unwrap_or_else(|_| Err(io::Error::other("a task panicked")));
        self.store.announce_set_aside();
        if let Err(error) = &result
            && error.kind() == io::ErrorKind::InvalidData
        {
            self.listeners.notify();
        }
        result
    }
}

fn read_last_entry(path: &std::path::Path, session: &str) -> Option<EntryId> {
    let text = std::fs::read_to_string(path).ok()?;
    let (stored_session, id) = text.split_once('\n')?;
    if session.is_empty() || stored_session != session {
        return None;
    }
    EntryId::parse(id)
}

#[cfg(test)]
mod tests {
    use super::cliphist::tests::{build_importer, has_database, write_database, write_hook};
    use super::fakes::{Fixture, SESSION, TEXT};
    use super::storage::tests::{ROOMY_LIMITS, lock_index};
    use super::*;
    use crate::platform::wayland::fakes::FakeContent;
    use crate::services::files::encryption::fakes::{FakeKeySource, ScratchFolder};
    use std::time::Instant;

    #[test]
    fn a_copy_outlives_its_program_with_all_its_types() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        let html = vec![b'h'; 300_000];
        let bytes = |bytes: &[u8]| FakeContent::Bytes(bytes.to_vec());
        fixture.compositor.copy(&[
            ("text/html", bytes(&html)),
            ("UTF8_STRING", bytes(b"text")),
            (TEXT, bytes(b"text")),
        ]);
        fixture.wait_for_top("text");
        assert_eq!(fixture.compositor.client_mime_types(), None);

        let clear_time = Instant::now();
        fixture.compositor.clear();
        fixture.wait_for_own_offer();
        assert!(clear_time.elapsed() >= RESTORE_DELAY);
        assert_eq!(
            fixture.compositor.client_mime_types().unwrap(),
            ["text/html", "UTF8_STRING", TEXT, mimetypes::OWN_MARKER]
        );
        assert_eq!(fixture.paste("text/html"), html);
        assert_eq!(fixture.paste(TEXT), b"text");
        assert_eq!(fixture.paste("UTF8_STRING"), b"text");
        assert!(
            !fixture
                .compositor
                .requested_mime_types()
                .contains(&mimetypes::OWN_MARKER.to_owned())
        );
        assert_eq!(
            fixture.list(),
            ["text"],
            "the shell's offer is not captured"
        );

        fixture.compositor.clear();
        fixture.wait_for_empty_selection();
        assert!(fixture.compositor.is_empty(), "a deliberate clear stays");
    }

    #[test]
    fn a_secret_is_neither_read_nor_stored_nor_followed_by_an_older_copy() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.copy_text("older");
        fixture.wait_until_idle();
        let request_count = fixture.compositor.requested_mime_types().len();
        let announced_ids = Rc::new(RefCell::new(Vec::new()));
        let _subscription = fixture.history.subscribe({
            let announced_ids = announced_ids.clone();
            let history = Rc::downgrade(&fixture.history);
            move || {
                let history = history.upgrade().unwrap();
                announced_ids.borrow_mut().push(history.find_selected());
            }
        });
        let secret = FakeContent::Bytes(b"secret".to_vec());
        fixture
            .compositor
            .copy(&[(TEXT, secret.clone()), (mimetypes::SECRET_HINT, secret)]);
        fixture.run_until(|| announced_ids.borrow().last() == Some(&None));
        fixture.compositor.clear();
        fixture.wait_for_empty_selection();
        assert!(fixture.compositor.is_empty());
        assert_eq!(
            fixture.compositor.requested_mime_types().len(),
            request_count
        );
        assert_eq!(fixture.list(), ["older"]);
    }

    #[test]
    fn a_selection_replaced_while_it_is_read_is_dropped() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        let stalled_content = FakeContent::StalledBytes(b"stale".to_vec());
        fixture.compositor.copy(&[(TEXT, stalled_content)]);
        fixture.run_until(|| !fixture.compositor.requested_mime_types().is_empty());
        fixture.copy_text("current");
        assert_eq!(fixture.list(), ["current"]);
        fixture.run_until(|| {
            let names = fixture.scratch.list_files();
            !names.iter().any(|name| name.ends_with(".tmp"))
        });
    }

    #[test]
    fn a_program_that_quits_while_it_is_read_leaves_what_was_complete() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        fixture.compositor.copy(&[
            (TEXT, FakeContent::Bytes(b"complete".to_vec())),
            ("text/html", FakeContent::StalledBytes(b"<b>".to_vec())),
        ]);
        fixture.run_until(|| fixture.compositor.requested_mime_types().len() == 2);
        fixture.compositor.clear();
        fixture.wait_for_own_offer();
        assert_eq!(
            fixture.compositor.client_mime_types().unwrap(),
            [TEXT, mimetypes::OWN_MARKER]
        );
        assert_eq!(fixture.paste(TEXT), b"complete");
    }

    #[test]
    fn a_program_that_replaces_its_own_copy_is_not_overruled() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.copy_text("first");
        fixture.compositor.clear();
        fixture.run_until(|| fixture.history.tracker.borrow().abandoned_entry().is_some());
        let first_id = fixture.run(fixture.history.list()).remove(0).id;
        fixture.copy_text("second");
        fixture.run(fixture.history.restore_entry(&first_id));
        assert_eq!(fixture.compositor.client_mime_types(), None);
    }

    #[test]
    fn copies_made_while_locked_wait_unreadable_on_the_disk_and_join_the_history() {
        let fixture = Fixture::new(FakeKeySource::new_locked());
        for text in ["dropped copy", "first copy", "second copy"] {
            fixture.copy_text(text);
        }
        assert_eq!(fixture.list(), ["second copy", "first copy"]);
        assert!(!fixture.scratch.contains_text("copy"));
        let names = fixture.scratch.list_files();
        assert!(
            names.iter().all(|name| name.starts_with(HELD_FOLDER)),
            "{names:?}"
        );
        fixture.compositor.clear();
        fixture.wait_for_own_offer();
        assert_eq!(fixture.paste(TEXT), b"second copy");

        let main_prefix = format!("{}/", storage::FOLDER);
        fixture.source.unlock();
        fixture.refresh_store();
        fixture.run_until(|| {
            let names = fixture.scratch.list_files();
            names.len() == 3 && names.iter().all(|name| name.starts_with(&main_prefix))
        });
        assert_eq!(fixture.list(), ["second copy", "first copy"]);
        assert_eq!(fixture.paste(TEXT), b"second copy");
        assert!(!fixture.scratch.contains_text("copy"));
    }

    #[test]
    fn a_history_cleared_while_locked_is_cleared_once_it_opens() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        fixture.copy_text("stored earlier");
        fixture.source.lock();
        let fixture = fixture.restart("another session");
        fixture.copy_text("held");
        fixture.run(fixture.history.clear());
        assert!(fixture.list().is_empty());
        fixture.copy_text("copied later");
        fixture.source.unlock();
        fixture.refresh_store();
        fixture.wait_until_open();
        assert_eq!(fixture.list(), ["copied later"]);
    }

    #[test]
    fn without_a_keyring_service_the_entries_are_plain_files() {
        let fixture = Fixture::new(FakeKeySource::new_absent());
        fixture.wait_until_open();
        fixture.copy_text("plain text");
        assert!(fixture.scratch.contains_text("plain text"));
        fixture.compositor.clear();
        fixture.wait_for_own_offer();
        assert_eq!(fixture.paste(TEXT), b"plain text");
    }

    #[test]
    fn the_last_copy_returns_after_a_restart_but_not_after_a_new_login() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        fixture.copy_text("last");
        let fixture = fixture.restart(SESSION);
        fixture.wait_for_own_offer();
        assert_eq!(fixture.paste(TEXT), b"last");

        let fixture = fixture.restart("another session");
        fixture.wait_until_open();
        fixture.wait_for_empty_selection();
        assert!(fixture.compositor.is_empty());
        assert_eq!(fixture.list(), ["last"]);
    }

    #[test]
    fn an_entry_can_be_copied_again_and_deleted_while_it_is_offered() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        fixture.copy_text("one");
        let one = fixture.run(fixture.history.list()).remove(0);
        fixture.copy_text("two");
        let change_count = Rc::new(Cell::new(0));
        let _subscription = fixture.history.subscribe({
            let change_count = change_count.clone();
            move || change_count.set(change_count.get() + 1)
        });
        assert!(fixture.run(fixture.history.copy(&one.id)));
        assert!(change_count.get() > 0);
        fixture.wait_for_own_offer();
        assert_eq!(fixture.list(), ["one", "two"]);
        assert_eq!(fixture.paste(TEXT), b"one");

        fixture.run(fixture.history.delete(&one.id));
        fixture.run_until(|| fixture.compositor.is_empty());
        assert_eq!(fixture.list(), ["two"]);
        assert!(!fixture.run(fixture.history.copy(&one.id)));

        fixture.copy_text("three");
        fixture.run(fixture.history.clear());
        fixture.compositor.clear();
        fixture.wait_for_empty_selection();
        assert!(fixture.compositor.is_empty() && fixture.list().is_empty());
    }

    #[test]
    fn damaged_content_is_set_aside_by_the_paste_that_meets_it() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        let text = "x".repeat(200_000);
        let content = FakeContent::Bytes(text.into_bytes());
        fixture.compositor.copy(&[(TEXT, content)]);
        fixture.wait_for_top(&format!("{}…", "x".repeat(100)));
        fixture.compositor.clear();
        fixture.wait_for_own_offer();
        let id = fixture.run(fixture.history.list()).remove(0).id;
        let path = format!("{}/{id}.enc", storage::FOLDER);
        let mut sealed_bytes = fixture.scratch.read(&path);
        sealed_bytes[100_000] ^= 1;
        std::fs::write(fixture.scratch.path(&path), sealed_bytes).unwrap();
        let change_count = Rc::new(Cell::new(0));
        let _subscription = fixture.history.subscribe({
            let change_count = change_count.clone();
            move || change_count.set(change_count.get() + 1)
        });
        assert_eq!(fixture.paste(TEXT).len(), 64 * 1024);
        fixture.run_until(|| change_count.get() > 0 && fixture.compositor.is_empty());
        assert!(fixture.list().is_empty());
        let unreadable_path = format!("{path}.unreadable");
        assert!(fixture.scratch.list_files().contains(&unreadable_path));
    }

    #[test]
    fn plain_entries_are_encrypted_once_a_keyring_service_appears() {
        let fixture = Fixture::new(FakeKeySource::new_absent());
        fixture.wait_until_open();
        fixture.copy_text("plain text");
        fixture.source.lock();
        fixture.refresh_store();
        fixture.run_until(|| fixture.history.main_storage.borrow().is_none());
        fixture.source.unlock();
        fixture.refresh_store();
        fixture.wait_until_open();
        assert_eq!(fixture.list(), ["plain text"]);
        assert!(!fixture.scratch.contains_text("plain text"));
        fixture.compositor.clear();
        fixture.wait_for_own_offer();
        assert_eq!(fixture.paste(TEXT), b"plain text");
    }

    #[test]
    fn an_unreadable_held_folder_does_not_hide_the_history() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        fixture.copy_text("text");
        let held_path = fixture.scratch.path(HELD_FOLDER);
        std::fs::create_dir_all(held_path.parent().unwrap()).unwrap();
        let _ = std::fs::remove_dir_all(&held_path);
        std::fs::write(&held_path, b"").unwrap();
        assert_eq!(fixture.list(), ["text"]);
        let id = fixture.run(fixture.history.list()).remove(0).id;
        assert!(fixture.run(fixture.history.copy(&id)));
    }

    #[test]
    fn clearing_the_history_drops_the_copy_being_read() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        fixture.compositor.copy(&[
            (TEXT, FakeContent::Bytes(b"complete".to_vec())),
            ("text/html", FakeContent::StalledBytes(b"<b>".to_vec())),
        ]);
        fixture.run_until(|| fixture.compositor.requested_mime_types().len() == 2);
        fixture.run(fixture.history.clear());
        fixture.compositor.clear();
        fixture.wait_for_empty_selection();
        assert!(fixture.compositor.is_empty() && fixture.list().is_empty());
    }

    #[test]
    fn a_choice_that_was_overtaken_is_not_offered() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        fixture.copy_text("one");
        fixture.copy_text("two");
        let [two, one] = fixture.run(fixture.history.list()).try_into().unwrap();
        let (is_one_offered, is_two_offered) = fixture.run(async {
            let mut first_choice = std::pin::pin!(fixture.history.copy(&one.id));
            std::future::poll_fn(|context| {
                assert!(first_choice.as_mut().poll(context).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
            let is_two_offered = fixture.history.copy(&two.id).await;
            (first_choice.await, is_two_offered)
        });
        assert_eq!((is_one_offered, is_two_offered), (false, true));
        fixture.wait_for_own_offer();
        assert_eq!(fixture.paste(TEXT), b"two");
    }

    #[test]
    fn a_paste_of_the_offer_before_the_last_one_still_gets_its_content() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        fixture.copy_text("one");
        fixture.copy_text("two");
        let [two, one] = fixture.run(fixture.history.list()).try_into().unwrap();
        assert!(fixture.run(fixture.history.copy(&one.id)));
        fixture.wait_for_own_offer();
        let reader = fixture.compositor.paste(TEXT);
        let main_storage = fixture.history.main_storage.borrow().clone().unwrap();
        let two_reader = main_storage.open_entry(&two.id).unwrap().unwrap();
        assert!(fixture.history.offer(two_reader));
        fixture.run_until(|| fixture.history.offered_readers.borrow().len() == 1);
        assert_eq!(fixture.receive(reader), b"one");
    }

    #[test]
    fn nothing_is_offered_once_the_compositor_ended_the_device() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        fixture.copy_text("one");
        let entry = fixture.run(fixture.history.list()).remove(0);
        fixture.compositor.finish_devices();
        fixture.run_until(|| fixture.history.device.borrow().is_none());
        assert!(!fixture.run(fixture.history.copy(&entry.id)));
        assert!(!fixture.history.last_entry_path.exists());
    }

    #[test]
    fn a_config_that_cannot_be_parsed_decides_nothing() {
        let scratch = ScratchFolder::new("clipboard-limits");
        let path = scratch.folders().runtime.join("config.toml");
        let read = || {
            read_settings(&path).map(|settings| {
                let limits = settings.limits;
                let sizes = (limits.entry_count, limits.total_bytes, limits.entry_bytes);
                (sizes, settings.should_record)
            })
        };
        let default_sizes = (750, 256 * MEBIBYTE, ENTRY_BYTES);
        assert_eq!(read(), Some((default_sizes, true)));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "[search.clipboardHistory]\nsizeLimitMegabytes = 32\nenable = false",
        )
        .unwrap();
        assert_eq!(read(), Some(((750, 32 * MEBIBYTE, 32 * MEBIBYTE), false)));
        std::fs::write(&path, "[search.clipboardHistory").unwrap();
        assert_eq!(read(), None);
    }

    #[test]
    fn limits_are_read_again_until_the_config_can_be_parsed() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        let path = fixture.scratch.folders().runtime.join("config.toml");
        std::fs::write(&path, "[search.clipboardHistory").unwrap();
        fixture
            .context
            .with_thread_default(|| fixture.history.schedule_settings(path.clone()))
            .unwrap();
        let start_time = Instant::now();
        fixture.run_until(|| start_time.elapsed() > SETTINGS_DELAY.mul_f64(1.5));
        assert!(fixture.history.limits.get() == ROOMY_LIMITS);
        std::fs::write(&path, "[search.clipboardHistory]\nentryLimit = 60").unwrap();
        fixture.run_until(|| fixture.history.limits.get().entry_count == 60);
    }

    #[test]
    fn lower_limits_apply_at_once_and_after_a_restart() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        for text in ["one", "two", "three"] {
            fixture.copy_text(text);
        }
        let limit_count = |entry_count| Limits {
            entry_count,
            ..ROOMY_LIMITS
        };
        fixture.run(fixture.history.apply_limits(limit_count(2)));
        assert_eq!(fixture.list(), ["three", "two"]);
        let fixture = fixture.restart_with_limits(limit_count(1));
        fixture.wait_until_open();
        fixture.wait_until_idle();
        assert_eq!(fixture.list(), ["three"]);
    }

    #[test]
    fn limits_lowered_while_the_keyring_is_locked_hold_once_it_opens() {
        let fixture = Fixture::new(FakeKeySource::new_locked());
        fixture.copy_text("one");
        fixture.copy_text("two");
        let limits = Limits {
            entry_count: 1,
            ..ROOMY_LIMITS
        };
        fixture.run(fixture.history.apply_limits(limits));
        assert_eq!(fixture.list(), ["two"]);
        fixture.copy_text("a text above the limit");
        let limits = Limits {
            entry_bytes: 10,
            total_bytes: 10,
            ..limits
        };
        fixture.run(fixture.history.apply_limits(limits));
        fixture.source.unlock();
        fixture.refresh_store();
        fixture.wait_until_open();
        fixture.wait_until_idle();
        assert_eq!(fixture.list(), ["a text above the limit"]);
        fixture.copy_text("three");
        fixture.wait_until_idle();
        assert_eq!(fixture.list(), ["three"]);
    }

    #[test]
    fn nothing_is_read_stored_or_offered_while_recording_is_off() {
        for is_locked in [false, true] {
            let source = if is_locked {
                FakeKeySource::new_locked()
            } else {
                FakeKeySource::new_unlocked()
            };
            let fixture = Fixture::new(source);
            if !is_locked {
                fixture.wait_until_open();
            }
            fixture.copy_text("recorded");
            fixture.wait_until_idle();
            let stored_files = fixture.scratch.list_files();
            fixture.set_recording(false);
            let request_count = fixture.compositor.requested_mime_types().len();
            let content = FakeContent::Bytes(b"unrecorded".to_vec());
            fixture.compositor.copy(&[(TEXT, content)]);
            fixture.run_until(|| fixture.history.find_selected().is_none());
            fixture.compositor.clear();
            fixture.wait_for_empty_selection();
            fixture.wait_until_idle();
            assert!(fixture.compositor.is_empty());
            let requested_mime_types = fixture.compositor.requested_mime_types();
            assert_eq!(requested_mime_types.len(), request_count);
            assert_eq!(fixture.list(), ["recorded"]);
            let current_files: Vec<_> = fixture
                .scratch
                .list_files()
                .into_iter()
                .filter(|name| !stored_files.contains(name))
                .collect();
            assert!(current_files.is_empty(), "{current_files:?}");
        }
    }

    #[test]
    fn a_stored_copy_is_not_offered_back_after_recording_was_turned_off() {
        for is_source_gone in [false, true] {
            let fixture = Fixture::new(FakeKeySource::new_unlocked());
            fixture.wait_until_open();
            fixture.copy_text("text");
            let wait_until_abandoned = || {
                fixture.compositor.clear();
                fixture.run_until(|| fixture.history.tracker.borrow().abandoned_entry().is_some());
            };
            if is_source_gone {
                wait_until_abandoned();
            }
            fixture.set_recording(false);
            if !is_source_gone {
                fixture.compositor.clear();
            }
            fixture.wait_for_empty_selection();
            fixture.wait_until_idle();
            assert!(fixture.compositor.is_empty());
            assert!(!fixture.history.last_entry_path.exists());
            fixture.set_recording(true);
            fixture.wait_until_idle();
            assert!(fixture.compositor.is_empty());
        }
    }

    #[test]
    fn a_capture_in_progress_is_discarded_when_recording_is_turned_off() {
        for is_source_gone in [false, true] {
            let fixture = Fixture::new(FakeKeySource::new_unlocked());
            fixture.wait_until_open();
            fixture.wait_until_idle();
            let stored_files = fixture.scratch.list_files();
            fixture.compositor.copy(&[
                (TEXT, FakeContent::Bytes(b"complete".to_vec())),
                ("text/html", FakeContent::StalledBytes(b"<b>".to_vec())),
            ]);
            fixture.run_until(|| fixture.compositor.requested_mime_types().len() == 2);
            let storage = fixture.history.main_storage.borrow().clone().unwrap();
            let guard = lock_index(&storage);
            if is_source_gone {
                fixture
                    .context
                    .with_thread_default(|| fixture.history.handle_event(SelectionEvent::Emptied))
                    .unwrap();
            }
            fixture.set_recording(false);
            drop(guard);
            fixture.wait_until_idle();
            assert!(fixture.list().is_empty());
            assert_eq!(fixture.scratch.list_files(), stored_files);
            assert_eq!(fixture.compositor.client_mime_types(), None);
        }
    }

    #[test]
    fn the_shells_own_offer_is_served_until_something_replaces_it() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        fixture.copy_text("text");
        fixture.compositor.clear();
        fixture.wait_for_own_offer();
        fixture.set_recording(false);
        fixture.wait_until_idle();
        assert_eq!(fixture.paste(TEXT), b"text");
        let request_count = fixture.compositor.requested_mime_types().len();
        let content = FakeContent::Bytes(b"unrecorded".to_vec());
        fixture.compositor.copy(&[(TEXT, content)]);
        fixture.run_until(|| fixture.history.offered_readers.borrow().is_empty());
        fixture.compositor.clear();
        fixture.wait_for_empty_selection();
        fixture.wait_until_idle();
        assert!(fixture.compositor.is_empty());
        let requested_mime_types = fixture.compositor.requested_mime_types();
        assert_eq!(requested_mime_types.len(), request_count);
    }

    #[test]
    fn stored_entries_can_be_copied_limited_and_deleted_while_recording_is_off() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        for text in ["one", "two", "three"] {
            fixture.copy_text(text);
        }
        fixture.wait_until_idle();
        fixture.set_recording(false);
        let [_, two, one] = fixture.run(fixture.history.list()).try_into().unwrap();
        assert!(fixture.run(fixture.history.copy(&one.id)));
        fixture.wait_for_own_offer();
        assert_eq!(fixture.paste(TEXT), b"one");
        assert_eq!(fixture.history.find_selected(), Some(one.id));
        assert_eq!(fixture.list(), ["one", "three", "two"]);
        fixture.run(fixture.history.delete(&two.id));
        assert_eq!(fixture.list(), ["one", "three"]);
        fixture.run(fixture.history.apply_limits(Limits {
            entry_count: 1,
            ..ROOMY_LIMITS
        }));
        assert_eq!(fixture.list(), ["one"]);
        fixture.run(fixture.history.clear());
        assert!(fixture.list().is_empty());
    }

    #[test]
    fn recording_resumes_with_the_next_copy() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        fixture.copy_text("before");
        fixture.wait_until_idle();
        fixture.set_recording(false);
        let request_count = fixture.compositor.requested_mime_types().len();
        let content = FakeContent::Bytes(b"unrecorded".to_vec());
        fixture.compositor.copy(&[(TEXT, content)]);
        fixture.run_until(|| fixture.history.find_selected().is_none());
        fixture.set_recording(true);
        fixture.wait_until_idle();
        let requested_mime_types = fixture.compositor.requested_mime_types();
        assert_eq!(requested_mime_types.len(), request_count);
        fixture.copy_text("after");
        assert_eq!(fixture.list(), ["after", "before"]);
    }

    #[test]
    fn the_first_selection_waits_for_the_decision_to_record() {
        for should_record in [false, true] {
            let fixture = Fixture::new_undecided(FakeKeySource::new_unlocked());
            fixture.wait_until_open();
            let content = FakeContent::Bytes(b"text".to_vec());
            fixture.compositor.copy(&[(TEXT, content)]);
            fixture.run_until(|| fixture.history.deferred_offer.borrow().is_some());
            fixture.wait_until_idle();
            assert!(fixture.compositor.requested_mime_types().is_empty());
            fixture.set_recording(should_record);
            assert!(fixture.history.deferred_offer.borrow().is_none());
            if should_record {
                fixture.wait_for_top("text");
            } else {
                fixture.wait_until_idle();
                assert!(fixture.compositor.requested_mime_types().is_empty());
                assert!(fixture.list().is_empty());
            }
        }
    }

    #[test]
    fn the_last_copy_returns_after_a_restart_only_once_recording_is_known_to_be_on() {
        for should_record in [false, true] {
            let fixture = Fixture::new(FakeKeySource::new_unlocked());
            fixture.wait_until_open();
            fixture.copy_text("last");
            fixture.wait_until_idle();
            let fixture = fixture.restart_undecided();
            fixture.wait_until_open();
            fixture.run_until(|| fixture.history.tracker.borrow().abandoned_entry().is_some());
            fixture.wait_until_idle();
            assert!(fixture.compositor.is_empty());
            fixture.set_recording(should_record);
            if should_record {
                fixture.wait_for_own_offer();
                assert_eq!(fixture.paste(TEXT), b"last");
            } else {
                fixture.wait_until_idle();
                assert!(fixture.compositor.is_empty());
            }
        }
    }

    fn write_config(fixture: &Fixture, text: &str) -> PathBuf {
        let path = fixture.scratch.folders().runtime.join("config.toml");
        std::fs::write(&path, text).unwrap();
        path
    }

    fn schedule_settings(fixture: &Fixture, path: &Path) {
        fixture
            .context
            .with_thread_default(|| fixture.history.schedule_settings(path.to_owned()))
            .unwrap();
    }

    const DISABLED_CONFIG: &str = "[search.clipboardHistory]\nenable = false";

    #[test]
    fn a_config_that_turns_recording_off_applies_at_once() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        let path = write_config(&fixture, DISABLED_CONFIG);
        schedule_settings(&fixture, &path);
        assert!(fixture.history.recording_state.get() == RecordingState::Off);
    }

    #[test]
    fn a_config_that_is_empty_for_a_moment_does_not_turn_recording_on() {
        for fixture in [
            Fixture::new_undecided(FakeKeySource::new_unlocked()),
            Fixture::new(FakeKeySource::new_unlocked()),
        ] {
            let has_decided = fixture.history.recording_state.get() != RecordingState::Undecided;
            if has_decided {
                fixture.set_recording(false);
            }
            let content = FakeContent::Bytes(b"text".to_vec());
            fixture.compositor.copy(&[(TEXT, content)]);
            let path = write_config(&fixture, "");
            schedule_settings(&fixture, &path);
            write_config(&fixture, DISABLED_CONFIG);
            fixture.wait_until_idle();
            assert!(fixture.history.recording_state.get() == RecordingState::Off);
            assert!(fixture.compositor.requested_mime_types().is_empty());
        }
    }

    #[test]
    fn a_config_found_empty_once_after_a_delay_does_not_turn_recording_on() {
        let fixture = Fixture::new_undecided(FakeKeySource::new_unlocked());
        let path = write_config(&fixture, DISABLED_CONFIG);
        schedule_settings(&fixture, &path);
        write_config(&fixture, "");
        let start_time = Instant::now();
        fixture.run_until(|| start_time.elapsed() > SETTINGS_DELAY.mul_f64(1.5));
        assert!(fixture.history.recording_state.get() == RecordingState::Off);
        write_config(&fixture, DISABLED_CONFIG);
        fixture.wait_until_idle();
        assert!(fixture.history.recording_state.get() == RecordingState::Off);
    }

    #[test]
    fn clearing_the_history_also_drops_a_selection_that_still_waits() {
        let fixture = Fixture::new_undecided(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        let content = FakeContent::Bytes(b"text".to_vec());
        fixture.compositor.copy(&[(TEXT, content)]);
        fixture.run_until(|| fixture.history.deferred_offer.borrow().is_some());
        fixture.run(fixture.history.clear());
        fixture.set_recording(true);
        fixture.wait_until_idle();
        assert!(fixture.compositor.requested_mime_types().is_empty());
        assert!(fixture.list().is_empty());
    }

    #[test]
    fn nothing_is_recorded_until_the_config_can_be_parsed() {
        let fixture = Fixture::new_undecided(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        let content = FakeContent::Bytes(b"text".to_vec());
        fixture.compositor.copy(&[(TEXT, content)]);
        let path = write_config(&fixture, "[search.clipboardHistory");
        schedule_settings(&fixture, &path);
        let start_time = Instant::now();
        fixture.run_until(|| start_time.elapsed() > SETTINGS_DELAY.mul_f64(2.5));
        assert!(fixture.history.recording_state.get() == RecordingState::Undecided);
        assert!(fixture.compositor.requested_mime_types().is_empty());
        write_config(&fixture, "[search.clipboardHistory]\nenable = true");
        fixture.wait_for_top("text");
    }

    fn start_import(fixture: &Fixture) {
        let importer = Arc::new(build_importer(&fixture.scratch));
        fixture.history.importer.replace(Some(importer));
        fixture.history.has_applied_settings.set(true);
        fixture
            .context
            .with_thread_default(|| fixture.history.start_import())
            .unwrap();
    }

    #[test]
    fn an_old_database_is_imported_whether_recording_is_on_or_off() {
        for should_record in [true, false] {
            let fixture = Fixture::new(FakeKeySource::new_unlocked());
            fixture.wait_until_open();
            fixture.copy_text("stored");
            fixture.set_recording(should_record);
            write_database(&fixture.scratch, &[b"one", b"two"]);
            start_import(&fixture);
            fixture.wait_until_idle();
            assert_eq!(fixture.list(), ["stored", "two", "one"]);
            assert!(!has_database(&fixture.scratch));
            assert!(!fixture.scratch.contains_text("two"));
        }
    }

    #[test]
    fn an_import_waits_until_the_key_is_available() {
        let fixture = Fixture::new(FakeKeySource::new_locked());
        fixture.copy_text("held");
        write_database(&fixture.scratch, &[b"one", b"held"]);
        start_import(&fixture);
        fixture.wait_until_idle();
        assert!(has_database(&fixture.scratch));
        assert_eq!(fixture.list(), ["held"]);
        fixture.source.unlock();
        fixture.refresh_store();
        fixture.run_until(|| !has_database(&fixture.scratch));
        fixture.wait_until_idle();
        assert_eq!(fixture.list(), ["held", "one"]);
    }

    #[test]
    fn nothing_is_imported_into_plain_files() {
        let fixture = Fixture::new(FakeKeySource::new_absent());
        fixture.wait_until_open();
        write_database(&fixture.scratch, &[b"one"]);
        start_import(&fixture);
        fixture.wait_until_idle();
        assert!(has_database(&fixture.scratch));
        assert!(fixture.list().is_empty());
    }

    #[test]
    fn an_import_waits_for_the_settings_and_follows_their_limits() {
        let fixture = Fixture::new_undecided(FakeKeySource::new_unlocked());
        let contents: Vec<String> = (0..60).map(|number| number.to_string()).collect();
        let contents: Vec<&[u8]> = contents.iter().map(String::as_bytes).collect();
        write_database(&fixture.scratch, &contents);
        let importer = Arc::new(build_importer(&fixture.scratch));
        fixture.history.importer.replace(Some(importer));
        fixture.wait_until_open();
        fixture.wait_until_idle();
        assert!(has_database(&fixture.scratch));
        let path = write_config(&fixture, "[search.clipboardHistory]\nentryLimit = 50");
        schedule_settings(&fixture, &path);
        fixture.run_until(|| !has_database(&fixture.scratch));
        fixture.wait_until_idle();
        assert_eq!(fixture.list().len(), 50);
        assert_eq!(fixture.list()[49], "10");
    }

    #[test]
    fn clearing_the_history_removes_a_database_that_still_waits() {
        let fixture = Fixture::new(FakeKeySource::new_locked());
        write_database(&fixture.scratch, &[b"one"]);
        start_import(&fixture);
        fixture.run(fixture.history.clear());
        assert!(!has_database(&fixture.scratch));
        write_database(&fixture.scratch, &[b"two"]);
        fixture.source.unlock();
        fixture.refresh_store();
        fixture.wait_until_open();
        fixture.wait_until_idle();
        assert!(fixture.list().is_empty());
    }

    #[test]
    fn clearing_the_history_stops_a_running_import_for_good() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        write_database(&fixture.scratch, &[b"one", b"two", b"three"]);
        write_hook(
            &fixture.scratch,
            "[ \"$*\" = 'decode 1' ] && for _ in $(seq 3000); do [ -e \"$database.resumed\" ] && break; sleep 0.01; done",
        );
        start_import(&fixture);
        fixture.run_until(|| {
            let storage = fixture.history.main_storage.borrow().clone().unwrap();
            storage.list().unwrap().len() == 2
        });
        fixture.run(fixture.history.clear());
        assert!(!has_database(&fixture.scratch));
        write_database(&fixture.scratch, &[b"one", b"two", b"three"]);
        fixture.scratch.write("runtime/cliphist/db.resumed", b"");
        fixture.wait_until_idle();
        assert!(fixture.list().is_empty());
        assert!(has_database(&fixture.scratch));
    }

    #[test]
    fn a_thumbnail_is_read_back_for_a_copied_image() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        let png = storage::tests::build_png(30, 20);
        fixture
            .compositor
            .copy(&[("image/png", FakeContent::Bytes(png))]);
        fixture.wait_for_top("");
        let entry = fixture.run(fixture.history.list()).remove(0);
        assert_eq!(entry.image_size, Some((30, 20)));
        let thumbnail = fixture.run(fixture.history.read_thumbnail(&entry.id));
        assert!(thumbnail.unwrap().starts_with(b"\x89PNG"));
        let unknown_id = EntryId::generate().unwrap();
        assert_eq!(
            fixture.run(fixture.history.read_thumbnail(&unknown_id)),
            None
        );
    }
}
