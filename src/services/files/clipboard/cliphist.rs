use gtk4::{gio, glib};
use std::ffi::OsStr;
use std::fs::{File, TryLockError};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::entryfile::EntryWriter;
use super::mimetypes;
use super::storage::{AppendResult, EntryStorage};
use crate::platform::security::keysource::KeySource;
use crate::services::files::encryption::remove_if_present;

const PROGRAM: &str = "cliphist";
const READ_BYTES: usize = 64 * 1024;
const MAX_PASS_COUNT: usize = 20;
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const LOCK_INTERVAL: Duration = Duration::from_millis(20);

pub struct DatabaseImporter {
    pub(super) program: PathBuf,
    pub(super) default_path: PathBuf,
}

impl DatabaseImporter {
    pub fn for_user() -> Self {
        let default_path = std::env::var_os("CLIPHIST_DB_PATH")
            .filter(|path| !path.is_empty())
            .map_or_else(|| glib::user_cache_dir().join("cliphist/db"), PathBuf::from);
        DatabaseImporter {
            program: PROGRAM.into(),
            default_path,
        }
    }

    pub fn import(
        &self,
        storage: &EntryStorage,
        key_source: &dyn KeySource,
        is_permitted: impl Fn() -> bool,
    ) -> io::Result<()> {
        let Some(database) = self.find_database()? else {
            return Ok(());
        };
        database
            .move_into(storage, key_source, is_permitted)
            .map_err(|error| {
                let path = database.path.display();
                io::Error::other(format!("{path} stays, importing it failed: {error}"))
            })
    }

    pub fn remove_database(&self) -> io::Result<()> {
        match self.find_database()? {
            Some(database) => remove_if_present(&database.path),
            None => Ok(()),
        }
    }

    fn find_database(&self) -> io::Result<Option<Database<'_>>> {
        let path = self
            .query_path()
            .unwrap_or_else(|| self.default_path.clone());
        match path.canonicalize() {
            Ok(path) => Ok(Some(Database {
                program: &self.program,
                path,
            })),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn query_path(&self) -> Option<PathBuf> {
        let output = Command::new(&self.program)
            .arg("version")
            .stdin(Stdio::null())
            .output()
            .ok()?;
        parse_path(&output.stderr)
    }
}

fn parse_path(flags: &[u8]) -> Option<PathBuf> {
    flags
        .split(|byte| *byte == b'\n')
        .find_map(|line| line.strip_prefix(b"db-path\t"))
        .map(|path| OsStr::from_bytes(path).into())
}

#[derive(Clone, Copy, PartialEq)]
struct Snapshot {
    device: u64,
    inode: u64,
    creation_time: Option<SystemTime>,
    size_bytes: u64,
    modification_time: SystemTime,
}

impl Snapshot {
    fn take(path: &Path) -> io::Result<Option<Self>> {
        let metadata = match std::fs::metadata(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            metadata => metadata?,
        };
        Ok(Some(Snapshot {
            device: metadata.dev(),
            inode: metadata.ino(),
            creation_time: metadata.created().ok(),
            size_bytes: metadata.len(),
            modification_time: metadata.modified()?,
        }))
    }
}

struct RunningProgram {
    child: Child,
    action: String,
}

impl RunningProgram {
    fn finish(mut self) -> io::Result<()> {
        let status = self.child.wait()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "{PROGRAM} {}: {status}",
                self.action
            )))
        }
    }
}

impl Drop for RunningProgram {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct TextDetector {
    incomplete_character: Vec<u8>,
    has_other_bytes: bool,
}

impl TextDetector {
    fn add(&mut self, bytes: &[u8]) {
        if self.has_other_bytes {
            return;
        }
        self.incomplete_character.extend_from_slice(bytes);
        let valid_bytes = match std::str::from_utf8(&self.incomplete_character) {
            Ok(text) => text.len(),
            Err(error) => {
                self.has_other_bytes = error.error_len().is_some();
                error.valid_up_to()
            }
        };
        self.incomplete_character.drain(..valid_bytes);
    }

    fn is_text(&self) -> bool {
        !self.has_other_bytes && self.incomplete_character.is_empty()
    }
}

struct Database<'a> {
    program: &'a Path,
    path: PathBuf,
}

