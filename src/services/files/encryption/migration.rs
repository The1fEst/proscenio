use std::fs::{DirBuilder, File};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use super::disk::{
    Disk, Folders, QueuedWrite, SEALED_SUFFIX, STAGING_SUFFIX, read_header, read_limited,
    remove_if_present, restrict_folder,
};
use crate::platform::security::filecipher::{FileCipher, NO_SOURCE, compute_digest};
use crate::platform::security::keysource::{Key, KeyLookup, KeySource};

const LOCK_NAME: &str = "encryption.lock";
const LEGACY_STAGING_SUFFIX: &str = ".part";

pub type Merge = fn(stored_bytes: &[u8], recent_bytes: &[u8]) -> Vec<u8>;

#[derive(Clone, Copy)]
pub struct FileGroup {
    pub folder: &'static str,
    pub contains: fn(&str) -> bool,
    pub merge: Option<Merge>,
}

pub struct Import {
    pub name: &'static str,
    pub bytes: Vec<u8>,
    pub merge: Merge,
}

pub struct OpenResult {
    pub disk: Disk,
    pub imported_names: Vec<&'static str>,
}

pub fn open(
    source: &dyn KeySource,
    folders: &Folders,
    groups: &[FileGroup],
    imports: &[Import],
    queued_writes: &[QueuedWrite],
    has_set_aside: &Arc<AtomicBool>,
) -> io::Result<Option<OpenResult>> {
    let disk = if source.is_absent() {
        let disk = Disk::new(folders.clone(), None, has_set_aside.clone());
        for write in queued_writes {
            disk.write(&write.name, &write.bytes, &NO_SOURCE)?;
        }
        disk
    } else {
        let sealed_names = list_sealed(folders, groups)?;
        let Some((keys, has_locked_collection)) = obtain_keys(source, folders, &sealed_names)?
        else {
            return Ok(None);
        };
        let Some(cipher) = choose_cipher(keys, has_locked_collection, folders, &sealed_names)?
        else {
            return Ok(None);
        };
        let disk = Disk::new(folders.clone(), Some(cipher), has_set_aside.clone());
        for name in &sealed_names {
            report(name, disk.set_aside_foreign(name));
        }
        for write in queued_writes {
            merge_queued_write(&disk, folders, groups, write)?;
        }
        migrate(&disk, folders, groups);
        disk
    };
    let imported_names = imports
        .iter()
        .filter(|import| {
            let result = write_merged(&disk, import.name, &import.bytes, import.merge);
            report(import.name, result)
        })
        .map(|import| import.name)
        .collect();
    Ok(Some(OpenResult {
        disk,
        imported_names,
    }))
}

fn list_sealed(folders: &Folders, groups: &[FileGroup]) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for group in groups {
        let file_names = folders.list(group.folder)?;
        names.extend(
            file_names
                .iter()
                .filter_map(|file_name| file_name.strip_suffix(SEALED_SUFFIX))
                .filter(|file_name| (group.contains)(file_name))
                .map(|file_name| format!("{}/{file_name}", group.folder)),
        );
    }
    Ok(names)
}

fn obtain_keys(
    source: &dyn KeySource,
    folders: &Folders,
    sealed_names: &[String],
) -> io::Result<Option<(Vec<Key>, bool)>> {
    let look_up = || match source.look_up() {
        KeyLookup::Unlocked {
            keys,
            has_locked_collection,
        } => Some((keys, has_locked_collection)),
        KeyLookup::Locked => None,
    };
    match look_up() {
        Some((keys, _)) if keys.is_empty() => {}
        lookup => return Ok(lookup),
    }
    let _creation_lock = lock_creation(folders)?;
    match look_up() {
        Some((keys, has_locked_collection)) if keys.is_empty() => {
            if has_locked_collection && !sealed_names.is_empty() {
                return Ok(None);
            }
        }
        lookup => return Ok(lookup),
    }
    source.store(&Key::generate()?)?;
    Ok(look_up().filter(|(keys, _)| !keys.is_empty()))
}

fn lock_creation(folders: &Folders) -> io::Result<File> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folders.runtime)?;
    let file = File::create(folders.runtime.join(LOCK_NAME))?;
    file.lock()?;
    Ok(file)
}

