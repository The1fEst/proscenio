use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::account::Account;

const MAX_USER_NAME_LENGTH: usize = 64;
const UUID_LENGTH: usize = 36;
const UUID_DASH_INDEXES: [usize; 4] = [8, 13, 18, 23];
const MAX_CONFIGURATION_SIZE: u64 = 64;
// These have a device number of their own instead of the partition's.
const FILE_SYSTEMS_WITH_VIRTUAL_DEVICES: [&[u8]; 2] = [b"btrfs", b"bcachefs"];

pub struct SystemPaths {
    pub configuration_directory: PathBuf,
    pub device_directory: PathBuf,
    pub mapping_directory: PathBuf,
    pub mount_table: PathBuf,
    pub lock_directory: PathBuf,
}

impl Default for SystemPaths {
    fn default() -> Self {
        Self {
            configuration_directory: "/etc/proscenio/homes".into(),
            device_directory: "/dev/disk/by-uuid".into(),
            mapping_directory: "/dev/mapper".into(),
            mount_table: "/proc/self/mountinfo".into(),
            lock_directory: "/run".into(),
        }
    }
}

#[derive(Debug)]
pub enum HomeError {
    InvalidConfiguration,
    UnsupportedUserName,
    UnsupportedDirectory,
    MissingDevice,
    FailedAttach,
    FailedMount,
    FailedUnmount,
    FailedDetach,
    FailedEnrollment,
    System(io::Error),
}

impl fmt::Display for HomeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::InvalidConfiguration => "the file in /etc/proscenio/homes holds no LUKS UUID",
            Self::UnsupportedUserName => "the user name is not supported",
            Self::UnsupportedDirectory => "the path of the home directory is not supported",
            Self::MissingDevice => "its partition is missing",
            Self::FailedAttach => "its partition could not be opened",
            Self::FailedMount => "it could not be mounted",
            Self::FailedUnmount => "it could not be unmounted",
            Self::FailedDetach => "its partition could not be locked",
            Self::FailedEnrollment => "the password could not be enrolled",
            Self::System(error) => return error.fmt(formatter),
        };
        formatter.write_str(text)
    }
}

impl From<io::Error> for HomeError {
    fn from(error: io::Error) -> Self {
        Self::System(error)
    }
}

pub struct EncryptedHome {
    paths: SystemPaths,
    user: String,
    uid: u32,
    mount_point: String,
}

impl EncryptedHome {
    pub fn find(paths: SystemPaths, account: Account) -> Result<Option<Self>, HomeError> {
        if account.name.is_empty() || account.name.contains('/') {
            return Ok(None);
        }
        if !paths
            .configuration_directory
            .join(&account.name)
            .try_exists()?
        {
            return Ok(None);
        }
        if !is_valid_user_name(&account.name) {
            return Err(HomeError::UnsupportedUserName);
        }
        Ok(Some(Self {
            paths,
            user: account.name,
            uid: account.uid,
            mount_point: account.home_directory,
        }))
    }

    pub fn user(&self) -> &str {
        &self.user
    }

    pub fn uid(&self) -> u32 {
        self.uid
    }

    pub fn mapping_name(&self) -> String {
        format!("home-{}", self.user)
    }

    pub fn has_mapping(&self) -> io::Result<bool> {
        self.mapping_path().try_exists()
    }

    pub fn find_device(&self) -> Result<PathBuf, HomeError> {
        let mut text = String::new();
        File::open(self.paths.configuration_directory.join(&self.user))?
            .take(MAX_CONFIGURATION_SIZE)
            .read_to_string(&mut text)
            .map_err(|error| match error.kind() {
                io::ErrorKind::InvalidData => HomeError::InvalidConfiguration,
                _ => HomeError::System(error),
            })?;
        let uuid = text.trim_ascii_end();
        if !is_uuid(uuid) {
            return Err(HomeError::InvalidConfiguration);
        }
        let device = self.paths.device_directory.join(uuid.to_ascii_lowercase());
        if device.try_exists()? {
            Ok(device)
        } else {
            Err(HomeError::MissingDevice)
        }
    }

    pub fn mount_point(&self) -> &str {
        &self.mount_point
    }

    pub fn mount_unit(&self) -> Result<String, HomeError> {
        format_mount_unit(&self.mount_point).ok_or(HomeError::UnsupportedDirectory)
    }