impl Database<'_> {
    fn move_into(
        &self,
        storage: &EntryStorage,
        key_source: &dyn KeySource,
        is_permitted: impl Fn() -> bool,
    ) -> io::Result<()> {
        for _ in 0..MAX_PASS_COUNT {
            let Some(snapshot) = Snapshot::take(&self.path)? else {
                return Ok(());
            };
            match self.copy_entries(storage, &snapshot, &is_permitted) {
                Ok(()) if is_permitted() => {}
                Ok(()) => return Ok(()),
                Err(_) if Snapshot::take(&self.path)? != Some(snapshot) => continue,
                Err(error) => return Err(error),
            }
            storage.confirm_durable(key_source)?;
            if self.remove_unchanged(&snapshot)? {
                return Ok(());
            }
        }
        Err(io::Error::other("it keeps changing"))
    }

    fn copy_entries(
        &self,
        storage: &EntryStorage,
        snapshot: &Snapshot,
        is_permitted: &impl Fn() -> bool,
    ) -> io::Result<()> {
        let time_ms = snapshot
            .modification_time
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as u64);
        for id in self.list_ids()? {
            let mut writer = storage.create_oldest_entry(time_ms)?;
            let pending_entry = match self.decode(id, &mut writer)? {
                Some(mime_types) => writer.finish(&mime_types)?,
                None => None,
            };
            if let Some(pending_entry) = pending_entry {
                match storage.append(pending_entry, is_permitted)? {
                    AppendResult::Stored | AppendResult::TooLarge => {}
                    AppendResult::Full | AppendResult::Canceled => return Ok(()),
                }
            }
        }
        Ok(())
    }

    fn list_ids(&self) -> io::Result<Vec<u64>> {
        let (mut stdout, program) = self.run(&["-preview-width", "0", "list"])?;
        let mut lines = Vec::new();
        stdout.read_to_end(&mut lines)?;
        program.finish()?;
        String::from_utf8_lossy(&lines)
            .lines()
            .map(|line| line.split('\t').next()?.parse().ok())
            .collect::<Option<_>>()
            .ok_or_else(|| io::Error::other("the list has a line without an ID"))
    }

    fn decode(&self, id: u64, writer: &mut EntryWriter<'_>) -> io::Result<Option<Vec<String>>> {
        let (mut stdout, program) = self.run(&["decode", &id.to_string()])?;
        writer.begin_content()?;
        let mut text_detector = TextDetector::default();
        let mut start = Vec::new();
        let mut buffer = vec![0; READ_BYTES];
        loop {
            let bytes = match stdout.read(&mut buffer) {
                Ok(0) => break,
                Ok(length) => &buffer[..length],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            if !writer.has_room_for(bytes.len()) {
                return Ok(None);
            }
            if start.is_empty() {
                start = bytes.to_vec();
            }
            text_detector.add(bytes);
            writer.write(bytes)?;
        }
        program.finish()?;
        let (guessed_type, _) = gio::content_type_guess(None::<&Path>, &start[..]);
        let is_binary_image = start.contains(&0) && mimetypes::is_image(&guessed_type);
        let mime_types = if text_detector.is_text() && !is_binary_image {
            mimetypes::PLAIN_TEXT_TYPES.map(str::to_owned).to_vec()
        } else {
            vec![guessed_type.to_string()]
        };
        writer.finish_content(&mime_types)?;
        Ok(Some(mime_types))
    }

    fn run(&self, arguments: &[&str]) -> io::Result<(ChildStdout, RunningProgram)> {
        let mut child = Command::new(self.program)
            .arg("-db-path")
            .arg(&self.path)
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| io::Error::other(format!("{PROGRAM} does not start: {error}")))?;
        let stdout = child.stdout.take().expect("the output is piped");
        let action = arguments.join(" ");
        Ok((stdout, RunningProgram { child, action }))
    }

    // cliphist takes an exclusive flock on the database while it writes, so this lock keeps anything
    // from being stored between the comparison and the removal.
    fn remove_unchanged(&self, snapshot: &Snapshot) -> io::Result<bool> {
        let file = match File::options().read(true).write(true).open(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            file => file?,
        };
        let deadline = Instant::now() + LOCK_TIMEOUT;
        while let Err(error) = file.try_lock() {
            match error {
                TryLockError::WouldBlock if Instant::now() < deadline => {
                    std::thread::sleep(LOCK_INTERVAL);
                }
                error => return Err(error.into()),
            }
        }
        if Snapshot::take(&self.path)? != Some(*snapshot) {
            return Ok(false);
        }
        remove_if_present(&self.path)?;
        Ok(true)
    }
}

