use gtk4::glib;
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Barrier, Mutex, MutexGuard};

use std::time::{Duration, Instant};

use super::disk::Folders;
use super::migration::FileGroup;
use crate::platform::security::keysource::{KEY_BYTES, Key, KeyLookup, KeySource};

#[derive(Default)]
struct Keyring {
    keys: Vec<[u8; KEY_BYTES]>,
    is_absent: bool,
    is_locked: bool,
    has_locked_collection: bool,
    refuses_keys: bool,
}

#[derive(Default)]
pub struct FakeKeySource {
    keyring: Mutex<Keyring>,
    first_lookups: Option<(Barrier, AtomicUsize)>,
    creation_lock_path: Option<PathBuf>,
}

impl FakeKeySource {
    pub fn new_unlocked() -> Self {
        FakeKeySource::default()
    }

    pub fn new_locked() -> Self {
        let source = FakeKeySource::default();
        source.lock();
        source
    }

    pub fn new_absent() -> Self {
        let source = FakeKeySource::default();
        source.remove_service();
        source
    }

    pub fn with_simultaneous_lookups(thread_count: usize, creation_lock_path: PathBuf) -> Self {
        FakeKeySource {
            first_lookups: Some((Barrier::new(thread_count), AtomicUsize::new(thread_count))),
            creation_lock_path: Some(creation_lock_path),
            ..FakeKeySource::default()
        }
    }

    pub fn lock(&self) {
        let mut keyring = self.lock_keyring();
        (keyring.is_absent, keyring.is_locked) = (false, true);
    }

    pub fn unlock(&self) {
        let mut keyring = self.lock_keyring();
        (keyring.is_absent, keyring.is_locked) = (false, false);
    }

    pub fn remove_service(&self) {
        self.lock_keyring().is_absent = true;
    }

    pub fn set_locked_collection(&self, has_locked_collection: bool) {
        self.lock_keyring().has_locked_collection = has_locked_collection;
    }

    pub fn refuse_keys(&self) {
        self.lock_keyring().refuses_keys = true;
    }

    pub fn keys(&self) -> Vec<[u8; KEY_BYTES]> {
        self.lock_keyring().keys.clone()
    }

    pub fn set_keys(&self, keys: &[[u8; KEY_BYTES]]) {
        self.lock_keyring().keys = keys.to_vec();
    }

    fn lock_keyring(&self) -> MutexGuard<'_, Keyring> {
        self.keyring.lock().unwrap()
    }
}

impl KeySource for FakeKeySource {
    fn is_absent(&self) -> bool {
        self.lock_keyring().is_absent
    }

    fn look_up(&self) -> KeyLookup {
        let lookup = {
            let keyring = self.lock_keyring();
            if keyring.is_locked || keyring.is_absent {
                KeyLookup::Locked
            } else {
                KeyLookup::Unlocked {
                    keys: keyring
                        .keys
                        .iter()
                        .filter_map(|key| Key::from_secret(key))
                        .collect(),
                    has_locked_collection: keyring.has_locked_collection,
                }
            }
        };
        if let Some((barrier, remaining_count)) = &self.first_lookups {
            let is_first = remaining_count
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |count| {
                    count.checked_sub(1)
                })
                .is_ok();
            if is_first {
                barrier.wait();
            }
        }
        lookup
    }

    fn store(&self, key: &Key) -> io::Result<()> {
        if let Some(path) = &self.creation_lock_path {
            let lock_result = File::open(path).unwrap().try_lock();
            assert!(matches!(lock_result, Err(TryLockError::WouldBlock)));
        }
        let mut keyring = self.lock_keyring();
        if keyring.refuses_keys {
            return Err(io::Error::other("refused"));
        }
        keyring.keys.push(*key.as_bytes());
        Ok(())
    }

    fn watch(&self, _on_change: Box<dyn Fn()>) {}
}

static SCRATCH_COUNT: AtomicUsize = AtomicUsize::new(0);

pub struct ScratchFolder {
    root: PathBuf,
}

impl ScratchFolder {
    pub fn new(name: &str) -> Self {
        let index = SCRATCH_COUNT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "proscenio-encryption-{name}-{}-{index}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        ScratchFolder { root }
    }

    pub fn folders(&self) -> Folders {
        Folders {
            state: self.root.join("state"),
            cache: self.root.join("cache"),
            runtime: self.root.join("runtime"),
        }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    pub fn write(&self, name: &str, bytes: &[u8]) {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    pub fn read(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.path(name)).unwrap()
    }

    pub fn flip_last_byte(&self, name: &str) {
        let mut bytes = self.read(name);
        *bytes.last_mut().unwrap() ^= 1;
        self.write(name, &bytes);
    }

    pub fn list_files(&self) -> Vec<String> {
        let mut names = Vec::new();
        collect_files(&self.root, &self.root, &mut names);
        names.retain(|name| !name.starts_with("runtime/"));
        names.sort();
        names
    }

    pub fn contains_text(&self, text: &str) -> bool {
        self.list_files().iter().any(|name| {
            self.read(name)
                .windows(text.len())
                .any(|part| part == text.as_bytes())
        })
    }
}

impl Drop for ScratchFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn collect_files(root: &Path, folder: &Path, names: &mut Vec<String>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_files(root, &path, names);
        } else {
            let name = path.strip_prefix(root).unwrap();
            names.push(name.to_string_lossy().into_owned());
        }
    }
}

pub fn append(stored_bytes: &[u8], recent_bytes: &[u8]) -> Vec<u8> {
    [stored_bytes, recent_bytes].concat()
}

pub fn count_lines(bytes: &[u8]) -> usize {
    bytes.iter().filter(|byte| **byte == b'\n').count()
}

pub fn build_groups() -> Vec<FileGroup> {
    vec![
        FileGroup {
            folder: "state",
            contains: |file_name| file_name == "log.txt",
            merge: Some(append),
        },
        FileGroup {
            folder: "state/notes",
            contains: |file_name| file_name.ends_with(".txt"),
            merge: Some(append),
        },
    ]
}

pub fn run_until(context: &glib::MainContext, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    context
        .with_thread_default(|| {
            while !condition() {
                assert!(Instant::now() < deadline, "the condition was never met");
                context.iteration(false);
                std::thread::yield_now();
            }
        })
        .unwrap();
}
