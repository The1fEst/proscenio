use gtk4::prelude::*;
use gtk4::{gio, glib};
use std::path::{Path, PathBuf};

use super::Job;
use super::runner::build_shell_package_dir;
use crate::core::i18n::trf;

const REQUIRED_BYTES: u64 = 5 * 1024 * 1024 * 1024;
const ROOT_DIR: &str = "/";
const PACKAGE_CACHE_DIR: &str = "/var/cache/pacman/pkg";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LowSpace {
    path: PathBuf,
    free_bytes: u64,
}

impl LowSpace {
    pub fn describe(&self) -> String {
        let format_bytes = |bytes| glib::format_size_full(bytes, glib::FormatSizeFlags::IEC_UNITS);
        trf(
            "Not enough free space in %1: %2 free, %3 needed",
            &[
                &self.path.display().to_string(),
                &format_bytes(self.free_bytes),
                &format_bytes(REQUIRED_BYTES),
            ],
        )
    }
}

pub(super) fn check_disk_space(job: Job, has_aur_packages: bool) -> Option<LowSpace> {
    find_low_space(list_written_dirs(job, has_aur_packages), read_free_bytes)
}

fn list_written_dirs(job: Job, has_aur_packages: bool) -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from(ROOT_DIR), PathBuf::from(PACKAGE_CACHE_DIR)];
    if job == Job::Shell {
        dirs.push(build_shell_package_dir());
    }
    if has_aur_packages {
        dirs.push(glib::user_cache_dir());
    }
    dirs
}

fn find_low_space(
    dirs: Vec<PathBuf>,
    read_free_bytes: impl Fn(&Path) -> Option<u64>,
) -> Option<LowSpace> {
    dirs.into_iter().find_map(|path| {
        let free_bytes = read_free_bytes(&path).filter(|bytes| *bytes < REQUIRED_BYTES)?;
        Some(LowSpace { path, free_bytes })
    })
}

fn read_free_bytes(path: &Path) -> Option<u64> {
    let existing_dir = path.ancestors().find(|ancestor| ancestor.exists())?;
    let attribute = gio::FILE_ATTRIBUTE_FILESYSTEM_FREE;
    let info = gio::File::for_path(existing_dir)
        .query_filesystem_info(attribute, gio::Cancellable::NONE)
        .ok()?;
    info.has_attribute(attribute)
        .then(|| info.attribute_uint64(attribute))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_checks_the_filesystems_it_writes_to() {
        let system_dirs = [PathBuf::from("/"), PathBuf::from("/var/cache/pacman/pkg")];
        let cases = [
            (Job::System, false, vec![]),
            (Job::System, true, vec![glib::user_cache_dir()]),
            (Job::Install, false, vec![]),
            (Job::Install, true, vec![glib::user_cache_dir()]),
            (Job::Shell, false, vec![build_shell_package_dir()]),
        ];
        for (job, has_aur_packages, further_dirs) in cases {
            let expected_dirs = [system_dirs.to_vec(), further_dirs].concat();
            assert_eq!(list_written_dirs(job, has_aur_packages), expected_dirs);
        }
    }

    #[test]
    fn a_job_is_blocked_only_by_a_readable_filesystem_below_the_limit() {
        let build_low_space = |path: &str, free_bytes| {
            Some(LowSpace {
                path: PathBuf::from(path),
                free_bytes,
            })
        };
        let short_bytes = REQUIRED_BYTES - 1;
        let cases = [
            ([Some(REQUIRED_BYTES), Some(u64::MAX)], None),
            (
                [Some(short_bytes), Some(u64::MAX)],
                build_low_space("/a", short_bytes),
            ),
            ([Some(u64::MAX), Some(0)], build_low_space("/b", 0)),
            ([None, None], None),
            (
                [None, Some(short_bytes)],
                build_low_space("/b", short_bytes),
            ),
        ];
        for (index, (free_bytes, expected_low_space)) in cases.into_iter().enumerate() {
            let low_space = find_low_space(vec!["/a".into(), "/b".into()], |path| {
                free_bytes[usize::from(path == Path::new("/b"))]
            });
            assert_eq!(low_space, expected_low_space, "case {index}");
        }
    }

    #[test]
    fn a_directory_still_to_be_made_reads_the_filesystem_it_will_be_on() {
        let missing_dir = std::env::temp_dir().join("proscenio-missing/build");
        assert!(read_free_bytes(&missing_dir).is_some());
    }
}