#[cfg(test)]
pub mod tests {
    use super::super::index::Limits;
    use super::super::storage::tests::{ROOMY_LIMITS, build_png, build_storage};
    use super::*;
    use crate::core::process;
    use crate::services::files::encryption::fakes::{FakeKeySource, ScratchFolder};
    use std::cell::Cell;
    use std::io::Write;
    use std::os::unix::fs::symlink;

    const DATABASE: &str = "runtime/cliphist/db";
    const HOOK: &str = "runtime/cliphist/db.hook";

    pub fn build_importer(scratch: &ScratchFolder) -> DatabaseImporter {
        DatabaseImporter {
            program: Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/services/files/clipboard/fakecliphist.sh"),
            default_path: scratch.path(DATABASE),
        }
    }

    pub fn write_database(scratch: &ScratchFolder, contents: &[&[u8]]) {
        let lines: String = contents
            .iter()
            .enumerate()
            .map(|(index, content)| format!("{}\t{}\n", index + 1, glib::base64_encode(content)))
            .collect();
        scratch.write(DATABASE, lines.as_bytes());
    }

    pub fn has_database(scratch: &ScratchFolder) -> bool {
        scratch.path(DATABASE).exists()
    }

    pub fn write_hook(scratch: &ScratchFolder, script: &str) {
        scratch.write(HOOK, script.as_bytes());
    }

    struct Fixture {
        scratch: ScratchFolder,
        storage: EntryStorage,
        key_source: FakeKeySource,
    }

    impl Fixture {
        fn new(limits: Limits) -> Self {
            let scratch = ScratchFolder::new("cliphist");
            let key_source = FakeKeySource::new_unlocked();
            key_source.set_keys(&[[1; 32]]);
            Fixture {
                storage: build_storage(&scratch, limits),
                scratch,
                key_source,
            }
        }

        fn import(&self) -> io::Result<()> {
            self.import_while(|| true)
        }

        fn import_while(&self, is_permitted: impl Fn() -> bool) -> io::Result<()> {
            build_importer(&self.scratch).import(&self.storage, &self.key_source, is_permitted)
        }

        fn add(&self, text: &str) {
            let mut writer = self
                .storage
                .create_entry(self.storage.clear_count())
                .unwrap();
            let mime_types = ["text/plain".to_owned()];
            writer.begin_content().unwrap();
            writer.write(text.as_bytes()).unwrap();
            writer.finish_content(&mime_types).unwrap();
            let pending_entry = writer.finish(&mime_types).unwrap().unwrap();
            self.storage.insert(pending_entry).unwrap();
        }

        fn list(&self) -> Vec<String> {
            let entries = self.storage.list().unwrap();
            entries.iter().map(|entry| entry.label()).collect()
        }

        fn read(&self, position: usize) -> Vec<u8> {
            let id = &self.storage.list().unwrap()[position].id;
            let reader = self.storage.open_entry(id).unwrap().unwrap();
            let name = mimetypes::find_primary(&reader.entry.mime_types).unwrap();
            let mut stream = reader.stream(name).unwrap().unwrap();
            let mut bytes = Vec::new();
            while let Some(chunk) = stream.next_chunk().unwrap() {
                bytes.extend_from_slice(chunk);
            }
            bytes
        }
    }

