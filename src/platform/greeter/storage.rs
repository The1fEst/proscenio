use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub const ROOT: &str = "/var/lib/proscenio/greeter";
pub const STATE_ROOT: &str = "/var/lib/proscenio/greeter-state";
pub const IMAGE_LIMIT_BYTES: usize = 64 * 1024 * 1024;
const DIRECTORY_MODE: u32 = 0o755;
const FILE_MODE: u32 = 0o644;
const O_NONBLOCK: i32 = 0o4000;
#[cfg(target_arch = "x86_64")]
const O_NOFOLLOW: i32 = 0o400000;
#[cfg(target_arch = "aarch64")]
const O_NOFOLLOW: i32 = 0o100000;

pub struct ExportWriter {
    directory: PathBuf,
}

impl ExportWriter {
    pub fn open(root: &Path, user_name: &str) -> io::Result<Self> {
        let directory = root.join(user_name);
        match fs::create_dir(&directory) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        let metadata = fs::symlink_metadata(&directory)?;
        if !metadata.is_dir() || metadata.uid() != read_own_uid()? {
            return Err(refuse(&directory, "it does not belong to this user"));
        }
        fs::set_permissions(&directory, Permissions::from_mode(DIRECTORY_MODE))?;
        Ok(ExportWriter { directory })
    }

    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.directory.join(name)).ok()
    }

    pub fn has(&self, name: &str) -> bool {
        self.directory.join(name).exists()
    }

    pub fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let staging_path = self
            .directory
            .join(format!("{name}.{}.part", std::process::id()));
        let mut file = File::create(&staging_path)?;
        file.set_permissions(Permissions::from_mode(FILE_MODE))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(staging_path, self.directory.join(name))
    }

    pub fn remove_except(&self, kept_names: &[&str]) -> io::Result<()> {
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            let is_kept = kept_names.iter().any(|name| entry.file_name() == *name);
            if !is_kept && entry.file_type()?.is_file() {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }
}

pub struct ExportReader {
    directory: File,
    uid: u32,
}

impl ExportReader {
    pub fn open(root: &Path, user_name: &str, uid: u32) -> io::Result<Self> {
        let path = root.join(user_name);
        let directory = open_untrusted(&path)?;
        let metadata = directory.metadata()?;
        if !metadata.is_dir() || metadata.uid() != uid {
            return Err(refuse(&path, "it is not a directory of that user"));
        }
        Ok(ExportReader { directory, uid })
    }

    pub fn read(&self, name: &str, limit_bytes: u64) -> io::Result<Vec<u8>> {
        // Going through the descriptor keeps a directory swapped after the check out of reach.
        let path =
            PathBuf::from(format!("/proc/self/fd/{}", self.directory.as_raw_fd())).join(name);
        let file = open_untrusted(&path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.uid() != self.uid {
            return Err(refuse(Path::new(name), "it is not a file of that user"));
        }
        let mut bytes = Vec::new();
        file.take(limit_bytes + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit_bytes {
            return Err(refuse(Path::new(name), "it is too large"));
        }
        Ok(bytes)
    }
}

fn open_untrusted(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK)
        .open(path)
}

fn read_own_uid() -> io::Result<u32> {
    Ok(fs::metadata("/proc/self")?.uid())
}

fn refuse(path: &Path, reason: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{}: {reason}", path.display()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixListener;

    const USER_NAME: &str = "mia";
    const LIMIT_BYTES: u64 = 8;

    struct TemporaryRoot(PathBuf);

    impl TemporaryRoot {
        fn create(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("proscenio-greeter-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            TemporaryRoot(path)
        }

        fn open_reader(&self) -> io::Result<ExportReader> {
            ExportReader::open(&self.0, USER_NAME, read_own_uid().unwrap())
        }
    }

    impl Drop for TemporaryRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_export_is_readable_by_everyone_and_keeps_only_named_files() {
        let root = TemporaryRoot::create("write");
        let writer = ExportWriter::open(&root.0, USER_NAME).unwrap();
        for (name, bytes) in [("old", b"1"), ("kept", b"2"), ("kept", b"3")] {
            writer.write(name, bytes).unwrap();
        }
        writer.remove_except(&["kept"]).unwrap();
        assert!(writer.has("kept"));
        assert!(!writer.has("old"));
        let directory = root.0.join(USER_NAME);
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&directory), DIRECTORY_MODE);
        assert_eq!(mode(&directory.join("kept")), FILE_MODE);
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        let reader = root.open_reader().unwrap();
        assert_eq!(reader.read("kept", LIMIT_BYTES).unwrap(), b"3");
    }

    #[test]
    fn nothing_is_exported_without_the_shared_directory_or_through_a_symlink() {
        let root = TemporaryRoot::create("refuse");
        assert!(ExportWriter::open(&root.0.join("missing"), USER_NAME).is_err());
        let target = root.0.join("target");
        fs::create_dir(&target).unwrap();
        symlink(&target, root.0.join(USER_NAME)).unwrap();
        assert!(ExportWriter::open(&root.0, USER_NAME).is_err());
        assert!(root.open_reader().is_err());
    }

    #[test]
    fn only_small_regular_files_are_read() {
        let root = TemporaryRoot::create("hostile");
        let directory = root.0.join(USER_NAME);
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("fitting"), [7; LIMIT_BYTES as usize]).unwrap();
        fs::write(directory.join("large"), [7; LIMIT_BYTES as usize + 1]).unwrap();
        fs::create_dir(directory.join("folder")).unwrap();
        symlink(directory.join("fitting"), directory.join("link")).unwrap();
        let _listener = UnixListener::bind(directory.join("socket")).unwrap();
        let is_fifo_made = std::process::Command::new("mkfifo")
            .arg(directory.join("fifo"))
            .status()
            .unwrap()
            .success();
        assert!(is_fifo_made);
        let reader = root.open_reader().unwrap();
        assert_eq!(reader.read("fitting", LIMIT_BYTES).unwrap().len(), 8);
        for name in ["large", "folder", "link", "socket", "fifo", "missing"] {
            assert!(reader.read(name, LIMIT_BYTES).is_err(), "{name}");
        }
    }

    #[test]
    fn a_directory_or_file_of_another_account_is_refused() {
        let root = TemporaryRoot::create("owner");
        let directory = root.0.join(USER_NAME);
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("file"), b"1").unwrap();
        let own_uid = read_own_uid().unwrap();
        assert!(ExportReader::open(&root.0, USER_NAME, own_uid + 1).is_err());
        let foreign_reader = ExportReader {
            directory: File::open(&directory).unwrap(),
            uid: own_uid + 1,
        };
        assert!(foreign_reader.read("file", LIMIT_BYTES).is_err());
    }
}