fn choose_cipher(
    keys: Vec<Key>,
    has_locked_collection: bool,
    folders: &Folders,
    sealed_names: &[String],
) -> io::Result<Option<FileCipher>> {
    let mut ciphers: Vec<FileCipher> = keys.into_iter().map(FileCipher::new).collect();
    let mut read_error = None;
    for name in sealed_names {
        match read_header(&folders.resolve_sealed(name)) {
            Ok(header) => {
                let header = header.unwrap_or_default();
                let matching_index = ciphers.iter().position(|cipher| cipher.has_sealed(&header));
                if let Some(index) = matching_index {
                    return Ok(Some(ciphers.swap_remove(index)));
                }
            }
            Err(error) => read_error = Some(error),
        }
    }
    if let Some(error) = read_error {
        return Err(error);
    }
    if has_locked_collection && !sealed_names.is_empty() {
        return Ok(None);
    }
    Ok(Some(ciphers.swap_remove(0)))
}

fn merge_queued_write(
    disk: &Disk,
    folders: &Folders,
    groups: &[FileGroup],
    write: &QueuedWrite,
) -> io::Result<()> {
    let (folder, file_name) = write.name.rsplit_once('/').unwrap_or_default();
    let group = groups
        .iter()
        .find(|group| group.folder == folder && (group.contains)(file_name))
        .ok_or(io::ErrorKind::InvalidInput)?;
    let merge = group.merge.ok_or(io::ErrorKind::InvalidInput)?;
    write_merged(disk, &write.name, &write.bytes, merge)?;
    remove_if_present(&folders.resolve(&write.name))
}

fn migrate(disk: &Disk, folders: &Folders, groups: &[FileGroup]) {
    for group in groups {
        let file_names = folders
            .list(group.folder)
            .inspect_err(|error| eprintln!("{}: {error}", group.folder))
            .unwrap_or_default();
        for file_name in file_names {
            let name = format!("{}/{file_name}", group.folder);
            if (group.contains)(&file_name) {
                if let Some(merge) = group.merge {
                    report(&name, migrate_file(disk, folders, &name, merge));
                }
            } else if [STAGING_SUFFIX, LEGACY_STAGING_SUFFIX]
                .iter()
                .filter_map(|suffix| file_name.strip_suffix(suffix))
                .map(|stem| stem.strip_suffix(SEALED_SUFFIX).unwrap_or(stem))
                .any(group.contains)
            {
                report(&name, std::fs::remove_file(folders.resolve(&name)));
            }
        }
        if group.folder.contains('/') {
            restrict_folder(&folders.resolve(group.folder));
        }
    }
}

fn migrate_file(disk: &Disk, folders: &Folders, name: &str, merge: Merge) -> io::Result<()> {
    let path = folders.resolve(name);
    let Some(bytes) = read_limited(&path, u64::MAX)? else {
        return Ok(());
    };
    write_merged(disk, name, &bytes, merge)?;
    std::fs::remove_file(path)
}

fn write_merged(disk: &Disk, name: &str, recent_bytes: &[u8], merge: Merge) -> io::Result<()> {
    let source_digest = match disk.is_encrypted() {
        true => compute_digest(recent_bytes),
        false => NO_SOURCE,
    };
    let stored_file = match disk.read(name, u64::MAX) {
        Err(error) if error.kind() == io::ErrorKind::InvalidData => None,
        result => result?,
    };
    // A digest that matches means a crash came between this write and the removal of the plain file:
    // merging a second time would count its contents twice.
    if disk.is_encrypted()
        && stored_file
            .as_ref()
            .is_some_and(|file| file.source_digest == source_digest)
    {
        return Ok(());
    }
    let bytes = stored_file.map_or_else(
        || recent_bytes.to_vec(),
        |file| merge(&file.bytes, recent_bytes),
    );
    disk.write(name, &bytes, &source_digest)?;
    let is_verified = disk
        .read(name, u64::MAX)?
        .is_some_and(|file| file.bytes == bytes && file.source_digest == source_digest);
    if is_verified {
        Ok(())
    } else {
        Err(io::Error::other("the written file does not read back"))
    }
}

fn report(name: &str, result: io::Result<()>) -> bool {
    if let Err(error) = &result {
        eprintln!("{name}: {error}");
    }
    result.is_ok()
}