    #[test]
    fn old_entries_come_below_the_stored_ones_in_their_order() {
        let fixture = Fixture::new(ROOMY_LIMITS);
        fixture.add("known");
        fixture.add("stored");
        let png = build_png(30, 20);
        let long_text = format!("{}é", "a".repeat(READ_BYTES - 1));
        let latin_text = b"\xe9t\xe9\xff\x00";
        let terminated_text = b"terminated\0";
        let ascii_gif = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;";
        write_database(
            &fixture.scratch,
            &[
                b"oldest",
                b"twice",
                terminated_text,
                ascii_gif,
                latin_text,
                long_text.as_bytes(),
                &png,
                b"known",
                b"  twice\n",
                b"twice",
            ],
        );
        fixture.import().unwrap();
        assert!(!has_database(&fixture.scratch));
        assert_eq!(fixture.list().len(), 10);
        assert_eq!(fixture.list()[..4], ["stored", "known", "twice", "twice"]);
        assert_eq!(fixture.read(3), b"  twice\n");
        assert_eq!(fixture.list()[4], "png 30x20");
        assert_eq!(fixture.read(4), png);
        assert_eq!(fixture.read(5), long_text.as_bytes());
        assert_eq!(fixture.read(6), latin_text);
        assert_eq!(fixture.read(7), ascii_gif);
        assert_eq!(fixture.read(8), terminated_text);
        assert_eq!(fixture.list()[9], "oldest");
        let entries = fixture.storage.list().unwrap();
        assert_eq!(entries[5].mime_types, mimetypes::PLAIN_TEXT_TYPES);
        assert_eq!(entries[4].mime_types, ["image/png"]);
        assert_eq!(entries[7].mime_types, ["image/gif"]);
        assert_eq!(entries[8].mime_types, mimetypes::PLAIN_TEXT_TYPES);
        assert!(entries.is_sorted_by(|newer, older| newer.time_ms > older.time_ms));
    }

    #[test]
    fn the_newest_old_entries_fill_what_the_limits_leave_free() {
        let contents: [&[u8]; 4] = [b"first", b"second", &[b'x'; 200], b"fourth"];
        let count_limits = Limits {
            entry_count: 3,
            ..ROOMY_LIMITS
        };
        let size_limits = Limits {
            total_bytes: 20,
            entry_bytes: 20,
            ..ROOMY_LIMITS
        };
        let full_limits = Limits {
            entry_count: 1,
            ..ROOMY_LIMITS
        };
        let long_label = "x".repeat(100) + "…";
        for (limits, labels) in [
            (count_limits, &["stored", "fourth", &long_label][..]),
            (size_limits, &["stored", "fourth", "second"]),
            (full_limits, &["stored"]),
        ] {
            let fixture = Fixture::new(limits);
            fixture.add("stored");
            write_database(&fixture.scratch, &contents);
            fixture.import().unwrap();
            assert_eq!(fixture.list(), labels);
            assert!(!has_database(&fixture.scratch));
        }
    }

    #[test]
    fn an_entry_that_does_not_fit_leaves_room_for_smaller_ones() {
        let fixture = Fixture::new(Limits {
            total_bytes: 20,
            entry_bytes: 20,
            ..ROOMY_LIMITS
        });
        fixture.add("stored");
        write_database(&fixture.scratch, &[b"two", b"one", &[b'x'; 15]]);
        fixture.import().unwrap();
        assert_eq!(fixture.list(), ["stored", "one", "two"]);
        assert!(!has_database(&fixture.scratch));
    }

    #[test]
    fn a_failure_keeps_the_database_and_the_next_import_adds_no_duplicates() {
        for hook in [
            "exit 1",
            "[ $1 = list ] && { echo garbage; exit; }",
            "[ \"$*\" = 'decode 2' ] && exit 1",
            "[ \"$*\" = 'decode 2' ] && { printf tw; exit 1; }",
            "[ \"$*\" = 'decode 2' ] && kill -9 $$",
            "[ \"$*\" = 'decode 2' ] && chmod 500 \"${database%/*}/../../cache/clipboard\"",
        ] {
            let fixture = Fixture::new(ROOMY_LIMITS);
            fixture.add("stored");
            write_database(&fixture.scratch, &[b"one", b"two", b"three"]);
            let database = fixture.scratch.read(DATABASE);
            write_hook(&fixture.scratch, hook);
            let error = fixture.import().unwrap_err().to_string();
            assert!(!error.contains("two"), "{error}");
            assert_eq!(fixture.scratch.read(DATABASE), database, "{hook}");
            let folder = fixture.scratch.path("cache/clipboard");
            let permissions = std::os::unix::fs::PermissionsExt::from_mode(0o700);
            std::fs::set_permissions(folder, permissions).unwrap();

            write_hook(&fixture.scratch, "");
            fixture.import().unwrap();
            assert_eq!(fixture.list(), ["stored", "three", "two", "one"], "{hook}");
            assert!(!has_database(&fixture.scratch));
        }
    }

