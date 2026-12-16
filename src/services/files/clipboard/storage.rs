use hkdf::hmac::{HmacReset, KeyInit, Mac};
use sha2::Sha256;
use std::collections::HashSet;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::entry::{ContentDigest, Entry, EntryId};
use super::entryfile::{Description, EntryReader, EntryWriter, PendingEntry};
use super::index::{Index, Limits};
use super::mimetypes;
use super::thumbnail::Thumbnail;
use crate::platform::security::filecipher::NO_SOURCE;
use crate::platform::security::keysource::KeySource;
use crate::services::files::encryption::{Disk, FileGroup};

pub const FOLDER: &str = "cache/clipboard";
pub const SCRATCH_FOLDER: &str = "clipboard";
const INDEX_FILE_NAME: &str = "index.json";
const THUMBNAIL_SUFFIX: &str = ".thumbnail";
const DIGEST_KEY_PURPOSE: &str = "proscenio clipboard digest";

pub const FILE_GROUP: FileGroup = FileGroup {
    folder: FOLDER,
    contains: |file_name| file_name == INDEX_FILE_NAME || parse_file_name(file_name).is_some(),
    merge: None,
};

enum FileKind {
    Entry,
    Thumbnail,
}

fn parse_file_name(file_name: &str) -> Option<(EntryId, FileKind)> {
    match file_name.strip_suffix(THUMBNAIL_SUFFIX) {
        Some(stem) => Some((EntryId::parse(stem)?, FileKind::Thumbnail)),
        None => Some((EntryId::parse(file_name)?, FileKind::Entry)),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn report<T>(result: io::Result<T>) -> Option<T> {
    result
        .inspect_err(|error| eprintln!("clipboard history: {error}"))
        .ok()
}

#[derive(Debug, PartialEq)]
pub enum AppendResult {
    Stored,
    TooLarge,
    Full,
    Canceled,
}

pub struct EntryStorage {
    pub(super) disk: Disk,
    folder: &'static str,
    limits: Mutex<Limits>,
    digest_key: ContentDigest,
    index_lock: Mutex<()>,
    adoption_lock: Mutex<()>,
    clear_count: AtomicU64,
}

impl EntryStorage {
    pub fn new(disk: Disk, folder: &'static str, limits: Limits) -> Self {
        EntryStorage {
            digest_key: disk.derive_key(DIGEST_KEY_PURPOSE),
            disk,
            folder,
            limits: Mutex::new(limits),
            index_lock: Mutex::default(),
            adoption_lock: Mutex::default(),
            clear_count: AtomicU64::new(0),
        }
    }

    fn limits(&self) -> Limits {
        *lock(&self.limits)
    }

    pub fn set_limits(&self, limits: Limits) {
        *lock(&self.limits) = limits;
    }

    pub fn create_entry(&self, clear_count: u64) -> io::Result<EntryWriter<'_>> {
        EntryWriter::new(
            self,
            EntryId::generate()?,
            self.compute_next_time()?,
            clear_count,
            self.limits().entry_bytes,
        )
    }

    pub fn list(&self) -> io::Result<Vec<Entry>> {
        let _guard = lock(&self.index_lock);
        Ok(self.load_index()?.entries)
    }

    pub fn insert(&self, pending_entry: PendingEntry) -> io::Result<bool> {
        self.insert_if(pending_entry, || true)
    }

    pub fn insert_if(
        &self,
        pending_entry: PendingEntry,
        is_permitted: impl FnOnce() -> bool,
    ) -> io::Result<bool> {
        let PendingEntry {
            file,
            entry,
            thumbnail_png,
            clear_count,
        } = pending_entry;
        let _guard = lock(&self.index_lock);
        if clear_count != self.clear_count() || !is_permitted() {
            return Ok(false);
        }
        let mut index = self.load_index()?;
        if let Some(png) = thumbnail_png {
            let name = self.build_thumbnail_name(&entry.id);
            report(self.disk.write(&name, &png, &NO_SOURCE));
        }
        file.publish()?;
        for id in index.add(entry) {
            report(self.remove_files(&id));
        }
        self.evict_from(&mut index);
        report(self.write_index(&index));
        Ok(true)
    }

    pub fn create_oldest_entry(&self, default_time_ms: u64) -> io::Result<EntryWriter<'_>> {
        let time_ms = {
            let _guard = lock(&self.index_lock);
            let index = self.load_index()?;
            index
                .entries
                .last()
                .map_or(default_time_ms, |entry| entry.time_ms.saturating_sub(1))
        };
        EntryWriter::new(
            self,
            EntryId::generate()?,
            time_ms,
            self.clear_count(),
            self.limits().entry_bytes,
        )
    }

    pub fn append(
        &self,
        pending_entry: PendingEntry,
        is_permitted: impl FnOnce() -> bool,
    ) -> io::Result<AppendResult> {
        let PendingEntry {
            file,
            entry,
            thumbnail_png,
            ..
        } = pending_entry;
        let _guard = lock(&self.index_lock);
        if !is_permitted() {
            return Ok(AppendResult::Canceled);
        }
        let mut index = self.load_index()?;
        if let Some(position) = index.find_content(&entry.digest) {
            let equal_id = index.entries[position].id.clone();
            match self.verify(&equal_id, &entry.digest) {
                Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                    self.set_aside(&equal_id)?;
                    index.entries.remove(position);
                }
                result => return result.map(|()| AppendResult::Stored),
            }
        }
        let free_bytes = index.compute_free_bytes(&self.limits());
        if free_bytes == 0 {
            return Ok(AppendResult::Full);
        }
        if entry.size_bytes > free_bytes {
            return Ok(AppendResult::TooLarge);
        }
        if let Some(png) = thumbnail_png {
            let name = self.build_thumbnail_name(&entry.id);
            self.disk.write(&name, &png, &NO_SOURCE)?;
        }
        file.publish()?;
        if let Err(error) = self.verify(&entry.id, &entry.digest) {
            report(self.remove_files(&entry.id));
            return Err(error);
        }
        index.add(entry);
        self.write_index(&index)?;
        Ok(AppendResult::Stored)
    }

    fn verify(&self, id: &EntryId, digest: &ContentDigest) -> io::Result<()> {
        let reader = self.open_entry(id)?.ok_or(io::ErrorKind::NotFound)?;
        let name = mimetypes::find_primary(&reader.entry.mime_types).unwrap_or_default();
        let mut stream = reader.stream(name)?.ok_or(io::ErrorKind::InvalidData)?;
        let mut digester = self.build_digester();
        while let Some(chunk) = stream.next_chunk()? {
            digester.update(chunk);
        }
        let is_equal = digester.finalize().into_bytes().as_slice() == digest;
        is_equal
            .then_some(())
            .ok_or_else(|| io::ErrorKind::InvalidData.into())
    }

    pub fn confirm_durable(&self, key_source: &dyn KeySource) -> io::Result<()> {
        self.disk.sync_parents(self.folder)?;
        if self.disk.has_key_in(key_source) {
            Ok(())
        } else {
            Err(io::Error::other("the keyring does not hand out the key"))
        }
    }

    pub fn evict(&self) -> io::Result<()> {
        let _guard = lock(&self.index_lock);
        let mut index = self.load_index()?;
        if self.evict_from(&mut index) {
            self.write_index(&index)?;
        }
        Ok(())
    }

    fn evict_from(&self, index: &mut Index) -> bool {
        let evicted_ids = index.evict(&self.limits());
        for id in &evicted_ids {
            report(self.remove_files(id));
        }
        !evicted_ids.is_empty()
    }

    pub(super) fn clear_count(&self) -> u64 {
        self.clear_count.load(Ordering::SeqCst)
    }

    fn compute_next_time(&self) -> io::Result<u64> {
        let _guard = lock(&self.index_lock);
        Ok(self.load_index()?.compute_next_time())
    }

    pub fn set_aside(&self, id: &EntryId) -> io::Result<()> {
        match self.disk.set_aside_damaged(&self.build_name(id)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    pub fn open_entry(&self, id: &EntryId) -> io::Result<Option<EntryReader>> {
        let name = self.build_name(id);
        let result = self
            .disk
            .open_segments(&name)
            .and_then(|reader| reader.map(EntryReader::new).transpose())
            .and_then(|reader| match reader {
                Some(reader) if reader.entry.id != *id => Err(io::ErrorKind::InvalidData.into()),
                reader => Ok(reader),
            });
        if let Err(error) = &result
            && error.kind() == io::ErrorKind::InvalidData
        {
            self.set_aside(id)?;
        }
        result
    }

    pub fn read_thumbnail(&self, id: &EntryId) -> io::Result<Option<Vec<u8>>> {
        let name = self.build_thumbnail_name(id);
        Ok(self.disk.read(&name, u64::MAX)?.map(|file| file.bytes))
    }

    pub fn move_to_top(&self, id: &EntryId) -> io::Result<()> {
        let _adoption_guard = lock(&self.adoption_lock);
        let _guard = lock(&self.index_lock);
        let mut index = self.load_index()?;
        let time_ms = index.compute_next_time();
        let Some(position) = index.entries.iter().position(|entry| entry.id == *id) else {
            return Ok(());
        };
        let mut entry = index.entries.remove(position);
        entry.time_ms = time_ms;
        index.entries.insert(0, entry);
        self.write_index(&index)
    }

    pub fn remove(&self, id: &EntryId) -> io::Result<()> {
        let _adoption_guard = lock(&self.adoption_lock);
        let _guard = lock(&self.index_lock);
        let mut index = self.load_index()?;
        self.remove_files(id)?;
        let entry_count = index.entries.len();
        index.entries.retain(|entry| entry.id != *id);
        if index.entries.len() == entry_count {
            return Ok(());
        }
        self.write_index(&index)
    }

    pub fn clear(&self) -> io::Result<()> {
        let _adoption_guard = lock(&self.adoption_lock);
        let _guard = lock(&self.index_lock);
        self.clear_count.fetch_add(1, Ordering::SeqCst);
        let listing = self.disk.list(self.folder)?;
        let mut result = Ok(());
        for file_name in listing.readable_names.iter().chain(&listing.other_names) {
            if let Some((id, _)) = parse_file_name(file_name) {
                result = result.and(self.remove_files(&id));
            }
        }
        result
            .and(self.disk.remove_unreadable_files(self.folder))
            .and(self.disk.remove(&self.build_index_name()))
            .and(self.write_index(&Index::default()))
    }

    pub fn prepare(&self) -> io::Result<()> {
        self.disk.remove_staging_files(self.folder)?;
        if self.disk.is_encrypted() {
            self.adopt(&EntryStorage::new(
                self.disk.to_plain(),
                self.folder,
                self.limits(),
            ))?;
        }
        Ok(())
    }

    pub fn adopt(&self, source: &EntryStorage) -> io::Result<()> {
        let _adoption_guard = lock(&self.adoption_lock);
        let mut result = Ok(());
        for entry in source.list()?.into_iter().rev() {
            let entry_result = self
                .copy_from(source, &entry)
                .and_then(|()| source.remove(&entry.id));
            match entry_result {
                Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                    report(source.set_aside(&entry.id));
                }
                entry_result => result = result.and(entry_result),
            }
        }
        let _index_guard = lock(&source.index_lock);
        if source.load_index()?.entries.is_empty() {
            source.disk.remove(&source.build_index_name())?;
        }
        result
    }

    fn copy_from(&self, source: &EntryStorage, entry: &Entry) -> io::Result<()> {
        let Some(reader) = source.open_entry(&entry.id)? else {
            return Ok(());
        };
        let mut writer = EntryWriter::new(
            self,
            entry.id.clone(),
            entry.time_ms,
            self.clear_count(),
            u64::MAX,
        )?;
        for content in &reader.contents {
            let mut stream = reader.reader.stream(&content.segment)?;
            writer.begin_content()?;
            while let Some(chunk) = stream.next_chunk()? {
                writer.write(chunk)?;
            }
            writer.finish_content(&content.mime_types)?;
        }
        let png = match source.read_thumbnail(&entry.id) {
            Err(error) if error.kind() == io::ErrorKind::InvalidData => None,
            png => png?,
        };
        let description = Description {
            preview: entry.preview.clone(),
            thumbnail: Thumbnail {
                image_size: entry.image_size,
                png,
            },
        };
        match writer.seal(&entry.mime_types, description)? {
            Some(pending_entry) => self.insert(pending_entry).map(drop),
            None => Ok(()),
        }
    }

    fn load_index(&self) -> io::Result<Index> {
        let stored_index = match self.disk.read(&self.build_index_name(), u64::MAX) {
            Err(error) if error.kind() == io::ErrorKind::InvalidData => None,
            result => result?.and_then(|file| Index::parse(&file.bytes)),
        };
        let mut index = stored_index.unwrap_or_default();

        let mut entry_ids = HashSet::new();
        let mut thumbnail_ids = HashSet::new();
        for file_name in self.disk.list(self.folder)?.readable_names {
            match parse_file_name(&file_name) {
                Some((id, FileKind::Entry)) => entry_ids.insert(id),
                Some((id, FileKind::Thumbnail)) => thumbnail_ids.insert(id),
                None => false,
            };
        }
        let indexed_count = index.entries.len();
        index.entries.retain(|entry| entry_ids.contains(&entry.id));
        let mut has_changed = index.entries.len() != indexed_count;
        for entry in &index.entries {
            entry_ids.remove(&entry.id);
            thumbnail_ids.remove(&entry.id);
        }
        for id in entry_ids {
            match self.open_entry(&id) {
                Ok(Some(reader)) => {
                    thumbnail_ids.remove(&id);
                    for unused_id in index.add(reader.entry) {
                        report(self.remove_files(&unused_id));
                    }
                    has_changed = true;
                }
                Ok(None) => {}
                Err(error) => {
                    if error.kind() != io::ErrorKind::InvalidData {
                        thumbnail_ids.remove(&id);
                    }
                    report::<()>(Err(error));
                }
            }
        }
        for id in thumbnail_ids {
            if !self.disk.has_unconverted_copy(&self.build_name(&id))? {
                report(self.disk.remove(&self.build_thumbnail_name(&id)));
            }
        }
        if has_changed {
            report(self.write_index(&index));
        }
        Ok(index)
    }

    fn write_index(&self, index: &Index) -> io::Result<()> {
        self.disk
            .write(&self.build_index_name(), &index.serialize(), &NO_SOURCE)
    }

    fn remove_files(&self, id: &EntryId) -> io::Result<()> {
        self.disk.remove(&self.build_name(id))?;
        self.disk.remove(&self.build_thumbnail_name(id))
    }

    pub(super) fn build_digester(&self) -> HmacReset<Sha256> {
        HmacReset::new_from_slice(&self.digest_key).expect("HMAC takes a key of any length")
    }

    fn build_index_name(&self) -> String {
        format!("{}/{INDEX_FILE_NAME}", self.folder)
    }

    pub(super) fn build_name(&self, id: &EntryId) -> String {
        format!("{}/{id}", self.folder)
    }

    fn build_thumbnail_name(&self, id: &EntryId) -> String {
        format!("{}/{id}{THUMBNAIL_SUFFIX}", self.folder)
    }
}