#[cfg(test)]
mod tests {
    use super::super::disk::Job;
    use super::super::fakes::{FakeKeySource, ScratchFolder, append, build_groups};
    use super::*;
    use crate::platform::security::keysource::KEY_BYTES;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::Ordering;

    const LOG: &str = "state/log.txt";
    const NOTE: &str = "state/notes/1.txt";

    fn open_scratch(source: &FakeKeySource, scratch: &ScratchFolder) -> Option<Disk> {
        open(
            source,
            &scratch.folders(),
            &build_groups(),
            &[],
            &[],
            &Arc::default(),
        )
        .unwrap()
        .map(|result| result.disk)
    }

    fn read_text(disk: &Disk, name: &str) -> Option<String> {
        disk.read(name, 1000)
            .unwrap()
            .map(|file| String::from_utf8(file.bytes).unwrap())
    }

    fn write_text(disk: &Disk, name: &str, text: &str) {
        disk.write(name, text.as_bytes(), &NO_SOURCE).unwrap();
    }

    #[test]
    fn the_first_opening_creates_a_key_and_the_next_one_uses_it() {
        let (source, scratch) = (FakeKeySource::new_unlocked(), ScratchFolder::new("first"));
        write_text(&open_scratch(&source, &scratch).unwrap(), NOTE, "text");
        assert_eq!(source.keys().len(), 1);
        let disk = open_scratch(&source, &scratch).unwrap();
        assert_eq!(read_text(&disk, NOTE).as_deref(), Some("text"));
        assert_eq!(source.keys().len(), 1);
    }