    #[test]
    fn the_database_stays_without_the_program() {
        let fixture = Fixture::new(ROOMY_LIMITS);
        write_database(&fixture.scratch, &[b"one"]);
        let importer = DatabaseImporter {
            program: fixture.scratch.path("missing"),
            ..build_importer(&fixture.scratch)
        };
        let result = importer.import(&fixture.storage, &fixture.key_source, || true);
        assert!(result.unwrap_err().to_string().contains("does not start"));
        assert!(has_database(&fixture.scratch));
    }

    #[test]
    fn the_database_stays_until_the_keyring_hands_out_the_key_again() {
        let fixture = Fixture::new(ROOMY_LIMITS);
        write_database(&fixture.scratch, &[b"one"]);
        fixture.key_source.set_keys(&[[2; 32]]);
        fixture.import().unwrap_err();
        fixture.key_source.set_keys(&[[2; 32], [1; 32]]);
        fixture.key_source.lock();
        fixture.import().unwrap_err();
        assert!(has_database(&fixture.scratch));
        fixture.key_source.unlock();
        fixture.import().unwrap();
        assert!(!has_database(&fixture.scratch));
        assert_eq!(fixture.list(), ["one"]);
    }

    #[test]
    fn what_changes_during_the_import_is_imported_too() {
        let added_line = format!("4\\t{}\\n", glib::base64_encode(b"added"));
        let restarted_line = format!("3\\t{}\\n", glib::base64_encode(b"restarted"));
        let append_command = format!("printf '{added_line}' >> \"$database\"");
        let trim_command = "sed -i 1d \"$database\"";
        let recreate_command =
            format!("rm \"$database\"; printf '{restarted_line}' > \"$database\"");
        let overwrite_command = format!("printf '{restarted_line}' > \"$database\"");
        for (command, labels) in [
            (
                append_command.as_str(),
                &["three", "two", "one", "added"][..],
            ),
            (trim_command, &["three", "two"]),
            (&recreate_command, &["three", "two", "restarted"]),
            (&overwrite_command, &["three", "two", "restarted"]),
            ("rm \"$database\"", &["three", "two"]),
        ] {
            let fixture = Fixture::new(ROOMY_LIMITS);
            write_database(&fixture.scratch, &[b"one", b"two", b"three"]);
            let hook = format!(
                "[ \"$*\" = 'decode 1' ] && [ ! -e \"$database.changed\" ] && {{ touch \"$database.changed\"; {command}; }}"
            );
            write_hook(&fixture.scratch, &hook);
            fixture.import().unwrap();
            assert_eq!(fixture.list(), labels, "{command}");
            assert!(!has_database(&fixture.scratch));
        }
    }

    #[test]
    fn a_database_that_never_stops_changing_stays() {
        let fixture = Fixture::new(ROOMY_LIMITS);
        write_database(&fixture.scratch, &[b"one"]);
        write_hook(&fixture.scratch, "touch \"$database\"");
        let error = fixture.import().unwrap_err().to_string();
        assert!(error.contains("keeps changing"), "{error}");
        assert!(has_database(&fixture.scratch));
        assert_eq!(fixture.list(), ["one"]);
    }

    #[test]
    fn a_write_that_holds_the_lock_is_awaited_and_imported() {
        let fixture = Fixture::new(ROOMY_LIMITS);
        write_database(&fixture.scratch, &[b"one"]);
        let mut file = File::options()
            .append(true)
            .open(fixture.scratch.path(DATABASE))
            .unwrap();
        file.lock().unwrap();
        let line = format!("2\t{}\n", glib::base64_encode(b"two"));
        std::thread::scope(|scope| {
            let import = scope.spawn(|| fixture.import());
            let deadline = Instant::now() + Duration::from_secs(10);
            while fixture.list() != ["one"] {
                assert!(Instant::now() < deadline);
            }
            file.write_all(line.as_bytes()).unwrap();
            file.unlock().unwrap();
            import.join().unwrap().unwrap();
        });
        assert_eq!(fixture.list(), ["one", "two"]);
        assert!(!has_database(&fixture.scratch));
    }

