use gtk4::glib;
use std::fs::{DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::segments::{SegmentReader, SegmentWriter};
use crate::core::paths;
use crate::platform::security::filecipher::{
    FileCipher, HEADER_BYTES, NO_SOURCE, OVERHEAD_BYTES, OpenedFile, SourceDigest,
};
use crate::platform::security::keysource::{KEY_BYTES, KeyLookup, KeySource};

pub(super) const SEALED_SUFFIX: &str = ".enc";
const UNREADABLE_SUFFIX: &str = ".unreadable";
pub(super) const STAGING_SUFFIX: &str = ".tmp";

#[derive(Clone)]
pub struct Folders {
    pub state: PathBuf,
    pub cache: PathBuf,
    pub runtime: PathBuf,
}

impl Folders {
    pub fn for_shell() -> Self {
        Folders {
            state: paths::state(),
            cache: paths::cache(),
            runtime: paths::runtime(),
        }
    }

    pub(super) fn resolve(&self, name: &str) -> PathBuf {
        let (root, rest) = name.split_once('/').unwrap_or((name, ""));
        match root {
            "cache" => self.cache.join(rest),
            _ => self.state.join(rest),
        }
    }

    pub(super) fn resolve_sealed(&self, name: &str) -> PathBuf {
        with_suffix(&self.resolve(name), SEALED_SUFFIX)
    }

    pub(super) fn list(&self, folder: &str) -> io::Result<Vec<String>> {
        let entries = match std::fs::read_dir(self.resolve(folder)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            result => result?,
        };
        let mut file_names = Vec::new();
        for entry in entries {
            file_names.extend(entry?.file_name().into_string().ok());
        }
        Ok(file_names)
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Listing {
    pub readable_names: Vec<String>,
    pub other_names: Vec<String>,
}

#[derive(Clone)]
pub enum Job {
    Write { name: String, bytes: glib::Bytes },
    Remove { name: String },
}

#[derive(PartialEq)]
pub struct QueuedWrite {
    pub name: String,
    pub bytes: glib::Bytes,
}

impl Job {
    pub(super) fn to_queued_write(&self) -> Option<QueuedWrite> {
        match self {
            Job::Write { name, bytes } => Some(QueuedWrite {
                name: name.clone(),
                bytes: bytes.clone(),
            }),
            Job::Remove { .. } => None,
        }
    }

    pub(super) fn name(&self) -> &str {
        match self {
            Job::Write { name, .. } | Job::Remove { name } => name,
        }
    }
}

#[derive(Clone)]
pub struct Disk {
    folders: Folders,
    cipher: Option<Arc<FileCipher>>,
    has_set_aside: Arc<AtomicBool>,
}

impl Disk {
    pub fn new(
        folders: Folders,
        cipher: Option<FileCipher>,
        has_set_aside: Arc<AtomicBool>,
    ) -> Self {
        Disk {
            folders,
            cipher: cipher.map(Arc::new),
            has_set_aside,
        }
    }

    pub fn to_plain(&self) -> Self {
        Disk {
            cipher: None,
            ..self.clone()
        }
    }

    pub fn is_encrypted(&self) -> bool {
        self.cipher.is_some()
    }

    pub(super) fn run(&self, job: &Job) -> io::Result<()> {
        match job {
            Job::Write { name, bytes } => self.write(name, bytes, &NO_SOURCE),
            Job::Remove { name } => self.remove(name),
        }
    }

    pub fn read(&self, name: &str, max_bytes: u64) -> io::Result<Option<OpenedFile>> {
        let Some(cipher) = &self.cipher else {
            let bytes = read_limited(&self.folders.resolve(name), max_bytes)?;
            return Ok(bytes.map(|bytes| OpenedFile {
                bytes,
                source_digest: NO_SOURCE,
            }));
        };
        let path = self.folders.resolve_sealed(name);
        let Some(sealed_bytes) = read_limited(&path, max_bytes.saturating_add(OVERHEAD_BYTES))?
        else {
            return Ok(None);
        };
        if let Some(file) = cipher.open(name, &sealed_bytes) {
            return Ok(Some(file));
        }
        let unreadable_path = self.set_aside(&path)?;
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "not encrypted with the key in use, kept as {}",
                unreadable_path.display()
            ),
        ))
    }

    pub fn derive_key(&self, purpose: &str) -> [u8; KEY_BYTES] {
        self.cipher
            .as_ref()
            .map_or([0; KEY_BYTES], |cipher| cipher.derive_key(purpose))
    }

    pub fn has_key_in(&self, source: &dyn KeySource) -> bool {
        let Some(cipher) = &self.cipher else {
            return false;
        };
        match source.look_up() {
            KeyLookup::Unlocked { keys, .. } => keys
                .into_iter()
                .any(|key| cipher.has_sealed(FileCipher::new(key).chunked_header())),
            KeyLookup::Locked => false,
        }
    }

    pub fn sync_parents(&self, folder: &str) -> io::Result<()> {
        let path = self.folders.resolve(folder);
        create_private_folder(&path)?;
        path.ancestors()
            .skip(1)
            .take(2)
            .try_for_each(|parent| File::open(parent)?.sync_all())
    }

    pub fn runtime_folder(&self) -> &Path {
        &self.folders.runtime
    }

    pub fn remove_staging_files(&self, folder: &str) -> io::Result<()> {
        self.remove_matching(folder, |file_name| file_name.ends_with(STAGING_SUFFIX))
    }

    pub fn remove_unreadable_files(&self, folder: &str) -> io::Result<()> {
        self.remove_matching(folder, |file_name| file_name.contains(UNREADABLE_SUFFIX))
    }

    fn remove_matching(&self, folder: &str, is_match: impl Fn(&str) -> bool) -> io::Result<()> {
        let mut result = Ok(());
        for file_name in self.folders.list(folder)? {
            if is_match(&file_name) {
                let path = self.folders.resolve(&format!("{folder}/{file_name}"));
                result = result.and(remove_if_present(&path));
            }
        }
        result
    }

    pub fn remove_folder(&self, folder: &str) -> io::Result<()> {
        remove_folder(&self.folders.resolve(folder))
    }

    pub fn set_aside_damaged(&self, name: &str) -> io::Result<()> {
        self.set_aside(&self.resolve(name)).map(drop)
    }

    pub fn create_segments(&self, name: &str) -> io::Result<SegmentWriter> {
        SegmentWriter::create(self.resolve(name), name, self.cipher.clone())
    }

    pub fn open_segments(&self, name: &str) -> io::Result<Option<SegmentReader>> {
        SegmentReader::open(&self.resolve(name), name, self.cipher.clone())
    }

    fn resolve(&self, name: &str) -> PathBuf {
        match self.cipher {
            Some(_) => self.folders.resolve_sealed(name),
            None => self.folders.resolve(name),
        }
    }

    #[cfg(test)]
    pub(super) fn has_set_aside(&self) -> bool {
        self.has_set_aside.load(Ordering::Relaxed)
    }

    pub(super) fn set_aside_foreign(&self, name: &str) -> io::Result<()> {
        let path = self.folders.resolve_sealed(name);
        let is_foreign = match (&self.cipher, read_header(&path)?) {
            (Some(cipher), Some(header)) => !cipher.has_sealed(&header),
            _ => false,
        };
        if is_foreign {
            self.set_aside(&path)?;
        }
        Ok(())
    }

    fn set_aside(&self, path: &Path) -> io::Result<PathBuf> {
        let unreadable_path = rename_unreadable(path)?;
        self.has_set_aside.store(true, Ordering::Relaxed);
        Ok(unreadable_path)
    }

    pub fn write(&self, name: &str, bytes: &[u8], source_digest: &SourceDigest) -> io::Result<()> {
        let path = self.resolve(name);
        match &self.cipher {
            Some(cipher) => replace_file(&path, &cipher.seal(name, bytes, source_digest)?),
            None => replace_file(&path, bytes),
        }
    }

    pub fn remove(&self, name: &str) -> io::Result<()> {
        if self.is_encrypted() {
            remove_if_present(&self.folders.resolve_sealed(name))?;
        }
        remove_if_present(&self.folders.resolve(name))
    }

    pub fn has_unconverted_copy(&self, name: &str) -> io::Result<bool> {
        Ok(self.is_encrypted() && self.folders.resolve(name).try_exists()?)
    }

    pub fn list(&self, folder: &str) -> io::Result<Listing> {
        let mut listing = Listing::default();
        for file_name in self.folders.list(folder)? {
            let (name, suffix) = match file_name.split_once(SEALED_SUFFIX) {
                Some((name, suffix)) => (name, Some(suffix)),
                None => (file_name.as_str(), None),
            };
            let is_readable = match suffix {
                Some(suffix) => suffix.is_empty() && self.is_encrypted(),
                None => !self.is_encrypted(),
            };
            if is_readable {
                listing.readable_names.push(name.to_owned());
            } else {
                listing.other_names.push(name.to_owned());
            }
        }
        Ok(listing)
    }
}