    pub fn is_mounted(&self) -> io::Result<bool> {
        if !self.has_mapping()? {
            return Ok(false);
        }
        let mapping = fs::canonicalize(self.mapping_path())?;
        let mount_point = self.mount_point.trim_end_matches('/').as_bytes();
        let table = fs::read(&self.paths.mount_table)?;
        Ok(parse_mounts(&table).any(|mount| {
            mount.mount_point == mount_point
                && std::str::from_utf8(mount.source)
                    .is_ok_and(|source| is_same_file(Path::new(source), &mapping))
        }))
    }

    pub fn find_mount_point(&self, ignored_mount_points: &[String]) -> io::Result<Option<String>> {
        let mapping = self.find_mapping()?;
        let table = fs::read(&self.paths.mount_table)?;
        Ok(parse_mounts(&table)
            .filter(|mount| mapping.contains(mount))
            .map(|mount| decode_mount_point(mount.mount_point))
            .find(|mount_point| !ignored_mount_points.contains(mount_point)))
    }

    pub(crate) fn find_mapping(&self) -> io::Result<Mapping> {
        let path = fs::canonicalize(self.mapping_path())?;
        let number = fs::metadata(&path)?.rdev();
        Ok(Mapping {
            path,
            device: DeviceNumber {
                major: libc::major(number),
                minor: libc::minor(number),
            },
        })
    }

    pub fn lock(&self) -> io::Result<File> {
        let file = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(
                self.paths
                    .lock_directory
                    .join(format!("proscenio-home-{}.lock", self.user)),
            )?;
        loop {
            match file.lock() {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
                Ok(()) => return Ok(file),
            }
        }
    }

    fn mapping_path(&self) -> PathBuf {
        self.paths.mapping_directory.join(self.mapping_name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct DeviceNumber {
    pub major: u32,
    pub minor: u32,
}

impl DeviceNumber {
    pub fn parse(text: &[u8], radix: u32) -> Option<Self> {
        let (major, minor) = std::str::from_utf8(text).ok()?.split_once(':')?;
        Some(Self {
            major: u32::from_str_radix(major, radix).ok()?,
            minor: u32::from_str_radix(minor, radix).ok()?,
        })
    }
}

pub(crate) struct Mapping {
    path: PathBuf,
    device: DeviceNumber,
}

impl Mapping {
    // Any user can name any source for a FUSE mount.
    pub fn contains(&self, mount: &Mount) -> bool {
        (mount.device == self.device
            || FILE_SYSTEMS_WITH_VIRTUAL_DEVICES.contains(&mount.file_system))
            && std::str::from_utf8(mount.source)
                .is_ok_and(|source| is_same_file(Path::new(source), &self.path))
    }
}

pub(crate) struct Mount<'a> {
    pub id: u64,
    pub parent_id: u64,
    pub device: DeviceNumber,
    pub mount_point: &'a [u8],
    file_system: &'a [u8],
    source: &'a [u8],
}

pub(crate) fn parse_mounts(table: &[u8]) -> impl Iterator<Item = Mount<'_>> {
    table.split(|byte| *byte == b'\n').filter_map(parse_mount)
}

fn parse_mount(line: &[u8]) -> Option<Mount<'_>> {
    let mut fields = line.split(|byte| *byte == b' ');
    let id = parse_number(fields.next()?)?;
    let parent_id = parse_number(fields.next()?)?;
    let device = DeviceNumber::parse(fields.next()?, 10)?;
    let mount_point = fields.nth(1)?;
    let mut fields = fields.skip_while(|field| *field != b"-").skip(1);
    Some(Mount {
        id,
        parent_id,
        device,
        mount_point,
        file_system: fields.next()?,
        source: fields.next()?,
    })
}

pub(crate) fn parse_number(text: &[u8]) -> Option<u64> {
    std::str::from_utf8(text).ok()?.parse().ok()
}