    #[test]
    fn a_changed_database_is_not_removed() {
        let scratch = ScratchFolder::new("cliphist-changed");
        write_database(&scratch, &[b"one"]);
        let program = PathBuf::new();
        let database = Database {
            program: &program,
            path: scratch.path(DATABASE),
        };
        let snapshot = Snapshot::take(&database.path).unwrap().unwrap();
        write_database(&scratch, &[b"another"]);
        assert!(!database.remove_unchanged(&snapshot).unwrap());
        assert!(has_database(&scratch));
        let snapshot = Snapshot::take(&database.path).unwrap().unwrap();
        assert!(database.remove_unchanged(&snapshot).unwrap());
        assert!(!has_database(&scratch));
    }

    #[test]
    fn a_stopped_import_keeps_the_database_and_resumes_where_it_was() {
        let fixture = Fixture::new(ROOMY_LIMITS);
        write_database(&fixture.scratch, &[b"one", b"two", b"three"]);
        let remaining_count = Cell::new(2);
        let is_permitted = || {
            remaining_count.set(remaining_count.get() - 1);
            remaining_count.get() >= 0
        };
        fixture.import_while(is_permitted).unwrap();
        assert_eq!(fixture.list(), ["three", "two"]);
        assert!(has_database(&fixture.scratch));
        fixture.add("stored");
        fixture.import().unwrap();
        assert_eq!(fixture.list(), ["stored", "three", "two", "one"]);
        assert!(!has_database(&fixture.scratch));
    }

    #[test]
    fn a_stopped_import_keeps_a_database_with_nothing_to_store() {
        let fixture = Fixture::new(ROOMY_LIMITS);
        write_database(&fixture.scratch, &[b""]);
        fixture.import_while(|| false).unwrap();
        assert!(has_database(&fixture.scratch));
        fixture.import().unwrap();
        assert!(!has_database(&fixture.scratch));
        assert!(fixture.list().is_empty());
    }

    #[test]
    fn a_missing_database_is_not_created() {
        let fixture = Fixture::new(ROOMY_LIMITS);
        fixture.import().unwrap();
        build_importer(&fixture.scratch).remove_database().unwrap();
        assert!(!fixture.scratch.path("runtime").exists());
        assert!(fixture.scratch.list_files().is_empty());
    }

    #[test]
    fn the_file_behind_a_link_is_removed() {
        let fixture = Fixture::new(ROOMY_LIMITS);
        let target_path = fixture.scratch.path("target");
        for should_import in [true, false] {
            write_database(&fixture.scratch, &[b"one"]);
            std::fs::rename(fixture.scratch.path(DATABASE), &target_path).unwrap();
            symlink(&target_path, fixture.scratch.path(DATABASE)).unwrap();
            if should_import {
                fixture.import().unwrap();
            } else {
                build_importer(&fixture.scratch).remove_database().unwrap();
            }
            assert!(!target_path.exists());
            std::fs::remove_file(fixture.scratch.path(DATABASE)).unwrap();
        }
    }

    #[test]
    fn the_path_is_taken_from_the_flags_the_program_prints() {
        let flags = b"version\t0.7.0\nconfig-path\t/a\ndb-path\t/b c/db\nmax-items\t750\n";
        assert_eq!(parse_path(flags), Some("/b c/db".into()));
        assert_eq!(parse_path(b"usage:\n"), None);
    }

    #[test]
    fn a_database_of_the_real_program_is_imported() {
        if !process::exists(PROGRAM) {
            return;
        }
        let fixture = Fixture::new(ROOMY_LIMITS);
        let path = fixture.scratch.path(DATABASE);
        let png = build_png(30, 20);
        for content in [&b"first"[..], &png, "zwölf\n".as_bytes()] {
            let mut child = Command::new(PROGRAM)
                .arg("-db-path")
                .arg(&path)
                .arg("store")
                .env("CLIPHIST_DB_PATH", &path)
                .env("XDG_CACHE_HOME", fixture.scratch.path("runtime"))
                .env("XDG_CONFIG_HOME", fixture.scratch.path("runtime"))
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(content).unwrap();
            assert!(child.wait().unwrap().success());
        }
        let database = Database {
            program: Path::new(PROGRAM),
            path,
        };
        database
            .move_into(&fixture.storage, &fixture.key_source, || true)
            .unwrap();
        assert_eq!(fixture.list(), ["zwölf", "png 30x20", "first"]);
        assert_eq!(fixture.read(0), "zwölf\n".as_bytes());
        assert_eq!(fixture.read(1), png);
        assert!(!has_database(&fixture.scratch));
    }
}