pub(super) fn read_limited(path: &Path, max_bytes: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(Some(bytes))
}

pub(super) fn read_header(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut header = Vec::new();
    match File::open(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    }
    .take(HEADER_BYTES as u64)
    .read_to_end(&mut header)?;
    Ok(Some(header))
}

fn rename_unreadable(path: &Path) -> io::Result<PathBuf> {
    let first_path = with_suffix(path, UNREADABLE_SUFFIX);
    let free_path = std::iter::once(first_path.clone())
        .chain((2..).map(|number| with_suffix(&first_path, &format!("-{number}"))))
        .find(|candidate| std::fs::symlink_metadata(candidate).is_err())
        .expect("the numbers do not run out");
    std::fs::rename(path, &free_path)?;
    Ok(free_path)
}

pub(super) fn prepare_parent(path: &Path) -> io::Result<&Path> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    create_private_folder(parent)?;
    Ok(parent)
}

pub fn create_private_folder(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

pub fn remove_folder(path: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = prepare_parent(path)?;
    let staging_path = with_suffix(path, STAGING_SUFFIX);
    let result = write_synced(&staging_path, bytes)
        .and_then(|()| std::fs::rename(&staging_path, path))
        .and_then(|()| File::open(parent)?.sync_all());
    if result.is_err() {
        let _ = std::fs::remove_file(&staging_path);
    }
    result
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = create_private_file(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

pub fn create_private_file(path: &Path) -> io::Result<File> {
    remove_if_present(path)?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

pub fn remove_if_present(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

pub(super) fn restrict_folder(path: &Path) {
    if path.is_dir() {
        let _ = std::fs::set_permissions(path, Permissions::from_mode(0o700));
    }
}

pub(super) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(suffix);
    path.into()
}