    #[test]
    fn files_and_folders_are_private() {
        let (source, scratch) = (FakeKeySource::new_unlocked(), ScratchFolder::new("modes"));
        scratch.write(NOTE, b"text");
        let read_mode = |name: &str| {
            std::fs::metadata(scratch.path(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        std::fs::set_permissions(
            scratch.path("state/notes"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        let disk = open_scratch(&source, &scratch).unwrap();
        write_text(&disk, "cache/new/1", "text");
        assert_eq!(read_mode("state/notes/1.txt.enc"), 0o600);
        assert_eq!(read_mode("state/notes"), 0o700);
        assert_eq!(read_mode("cache/new"), 0o700);
    }

    #[test]
    fn a_locked_keyring_and_a_refused_key_leave_every_file_alone() {
        let scratch = ScratchFolder::new("locked");
        scratch.write(LOG, b"plain\n");
        assert!(open_scratch(&FakeKeySource::new_locked(), &scratch).is_none());
        let source = FakeKeySource::new_unlocked();
        source.refuse_keys();
        assert!(
            open(
                &source,
                &scratch.folders(),
                &build_groups(),
                &[],
                &[],
                &Arc::default()
            )
            .is_err()
        );
        assert_eq!(scratch.list_files(), [LOG]);
        assert_eq!(scratch.read(LOG), b"plain\n");
    }

    #[test]
    fn without_a_service_files_stay_plain_beside_encrypted_ones() {
        let (source, scratch) = (FakeKeySource::new_unlocked(), ScratchFolder::new("absent"));
        write_text(&open_scratch(&source, &scratch).unwrap(), LOG, "sealed\n");
        let sealed_bytes = scratch.read("state/log.txt.enc");
        source.remove_service();
        let disk = open_scratch(&source, &scratch).unwrap();
        assert!(!disk.is_encrypted());
        assert_eq!(read_text(&disk, LOG), None);
        write_text(&disk, LOG, "plain\n");
        assert_eq!(scratch.read(LOG), b"plain\n");
        assert_eq!(scratch.read("state/log.txt.enc"), sealed_bytes);

        source.unlock();
        let disk = open_scratch(&source, &scratch).unwrap();
        assert_eq!(read_text(&disk, LOG).as_deref(), Some("sealed\nplain\n"));
        assert_eq!(scratch.list_files(), ["state/log.txt.enc"]);
    }

    #[test]
    fn a_migration_finishes_from_every_point_it_can_stop_at() {
        let (source, scratch) = (FakeKeySource::new_unlocked(), ScratchFolder::new("steps"));
        let disk = open_scratch(&source, &scratch).unwrap();
        write_text(&disk, LOG, "stored\n");
        let stored_bytes = scratch.read("state/log.txt.enc");
        scratch.write(LOG, b"plain\n");
        let disk = open_scratch(&source, &scratch).unwrap();
        assert_eq!(read_text(&disk, LOG).as_deref(), Some("stored\nplain\n"));
        let merged_bytes = scratch.read("state/log.txt.enc");
        std::fs::remove_file(scratch.path("state/log.txt.enc")).unwrap();
        scratch.write(LOG, b"plain\n");
        open_scratch(&source, &scratch).unwrap();
        let converted_bytes = scratch.read("state/log.txt.enc");

        let partial_bytes = &converted_bytes[..20];
        type Files<'a> = &'a [(&'a str, &'a [u8])];
        let cases: [(&str, Files, &str); 7] = [
            ("nothing done", &[(LOG, b"plain\n")], "plain\n"),
            (
                "staging file half written",
                &[(LOG, b"plain\n"), ("state/log.txt.enc.tmp", partial_bytes)],
                "plain\n",
            ),
            (
                "renamed, plain file not removed",
                &[(LOG, b"plain\n"), ("state/log.txt.enc", &converted_bytes)],
                "plain\n",
            ),
            (
                "plain file removed",
                &[("state/log.txt.enc", &converted_bytes)],
                "plain\n",
            ),
            (
                "older encrypted file, merge half written",
                &[
                    (LOG, b"plain\n"),
                    ("state/log.txt.enc", &stored_bytes),
                    ("state/log.txt.enc.tmp", partial_bytes),
                ],
                "stored\nplain\n",
            ),
            (
                "older encrypted file, merged, plain file not removed",
                &[(LOG, b"plain\n"), ("state/log.txt.enc", &merged_bytes)],
                "stored\nplain\n",
            ),
            (
                "a plain write stopped earlier",
                &[(LOG, b"plain\n"), ("state/log.txt.tmp", b"pla")],
                "plain\n",
            ),
        ];
        for (case, files, text) in cases {
            for name in scratch.list_files() {
                std::fs::remove_file(scratch.path(&name)).unwrap();
            }
            for (name, bytes) in files {
                scratch.write(name, bytes);
            }
            let disk = open_scratch(&source, &scratch).unwrap();
            assert_eq!(read_text(&disk, LOG).as_deref(), Some(text), "{case}");
            assert_eq!(scratch.list_files(), ["state/log.txt.enc"], "{case}");
            assert!(!scratch.contains_text("plain"), "{case}");
        }
    }

    #[test]
    fn an_import_is_merged_once_even_when_it_is_offered_again() {
        let import = Import {
            name: LOG,
            bytes: b"import\n".to_vec(),
            merge: append,
        };
        for (name, source) in [
            ("import-encrypted", FakeKeySource::new_unlocked()),
            ("import-plain", FakeKeySource::new_absent()),
        ] {
            let scratch = ScratchFolder::new(name);
            let offer = || {
                open(
                    &source,
                    &scratch.folders(),
                    &build_groups(),
                    std::slice::from_ref(&import),
                    &[],
                    &Arc::default(),
                )
                .unwrap()
                .unwrap()
            };
            let result = offer();
            assert_eq!(result.imported_names, [LOG]);
            assert_eq!(read_text(&result.disk, LOG).as_deref(), Some("import\n"));
            if result.disk.is_encrypted() {
                assert_eq!(read_text(&offer().disk, LOG).as_deref(), Some("import\n"));
            }
        }
    }

    #[test]
    fn an_import_that_fails_is_not_reported_as_done() {
        let (source, scratch) = (FakeKeySource::new_unlocked(), ScratchFolder::new("imports"));
        scratch.write("state/log.txt.enc.tmp/blocking", b"");
        let imports = [LOG, NOTE].map(|name| Import {
            name,
            bytes: b"import\n".to_vec(),
            merge: append,
        });
        let result = open(
            &source,
            &scratch.folders(),
            &build_groups(),
            &imports,
            &[],
            &Arc::default(),
        );
        assert_eq!(result.unwrap().unwrap().imported_names, [NOTE]);
    }

    #[test]
    fn without_a_service_an_import_joins_a_queued_write() {
        let (source, scratch) = (FakeKeySource::new_absent(), ScratchFolder::new("queued"));
        let queued_write = QueuedWrite {
            name: LOG.to_owned(),
            bytes: gtk4::glib::Bytes::from_static(b"queued\n"),
        };
        let import = Import {
            name: LOG,
            bytes: b"import\n".to_vec(),
            merge: append,
        };
        let result = open(
            &source,
            &scratch.folders(),
            &build_groups(),
            std::slice::from_ref(&import),
            &[queued_write],
            &Arc::default(),
        );
        assert_eq!(result.unwrap().unwrap().imported_names, [LOG]);
        assert_eq!(scratch.read(LOG), b"queued\nimport\n");
    }

    #[test]
    fn files_without_their_key_are_set_aside_under_a_new_one() {
        let (source, scratch) = (FakeKeySource::new_unlocked(), ScratchFolder::new("lost"));
        let disk = open_scratch(&source, &scratch).unwrap();
        write_text(&disk, LOG, "first\n");
        write_text(&disk, NOTE, "note");
        let (old_keys, sealed_bytes) = (source.keys(), scratch.read("state/log.txt.enc"));
        source.set_keys(&[]);

        source.set_locked_collection(true);
        assert!(open_scratch(&source, &scratch).is_none());
        assert_eq!(
            scratch.list_files(),
            ["state/log.txt.enc", "state/notes/1.txt.enc"]
        );
        assert!(source.keys().is_empty());

        source.set_keys(&[[1; KEY_BYTES]]);
        assert!(open_scratch(&source, &scratch).is_none());
        assert_eq!(scratch.read("state/log.txt.enc"), sealed_bytes);
        source.set_keys(&[]);

        source.set_locked_collection(false);
        let disk = open_scratch(&source, &scratch).unwrap();
        assert!(disk.has_set_aside());
        assert_ne!(source.keys(), old_keys);
        assert_eq!(read_text(&disk, LOG), None);
        assert_eq!(scratch.read("state/log.txt.enc.unreadable"), sealed_bytes);
        assert_eq!(
            disk.list("state/notes").unwrap(),
            super::super::disk::Listing {
                readable_names: Vec::new(),
                other_names: vec!["1.txt".to_owned()],
            }
        );

        write_text(&disk, LOG, "second\n");
        source.set_keys(&[]);
        open_scratch(&source, &scratch).unwrap();
        assert_eq!(
            scratch.list_files(),
            [
                "state/log.txt.enc.unreadable",
                "state/log.txt.enc.unreadable-2",
                "state/notes/1.txt.enc.unreadable",
            ]
        );
    }

    #[test]
    fn files_set_aside_by_an_opening_that_fails_later_are_still_announced() {
        let (source, scratch) = (FakeKeySource::new_unlocked(), ScratchFolder::new("failing"));
        write_text(&open_scratch(&source, &scratch).unwrap(), LOG, "text");
        source.set_keys(&[]);
        std::fs::create_dir(scratch.path("state/log.txt.enc.tmp")).unwrap();
        let queued_write = QueuedWrite {
            name: LOG.to_owned(),
            bytes: gtk4::glib::Bytes::from_static(b"queued"),
        };
        let has_set_aside = Arc::default();
        let result = open(
            &source,
            &scratch.folders(),
            &build_groups(),
            &[],
            &[queued_write],
            &has_set_aside,
        );
        assert!(result.is_err());
        assert!(has_set_aside.load(Ordering::Relaxed));
    }

    #[test]
    fn no_key_is_created_while_a_folder_cannot_be_listed() {
        let (source, scratch) = (
            FakeKeySource::new_unlocked(),
            ScratchFolder::new("unlisted"),
        );
        scratch.write("state", b"a file in the way");
        let result = open(
            &source,
            &scratch.folders(),
            &build_groups(),
            &[],
            &[],
            &Arc::default(),
        );
        assert!(result.is_err());
        assert!(source.keys().is_empty());
    }

    #[test]
    fn among_several_keys_the_one_that_opens_the_files_is_used() {
        let (source, scratch) = (FakeKeySource::new_unlocked(), ScratchFolder::new("several"));
        write_text(&open_scratch(&source, &scratch).unwrap(), LOG, "text");
        let key = source.keys()[0];
        source.set_keys(&[[1; KEY_BYTES], key, [2; KEY_BYTES]]);
        let disk = open_scratch(&source, &scratch).unwrap();
        assert!(!disk.has_set_aside());
        assert_eq!(read_text(&disk, LOG).as_deref(), Some("text"));
    }

    #[test]
    fn a_damaged_file_is_never_merged_into_or_replaced() {
        let (source, scratch) = (FakeKeySource::new_unlocked(), ScratchFolder::new("damaged"));
        let disk = open_scratch(&source, &scratch).unwrap();
        write_text(&disk, LOG, "stored\n");
        write_text(&disk, NOTE, "note");
        scratch.flip_last_byte("state/log.txt.enc");
        scratch.flip_last_byte("state/notes/1.txt.enc");
        source.set_locked_collection(true);
        let damaged_bytes = scratch.read("state/log.txt.enc");
        scratch.write(LOG, b"plain\n");
        let disk = open_scratch(&source, &scratch).unwrap();
        assert!(disk.has_set_aside());
        assert_eq!(read_text(&disk, LOG).as_deref(), Some("plain\n"));
        assert_eq!(
            disk.read(NOTE, 1000).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(scratch.read("state/log.txt.enc.unreadable"), damaged_bytes);
    }

    #[test]
    fn a_listing_tells_the_files_in_use_from_the_others() {
        let scratch = ScratchFolder::new("listing");
        for file_name in ["1.txt", "2.txt.enc", "3.txt.enc.unreadable"] {
            scratch.write(&format!("state/notes/{file_name}"), b"");
        }
        let cases = [
            (FakeKeySource::new_unlocked(), "2.txt", ["1.txt", "3.txt"]),
            (FakeKeySource::new_absent(), "1.txt", ["2.txt", "3.txt"]),
        ];
        for (source, readable_name, other_names) in cases {
            let cipher = (!source.is_absent()).then(|| FileCipher::new(Key::generate().unwrap()));
            let disk = Disk::new(scratch.folders(), cipher, Arc::default());
            let mut listing = disk.list("state/notes").unwrap();
            listing.other_names.sort();
            assert_eq!(listing.readable_names, [readable_name]);
            assert_eq!(listing.other_names, other_names);
        }
    }

    #[test]
    fn removing_a_file_takes_its_unconverted_plain_copy_along() {
        let (source, scratch) = (FakeKeySource::new_unlocked(), ScratchFolder::new("removed"));
        let disk = open_scratch(&source, &scratch).unwrap();
        write_text(&disk, NOTE, "sealed");
        write_text(&disk, "state/notes/2.txt", "kept");
        scratch.write(NOTE, b"plain");
        disk.run(&Job::Remove {
            name: NOTE.to_owned(),
        })
        .unwrap();
        assert_eq!(scratch.list_files(), ["state/notes/2.txt.enc"]);
    }

    #[test]
    fn a_file_moved_to_another_name_is_refused() {
        let (source, scratch) = (FakeKeySource::new_unlocked(), ScratchFolder::new("swapped"));
        let disk = open_scratch(&source, &scratch).unwrap();
        write_text(&disk, NOTE, "one");
        write_text(&disk, "state/notes/2.txt", "two");
        let first_note_bytes = scratch.read("state/notes/1.txt.enc");
        scratch.write("state/notes/2.txt.enc", &first_note_bytes);
        assert_eq!(
            disk.read("state/notes/2.txt", 1000).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            scratch.read("state/notes/2.txt.enc.unreadable"),
            first_note_bytes
        );
        assert_eq!(read_text(&disk, NOTE).as_deref(), Some("one"));
    }

    #[test]
    fn two_shells_that_miss_the_key_together_end_up_with_one() {
        let scratch = ScratchFolder::new("race");
        let source =
            FakeKeySource::with_simultaneous_lookups(2, scratch.folders().runtime.join(LOCK_NAME));
        std::thread::scope(|scope| {
            for name in ["state/notes/1.txt", "state/notes/2.txt"] {
                let (source, scratch) = (&source, &scratch);
                scope.spawn(move || {
                    write_text(&open_scratch(source, scratch).unwrap(), name, "text");
                });
            }
        });
        assert_eq!(source.keys().len(), 1);
        let disk = open_scratch(&source, &scratch).unwrap();
        assert_eq!(
            read_text(&disk, "state/notes/1.txt").as_deref(),
            Some("text")
        );
        assert_eq!(
            read_text(&disk, "state/notes/2.txt").as_deref(),
            Some("text")
        );
    }
}