fn decode_mount_point(text: &[u8]) -> String {
    String::from_utf8_lossy(text)
        .replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

fn is_same_file(path: &Path, canonical_path: &Path) -> bool {
    fs::canonicalize(path).is_ok_and(|path| path == canonical_path)
}

fn is_valid_user_name(name: &str) -> bool {
    name.len() <= MAX_USER_NAME_LENGTH
        && name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
}

fn is_uuid(text: &str) -> bool {
    text.len() == UUID_LENGTH
        && text.bytes().enumerate().all(|(index, byte)| {
            if UUID_DASH_INDEXES.contains(&index) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn format_mount_unit(directory: &str) -> Option<String> {
    let path = directory.strip_prefix('/')?.trim_end_matches('/');
    if path
        .split('/')
        .any(|component| matches!(component, "" | "." | ".."))
    {
        return None;
    }
    let mut unit = String::new();
    for (index, letter) in path.chars().enumerate() {
        match letter {
            '/' => unit.push('-'),
            '-' => unit.push_str("\\x2d"),
            '.' if index == 0 => unit.push_str("\\x2e"),
            '.' | '_' => unit.push(letter),
            _ if letter.is_ascii_alphanumeric() => unit.push(letter),
            _ => return None,
        }
    }
    unit.push_str(".mount");
    Some(unit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakes::{FakeMachine, UUID};
    use std::time::{Duration, Instant};

    #[test]
    fn only_configured_users_with_a_plain_name_have_an_encrypted_home() {
        let machine = FakeMachine::new("hunter2");
        machine.configure("bea@corp", UUID);
        machine.configure(".bea", UUID);
        let results = [
            "bea",
            "ann",
            "",
            "../homes/bea",
            "bea\n",
            "bea@corp",
            ".bea",
        ]
        .map(|user| match machine.find_home(user) {
            Ok(home) => home.is_some().to_string(),
            Err(error) => format!("{error:?}"),
        });
        let name_error = "UnsupportedUserName";
        assert_eq!(
            results,
            [
                "true", "false", "false", "false", "false", name_error, name_error
            ]
        );
    }

    #[test]
    fn the_configuration_holds_one_uuid_and_nothing_else() {
        let machine = FakeMachine::new("hunter2");
        let describe = |text: &str| {
            machine.configure("bea", text);
            match machine.home().find_device() {
                Ok(device) => device.file_name().unwrap().to_str().unwrap().to_owned(),
                Err(error) => format!("{error:?}"),
            }
        };
        for (text, expected) in [
            (UUID.to_owned(), UUID),
            (format!("{}\n", UUID.to_uppercase()), UUID),
            (String::new(), "InvalidConfiguration"),
            (format!("{UUID}\n{UUID}\n"), "InvalidConfiguration"),
            (format!("../{}", &UUID[3..]), "InvalidConfiguration"),
            (UUID.replace('-', "0"), "InvalidConfiguration"),
            (UUID.replace('1', "2"), "MissingDevice"),
        ] {
            assert_eq!(describe(&text), expected, "{text:?}");
        }
    }

    #[test]
    fn mount_units_are_named_the_way_systemd_names_them() {
        for (directory, expected) in [
            ("/home/bea", Some("home-bea.mount")),
            ("/home/bea/", Some("home-bea.mount")),
            ("/home/a-b", Some("home-a\\x2db.mount")),
            ("/home/a.b_c", Some("home-a.b_c.mount")),
            ("/.home/bea", Some("\\x2ehome-bea.mount")),
            ("/", None),
            ("", None),
            ("home/bea", None),
            ("/home//bea", None),
            ("/home/../bea", None),
            ("/home/b ea", None),
        ] {
            assert_eq!(
                format_mount_unit(directory).as_deref(),
                expected,
                "{directory}"
            );
        }
    }

    #[test]
    fn a_home_is_mounted_when_its_mapping_is_mounted_on_it() {
        let machine = FakeMachine::new("hunter2");
        let home = machine.home();
        machine.mount("/home/bea", "home-bea");
        assert!(!home.is_mounted().unwrap());
        machine.create_mapping();
        assert!(home.is_mounted().unwrap());
        assert!(
            machine
                .find_home_at("bea", "/home/bea/")
                .unwrap()
                .unwrap()
                .is_mounted()
                .unwrap()
        );
        machine.mount("/mnt", "home-bea");
        assert!(!home.is_mounted().unwrap());
        machine.mount("/home/bea", "home-ann");
        assert!(!home.is_mounted().unwrap());
    }

    #[test]
    fn the_lock_excludes_a_second_login() {
        let machine = FakeMachine::new("hunter2");
        let home = machine.home();
        let lock = home.lock().unwrap();
        let path = home.paths.lock_directory.join("proscenio-home-bea.lock");
        assert!(File::open(&path).unwrap().try_lock().is_err());
        drop(lock);
        // A child of another test has the lock too until it starts its program.
        let deadline = Instant::now() + Duration::from_secs(20);
        while File::open(&path).unwrap().try_lock().is_err() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }
}