#[cfg(test)]
pub mod tests {
    use super::super::entryfile::PREVIEW_CHARACTERS;
    use super::*;
    use crate::platform::security::filecipher::FileCipher;
    use crate::platform::security::keysource::Key;
    use crate::services::files::encryption::fakes::ScratchFolder;
    use gtk4::gdk_pixbuf::{Colorspace, Pixbuf};
    use std::sync::Arc;

    pub const ROOMY_LIMITS: Limits = Limits {
        entry_count: 100,
        total_bytes: 1 << 30,
        entry_bytes: 1 << 26,
    };

    pub fn build_disk(scratch: &ScratchFolder) -> Disk {
        let cipher = FileCipher::new(Key::from_secret(&[1; 32]).unwrap());
        Disk::new(scratch.folders(), Some(cipher), Arc::default())
    }

    pub fn build_storage(scratch: &ScratchFolder, limits: Limits) -> EntryStorage {
        EntryStorage::new(build_disk(scratch), FOLDER, limits)
    }

    pub fn lock_index(storage: &EntryStorage) -> MutexGuard<'_, ()> {
        lock(&storage.index_lock)
    }

    pub fn build_png(width: i32, height: i32) -> Vec<u8> {
        let pixbuf = Pixbuf::new(Colorspace::Rgb, false, 8, width, height).unwrap();
        pixbuf.fill(0x3366_99ff);
        pixbuf.save_to_bufferv("png", &[]).unwrap()
    }

    fn write_entry(storage: &EntryStorage, contents: &[(&str, &[u8])]) -> Option<PendingEntry> {
        let mut writer = storage.create_entry(storage.clear_count()).unwrap();
        for (name, bytes) in contents {
            writer.begin_content().unwrap();
            writer.write(bytes).unwrap();
            writer.finish_content(&[(*name).to_owned()]).unwrap();
        }
        let mime_types: Vec<String> = contents.iter().map(|(name, _)| name.to_string()).collect();
        writer.finish(&mime_types).unwrap()
    }

    fn add(storage: &EntryStorage, contents: &[(&str, &[u8])]) -> EntryId {
        let pending_entry = write_entry(storage, contents).unwrap();
        let id = pending_entry.entry.id.clone();
        storage.insert(pending_entry).unwrap();
        wait_for_next_millisecond();
        id
    }

    fn wait_for_next_millisecond() {
        let clock = Index::default();
        let time_ms = clock.compute_next_time();
        while clock.compute_next_time() == time_ms {
            std::hint::spin_loop();
        }
    }

    fn add_text(storage: &EntryStorage, text: &str) -> EntryId {
        add(storage, &[("text/plain", text.as_bytes())])
    }

    fn list_previews(storage: &EntryStorage) -> Vec<String> {
        let entries = storage.list().unwrap();
        entries.into_iter().map(|entry| entry.preview).collect()
    }

    pub fn read(storage: &EntryStorage, id: &EntryId, mime_type: &str) -> Option<Vec<u8>> {
        let reader = storage.open_entry(id).unwrap()?;
        let mut stream = reader.stream(mime_type).unwrap()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next_chunk().unwrap() {
            bytes.extend_from_slice(chunk);
        }
        Some(bytes)
    }

    fn name_file(id: &EntryId, suffix: &str) -> String {
        format!("{FOLDER}/{id}{suffix}.enc")
    }

    #[test]
    fn every_type_is_kept_and_equal_bytes_are_stored_once() {
        let scratch = ScratchFolder::new("clipboard-types");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let text = "a secret sentence ".repeat(10_000);
        let contents: [(&str, &[u8]); 5] = [
            ("text/html", b"<b>a secret sentence</b>"),
            ("UTF8_STRING", text.as_bytes()),
            ("text/plain", text.as_bytes()),
            ("STRING", text.as_bytes()),
            ("TEXT", b""),
        ];
        let id = add(&storage, &contents);
        for (name, bytes) in &contents[..4] {
            assert_eq!(read(&storage, &id, name).as_deref(), Some(*bytes), "{name}");
        }
        assert_eq!(read(&storage, &id, "TEXT"), None);
        let [entry] = storage.list().unwrap().try_into().unwrap();
        assert_eq!(
            entry.mime_types,
            ["text/html", "UTF8_STRING", "text/plain", "STRING"]
        );
        assert_eq!(entry.size_bytes as usize, text.len() + contents[0].1.len());
        assert_eq!(entry.preview, format!("{}…", &text[..PREVIEW_CHARACTERS]));
        let file_bytes = scratch.read(&name_file(&id, "")).len();
        assert!(file_bytes < text.len() + 2000, "{file_bytes}");
        assert!(!scratch.contains_text("secret"));
        assert!(!scratch.contains_text("text/html"));
    }

    #[test]
    fn discarded_content_leaves_room_and_no_trace() {
        let scratch = ScratchFolder::new("clipboard-discarded");
        let limits = Limits {
            entry_bytes: 10,
            ..ROOMY_LIMITS
        };
        let storage = build_storage(&scratch, limits);
        let mut writer = storage.create_entry(storage.clear_count()).unwrap();
        writer.begin_content().unwrap();
        writer.write(b"12345678").unwrap();
        assert!(writer.has_room_for(2) && !writer.has_room_for(3));
        writer.discard_content().unwrap();
        writer.begin_content().unwrap();
        writer.write(b"1234567890").unwrap();
        writer.finish_content(&["text/plain".to_owned()]).unwrap();
        let mime_types = ["image/png", "text/plain"].map(str::to_owned);
        let pending_entry = writer.finish(&mime_types).unwrap().unwrap();
        let id = pending_entry.entry.id.clone();
        storage.insert(pending_entry).unwrap();
        let reader = storage.open_entry(&id).unwrap().unwrap();
        assert_eq!(reader.entry.mime_types, ["text/plain"]);
        assert_eq!(reader.entry.size_bytes, 10);
    }

    #[test]
    fn an_empty_copy_is_not_an_entry() {
        let scratch = ScratchFolder::new("clipboard-empty");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        assert!(write_entry(&storage, &[("text/plain", b"")]).is_none());
        assert!(write_entry(&storage, &[]).is_none());
        assert!(scratch.list_files().is_empty());
    }

    #[test]
    fn an_equal_copy_moves_to_the_top_instead_of_adding_an_entry() {
        let scratch = ScratchFolder::new("clipboard-equal");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        add_text(&storage, "one");
        let second_id = add_text(&storage, "two");
        let rich_contents: [(&str, &[u8]); 2] = [("text/plain", b"one"), ("text/html", b"<i>one")];
        let rich_id = add(&storage, &rich_contents);
        assert_eq!(list_previews(&storage), ["one", "two"]);
        let html = read(&storage, &rich_id, "text/html");
        assert_eq!(html.as_deref(), Some(&b"<i>one"[..]));
        storage.move_to_top(&second_id).unwrap();
        assert_eq!(list_previews(&storage), ["two", "one"]);
        assert_eq!(scratch.list_files().len(), 3);
    }

    #[test]
    fn the_oldest_entries_leave_once_a_limit_is_exceeded() {
        let scratch = ScratchFolder::new("clipboard-count");
        let limits = Limits {
            entry_count: 2,
            ..ROOMY_LIMITS
        };
        let storage = build_storage(&scratch, limits);
        for text in ["one", "two", "three"] {
            add_text(&storage, text);
        }
        assert_eq!(list_previews(&storage), ["three", "two"]);
        assert_eq!(scratch.list_files().len(), 3);

        let scratch = ScratchFolder::new("clipboard-bytes");
        let limits = Limits {
            total_bytes: 2500,
            ..ROOMY_LIMITS
        };
        let storage = build_storage(&scratch, limits);
        for letter in ["a", "b", "c"] {
            add_text(&storage, &letter.repeat(1000));
        }
        assert_eq!(
            list_previews(&storage),
            ["c", "b"].map(|letter| letter.repeat(100) + "…")
        );
        assert_eq!(scratch.list_files().len(), 3);
        add_text(&storage, &"d".repeat(3000));
        assert_eq!(
            list_previews(&storage),
            ["d", "c", "b"].map(|letter| letter.repeat(100) + "…"),
            "a newest entry above the limit leaves the others their room"
        );
        storage.move_to_top(&storage.list().unwrap()[2].id).unwrap();
        assert_eq!(storage.list().unwrap().len(), 3);
        storage.evict().unwrap();
        assert_eq!(
            list_previews(&storage),
            ["b", "c"].map(|letter| letter.repeat(100) + "…")
        );
    }

    #[test]
    fn an_entry_above_the_size_limit_takes_no_place_from_those_that_fit() {
        let scratch = ScratchFolder::new("clipboard-oversized");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        add_text(&storage, "older");
        add_text(&storage, &"x".repeat(3000));
        add_text(&storage, "newer");
        storage.set_limits(Limits {
            entry_count: 2,
            total_bytes: 2500,
            ..ROOMY_LIMITS
        });
        storage.evict().unwrap();
        assert_eq!(list_previews(&storage), ["newer", "older"]);
    }

    #[test]
    fn lower_limits_evict_what_is_stored() {
        let scratch = ScratchFolder::new("clipboard-lowered");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        for text in ["one", "two", "three"] {
            add_text(&storage, text);
        }
        storage.evict().unwrap();
        assert_eq!(list_previews(&storage), ["three", "two", "one"]);
        storage.set_limits(Limits {
            entry_count: 2,
            ..ROOMY_LIMITS
        });
        storage.evict().unwrap();
        assert_eq!(list_previews(&storage), ["three", "two"]);
        assert_eq!(scratch.list_files().len(), 3);
        storage.set_limits(Limits {
            total_bytes: 1,
            ..ROOMY_LIMITS
        });
        storage.evict().unwrap();
        assert_eq!(
            list_previews(&storage),
            ["three"],
            "the newest entry always stays"
        );
    }

    #[test]
    fn an_image_gets_a_thumbnail_that_leaves_with_it() {
        let scratch = ScratchFolder::new("clipboard-image");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let png = build_png(1440, 900);
        let id = add(&storage, &[("text/html", b"<img>"), ("image/png", &png)]);
        let [entry] = storage.list().unwrap().try_into().unwrap();
        assert!(entry.has_thumbnail);
        assert_eq!(entry.image_size, Some((1440, 900)));
        let thumbnail = storage.read_thumbnail(&id).unwrap().unwrap();
        assert_eq!(entry.size_bytes as usize, 5 + png.len() + thumbnail.len());
        assert_eq!(&thumbnail[16..24], [0, 0, 1, 192, 0, 0, 1, 24]);
        assert!(!scratch.contains_text("IHDR"));
        let scratch_folder = scratch.path("runtime").join(SCRATCH_FOLDER);
        assert_eq!(std::fs::read_dir(scratch_folder).unwrap().count(), 0);
        storage.remove(&id).unwrap();
        assert_eq!(scratch.list_files(), ["cache/clipboard/index.json.enc"]);
    }

    #[test]
    fn a_rotated_photo_is_measured_as_it_is_shown() {
        let scratch = ScratchFolder::new("clipboard-rotated");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let pixbuf = Pixbuf::new(Colorspace::Rgb, false, 8, 20, 10).unwrap();
        pixbuf.fill(0);
        let mut jpeg = pixbuf.save_to_bufferv("jpeg", &[]).unwrap();
        let quarter_turn = b"\xff\xe1\0\x22Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        jpeg.splice(2..2, quarter_turn.iter().copied());
        add(&storage, &[("image/jpeg", &jpeg)]);
        assert_eq!(storage.list().unwrap()[0].image_size, Some((10, 20)));
    }

    #[test]
    fn an_image_whose_thumbnail_cannot_be_written_is_stored() {
        let scratch = ScratchFolder::new("clipboard-unwritable");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let png = build_png(30, 20);
        let pending_entry = write_entry(&storage, &[("image/png", &png)]).unwrap();
        let id = pending_entry.entry.id.clone();
        std::fs::create_dir(scratch.path(&name_file(&id, ".thumbnail"))).unwrap();
        storage.insert(pending_entry).unwrap();
        assert_eq!(read(&storage, &id, "image/png").unwrap(), png);
    }

    #[test]
    fn an_entry_with_a_damaged_thumbnail_is_adopted_without_it() {
        let scratch = ScratchFolder::new("clipboard-adopted");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let held_storage = EntryStorage::new(build_disk(&scratch), "cache/held", ROOMY_LIMITS);
        let png = build_png(30, 20);
        let id = add(&held_storage, &[("image/png", &png)]);
        scratch.flip_last_byte(&format!("cache/held/{id}.thumbnail.enc"));
        storage.adopt(&held_storage).unwrap();
        assert_eq!(read(&storage, &id, "image/png").unwrap(), png);
        assert_eq!(storage.read_thumbnail(&id).unwrap(), None);
    }

    #[test]
    fn an_image_too_large_to_decode_keeps_its_size_and_gets_no_thumbnail() {
        let scratch = ScratchFolder::new("clipboard-large-image");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let mut png = build_png(10, 10);
        png[16..24].copy_from_slice(&[0, 0, 0x75, 0x30, 0, 0, 0x75, 0x30]);
        add(&storage, &[("image/png", &png)]);
        add(&storage, &[("image/png", b"not an image")]);
        let sizes: Vec<_> = storage
            .list()
            .unwrap()
            .into_iter()
            .map(|entry| (entry.image_size, entry.has_thumbnail))
            .collect();
        assert_eq!(sizes, [(None, false), (Some((30_000, 30_000)), false)]);
    }

    #[test]
    fn the_list_recovers_from_every_crash_between_two_writes() {
        let scratch = ScratchFolder::new("clipboard-crash");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let first_id = add_text(&storage, "one");
        add_text(&storage, "two");
        let index_path = name_file(&first_id, "").replace(&first_id.to_string(), "index.json");
        let older_index = scratch.read(&index_path);
        add_text(&storage, "three");
        let rebuilt_id = add_text(&storage, "one");

        scratch.write(&index_path, &older_index);
        assert_eq!(list_previews(&storage), ["one", "three", "two"]);
        std::fs::remove_file(scratch.path(&index_path)).unwrap();
        assert_eq!(list_previews(&storage), ["one", "three", "two"]);
        scratch.flip_last_byte(&index_path);
        assert_eq!(list_previews(&storage), ["one", "three", "two"]);

        std::fs::remove_file(scratch.path(&name_file(&rebuilt_id, ""))).unwrap();
        let orphan_id = EntryId::generate().unwrap();
        for id in [&rebuilt_id, &orphan_id] {
            let name = format!("{FOLDER}/{id}{THUMBNAIL_SUFFIX}");
            build_disk(&scratch)
                .write(&name, b"png", &NO_SOURCE)
                .unwrap();
        }
        let unfinished_name = format!("{}.tmp", name_file(&orphan_id, ""));
        scratch.write(&unfinished_name, b"half");
        build_storage(&scratch, ROOMY_LIMITS).prepare().unwrap();
        assert_eq!(list_previews(&storage), ["three", "two"]);
        let mut file_names = scratch.list_files();
        file_names.retain(|name| !name.ends_with(".unreadable"));
        assert_eq!(file_names.len(), 3, "{file_names:?}");
    }

    #[test]
    fn an_unindexed_copy_of_an_entry_does_not_become_a_second_one() {
        let scratch = ScratchFolder::new("clipboard-unindexed");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        add_text(&storage, "one");
        let pending_entry = write_entry(&storage, &[("text/plain", b"one")]).unwrap();
        pending_entry.file.publish().unwrap();
        let entries = storage.list().unwrap();
        assert_eq!(entries.len(), 1);
        let file_names = scratch.list_files();
        assert_eq!(file_names.len(), 2);
        assert!(file_names.contains(&name_file(&entries[0].id, "")));
    }

    #[test]
    fn a_damaged_or_swapped_entry_is_set_aside_and_the_others_stay() {
        let scratch = ScratchFolder::new("clipboard-swapped");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let ids = ["one", "two", "three"].map(|text| add_text(&storage, text));
        let other_bytes = scratch.read(&name_file(&ids[1], ""));
        scratch.write(&name_file(&ids[0], ""), &other_bytes);
        let error = storage.open_entry(&ids[0]).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(storage.open_entry(&ids[0]).unwrap().is_none());
        assert_eq!(list_previews(&storage), ["three", "two"]);
        let unreadable_name = format!("{}.unreadable", name_file(&ids[0], ""));
        assert!(scratch.list_files().contains(&unreadable_name));
    }

    #[test]
    fn plain_entries_are_encrypted_once_a_key_is_there() {
        let scratch = ScratchFolder::new("clipboard-plain");
        let disk = build_disk(&scratch);
        let plain_storage = EntryStorage::new(disk.to_plain(), FOLDER, ROOMY_LIMITS);
        let png = build_png(20, 10);
        let image_id = add(&plain_storage, &[("image/png", &png), ("image/x-a", &png)]);
        add_text(&plain_storage, "shared");
        let last_id = add_text(&plain_storage, "recent");
        let plain_entries = plain_storage.list().unwrap();
        assert!(scratch.contains_text("shared"));

        let storage = EntryStorage::new(disk, FOLDER, ROOMY_LIMITS);
        storage.prepare().unwrap();
        let without_digest = |entries: Vec<Entry>| -> Vec<Entry> {
            let clear = |entry| Entry {
                digest: ContentDigest::default(),
                ..entry
            };
            entries.into_iter().map(clear).collect()
        };
        assert_eq!(
            without_digest(storage.list().unwrap()),
            without_digest(plain_entries)
        );
        assert!(!scratch.contains_text("shared"));
        assert!(
            scratch
                .list_files()
                .iter()
                .all(|name| name.ends_with(".enc"))
        );
        for name in ["image/png", "image/x-a"] {
            assert_eq!(read(&storage, &image_id, name).as_ref(), Some(&png));
        }
        assert!(storage.read_thumbnail(&image_id).unwrap().is_some());
        let entries = storage.list().unwrap();
        storage.disk.remove(&storage.build_index_name()).unwrap();
        assert_eq!(storage.list().unwrap(), entries);
        let recent_text = read(&storage, &last_id, "text/plain");
        assert_eq!(recent_text.as_deref(), Some(&b"recent"[..]));
        add_text(&storage, "shared");
        assert_eq!(list_previews(&storage), ["shared", "recent", ""]);
    }

    #[test]
    fn an_index_that_cannot_be_written_does_not_hide_or_lock_the_entries() {
        let scratch = ScratchFolder::new("clipboard-unwritable-index");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let id = add_text(&storage, "one");
        let index_path = format!("{}.enc", storage.build_index_name());
        std::fs::remove_file(scratch.path(&index_path)).unwrap();
        std::fs::create_dir(scratch.path(&format!("{index_path}.tmp"))).unwrap();
        assert_eq!(list_previews(&storage), ["one"]);
        assert!(storage.remove(&id).is_err());
        assert!(storage.list().unwrap().is_empty());
    }

    #[test]
    fn a_plain_entry_with_damaged_content_is_set_aside() {
        let scratch = ScratchFolder::new("clipboard-damaged-content");
        let disk = build_disk(&scratch);
        let plain_storage = EntryStorage::new(disk.to_plain(), FOLDER, ROOMY_LIMITS);
        let id = add_text(&plain_storage, "short");
        let path = format!("{FOLDER}/{id}");
        let text = String::from_utf8(scratch.read(&path)).unwrap();
        let damaged_text = text.replace("\"length\":5", "\"length\":9999999");
        assert_ne!(text, damaged_text);
        scratch.write(&path, damaged_text.as_bytes());

        let storage = EntryStorage::new(disk, FOLDER, ROOMY_LIMITS);
        storage.adopt(&plain_storage).unwrap();
        assert!(storage.list().unwrap().is_empty());
        assert!(plain_storage.list().unwrap().is_empty());
        assert_eq!(scratch.list_files(), [format!("{path}.unreadable")]);
    }

    #[test]
    fn a_thumbnail_waiting_for_encryption_is_no_orphan() {
        let scratch = ScratchFolder::new("clipboard-waiting-thumbnail");
        let disk = build_disk(&scratch);
        let plain_storage = EntryStorage::new(disk.to_plain(), FOLDER, ROOMY_LIMITS);
        let id = add(&plain_storage, &[("image/png", &build_png(20, 10))]);
        let storage = EntryStorage::new(disk, FOLDER, ROOMY_LIMITS);
        let thumbnail_name = storage.build_thumbnail_name(&id);
        storage
            .disk
            .write(&thumbnail_name, b"png", &NO_SOURCE)
            .unwrap();
        assert!(storage.list().unwrap().is_empty());
        assert!(plain_storage.read_thumbnail(&id).unwrap().is_some());
        storage.prepare().unwrap();
        assert!(storage.read_thumbnail(&id).unwrap().is_some());

        plain_storage
            .disk
            .write(&thumbnail_name, b"png", &NO_SOURCE)
            .unwrap();
        storage.prepare().unwrap();
        assert!(!scratch.path(&thumbnail_name).exists());
        assert!(storage.read_thumbnail(&id).unwrap().is_some());
        storage.set_aside(&id).unwrap();
        assert!(storage.list().unwrap().is_empty());
        assert!(storage.read_thumbnail(&id).unwrap().is_none());
    }

    #[test]
    fn a_copy_lost_from_the_index_stays_on_top_after_the_clock_went_back() {
        let scratch = ScratchFolder::new("clipboard-clock");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        add_text(&storage, "one");
        let mut index = storage.load_index().unwrap();
        index.entries[0].time_ms += 3_600_000;
        storage.write_index(&index).unwrap();
        let pending_entry = write_entry(&storage, &[("text/plain", b"two")]).unwrap();
        pending_entry.file.publish().unwrap();
        assert_eq!(list_previews(&storage), ["two", "one"]);
    }

    #[test]
    fn a_copy_begun_before_the_history_was_cleared_stays_out() {
        let scratch = ScratchFolder::new("clipboard-cleared-copy");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let pending_entry = write_entry(&storage, &[("text/plain", b"one")]).unwrap();
        storage.clear().unwrap();
        assert!(!storage.insert(pending_entry).unwrap());
        assert!(storage.list().unwrap().is_empty());
        assert_eq!(scratch.list_files(), ["cache/clipboard/index.json.enc"]);
    }

    #[test]
    fn the_permission_to_insert_is_asked_for_while_the_index_is_locked() {
        let scratch = ScratchFolder::new("clipboard-permission");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        for is_permitted in [false, true] {
            let pending_entry = write_entry(&storage, &[("text/plain", b"one")]).unwrap();
            let ask_permission = || {
                assert!(storage.index_lock.try_lock().is_err());
                is_permitted
            };
            let is_stored = storage.insert_if(pending_entry, ask_permission).unwrap();
            assert_eq!(is_stored, is_permitted);
            assert_eq!(storage.list().unwrap().len(), usize::from(is_permitted));
        }
    }

    #[test]
    fn an_appended_copy_that_reads_back_differently_is_refused() {
        let scratch = ScratchFolder::new("clipboard-mismatch");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let mut pending_entry = write_entry(&storage, &[("text/plain", b"one")]).unwrap();
        pending_entry.entry.digest = [0; 32];
        let error = storage.append(pending_entry, || true).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(scratch.list_files().is_empty());
    }

    #[test]
    fn an_appended_copy_replaces_an_equal_one_that_is_damaged() {
        let scratch = ScratchFolder::new("clipboard-damaged-duplicate");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let id = add_text(&storage, "one");
        let append = || {
            let pending_entry = write_entry(&storage, &[("text/plain", b"one")]).unwrap();
            assert_eq!(
                storage.append(pending_entry, || true).unwrap(),
                AppendResult::Stored
            );
            storage.list().unwrap()[0].id.clone()
        };
        assert_eq!(append(), id);
        let name = name_file(&id, "");
        let mut bytes = scratch.read(&name);
        bytes[60] ^= 1;
        scratch.write(&name, &bytes);
        assert_ne!(append(), id);
        assert_eq!(list_previews(&storage), ["one"]);
        assert!(scratch.list_files().contains(&format!("{name}.unreadable")));
    }

    #[test]
    fn a_copy_that_took_longer_stays_below_the_one_made_after_it() {
        let scratch = ScratchFolder::new("clipboard-slow-copy");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let write_slow_entry = |text: &[u8]| {
            let pending_entry = write_entry(&storage, &[("text/plain", text)]).unwrap();
            wait_for_next_millisecond();
            pending_entry
        };
        let (equal_entry, slow_entry) = (write_slow_entry(b"new"), write_slow_entry(b"slow"));
        let id = add_text(&storage, "new");
        storage.insert(equal_entry).unwrap();
        storage.insert(slow_entry).unwrap();
        assert_eq!(list_previews(&storage), ["new", "slow"]);
        assert_eq!(storage.list().unwrap()[0].id, id);
    }

    #[test]
    fn one_entry_that_cannot_be_moved_does_not_stop_the_others() {
        let scratch = ScratchFolder::new("clipboard-unmovable");
        let disk = build_disk(&scratch);
        let plain_storage = EntryStorage::new(disk.to_plain(), FOLDER, ROOMY_LIMITS);
        let blocked_id = add_text(&plain_storage, "blocked");
        add_text(&plain_storage, "free");
        let staging_path = format!("{}.tmp", name_file(&blocked_id, ""));
        std::fs::create_dir(scratch.path(&staging_path)).unwrap();
        let storage = EntryStorage::new(disk, FOLDER, ROOMY_LIMITS);
        assert!(storage.adopt(&plain_storage).is_err());
        assert_eq!(list_previews(&storage), ["free"]);
        assert_eq!(list_previews(&plain_storage), ["blocked"]);

        storage.clear().unwrap();
        assert!(plain_storage.list().unwrap().is_empty());
    }

    #[test]
    fn a_preview_is_one_line_and_marks_what_it_leaves_out() {
        let scratch = ScratchFolder::new("clipboard-preview");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        add_text(&storage, "  fn main() {\n\t\tprintln!();\n}\n");
        add_text(&storage, &"x".repeat(PREVIEW_CHARACTERS));
        add_text(&storage, &"y ".repeat(PREVIEW_CHARACTERS));
        let half = PREVIEW_CHARACTERS / 2;
        let previews = [
            format!("{}…", "y ".repeat(half)),
            "x".repeat(PREVIEW_CHARACTERS),
            "fn main() { println!(); }".to_owned(),
        ];
        assert_eq!(list_previews(&storage), previews);
    }

    #[test]
    fn clearing_leaves_no_entry_behind() {
        let scratch = ScratchFolder::new("clipboard-clear");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        add_text(&storage, "one");
        let damaged_id = add(&storage, &[("image/png", &build_png(5, 5))]);
        storage.set_aside(&damaged_id).unwrap();
        let plain_storage = EntryStorage::new(storage.disk.to_plain(), FOLDER, ROOMY_LIMITS);
        let plain_id = add_text(&plain_storage, "plain");
        plain_storage.set_aside(&plain_id).unwrap();
        scratch.write("cache/log.txt.unreadable", b"of another service");
        storage.clear().unwrap();
        assert!(storage.list().unwrap().is_empty());
        assert_eq!(
            scratch.list_files(),
            ["cache/clipboard/index.json.enc", "cache/log.txt.unreadable"]
        );
    }
}
