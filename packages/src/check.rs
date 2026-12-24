use alpm::Alpm;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use crate::errors::{describe_path_error, format_error};
use crate::handle::{ALPM_LOCK, open_alpm};

const CHECK_LOCK_TIMEOUT: Duration = Duration::from_secs(120);
const CHECK_LOCK_RETRY_DELAY: Duration = Duration::from_millis(250);
const CHECK_LOCK: &str = "proscenio-check.lock";
const SERVER_RECORD: &str = "servers";

fn lock_check_database(db_path: &Path) -> Result<std::fs::File, String> {
    let lock_file = std::fs::File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(db_path.join(CHECK_LOCK))
        .map_err(format_error)?;
    let deadline = std::time::Instant::now() + CHECK_LOCK_TIMEOUT;
    loop {
        match lock_file.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(CHECK_LOCK_RETRY_DELAY);
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err("another check or plan is still running".to_owned());
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(format_error(error)),
        }
    }
    match std::fs::remove_file(db_path.join(ALPM_LOCK)) {
        Ok(()) => Ok(lock_file),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(lock_file),
        Err(error) => Err(format_error(error)),
    }
}

pub fn open_private_alpm(db_path: &str) -> Result<(std::fs::File, Alpm), String> {
    let lock_file = lock_check_database(Path::new(db_path))?;
    let mut alpm = open_alpm(Some(db_path))?;
    alpm.set_sandbox_user(None::<&str>).map_err(format_error)?;
    alpm.set_disable_sandbox_filesystem(true);
    alpm.set_disable_sandbox_syscalls(true);
    Ok((lock_file, alpm))
}

pub fn refresh_databases(alpm: &mut Alpm, db_path: &Path) -> Result<(), String> {
    let record_path = db_path.join(SERVER_RECORD);
    let servers = list_servers(alpm);
    let is_forced = std::fs::read_to_string(&record_path).ok().as_ref() != Some(&servers);
    if is_forced {
        // The old record must not outlive a forced download that fails after replacing some copies.
        match std::fs::remove_file(&record_path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(describe_path_error(&record_path, error));
            }
            _ => {}
        }
    }
    alpm.syncdbs_mut().update(is_forced).map_err(format_error)?;
    if is_forced && let Err(error) = std::fs::write(&record_path, servers) {
        eprintln!("warning: {}", describe_path_error(&record_path, error));
    }
    Ok(())
}

fn list_servers(alpm: &Alpm) -> String {
    let mut lines: Vec<String> = alpm
        .syncdbs()
        .iter()
        .flat_map(|database| {
            database
                .servers()
                .iter()
                .map(move |server| format!("{} {server}\n", database.name()))
        })
        .collect();
    lines.sort_unstable();
    lines.concat()
}

pub fn check(db_path: &str) -> Result<(), String> {
    let (_lock_file, mut alpm) = open_private_alpm(db_path)?;
    refresh_databases(&mut alpm, Path::new(db_path))?;
    let ignored_packages: Vec<String> = alpm.ignorepkgs().iter().map(str::to_owned).collect();
    let mut stdout = std::io::stdout().lock();
    for package in alpm.localdb().pkgs() {
        let Some(sync_package) = package.sync_new_version(alpm.syncdbs()) else {
            continue;
        };
        if ignored_packages.iter().any(|name| name == package.name()) {
            continue;
        }
        writeln!(
            stdout,
            "{}",
            format_check_line(
                package.name(),
                package.version().as_str(),
                sync_package.version().as_str(),
                sync_package.url()
            )
        )
        .map_err(format_error)?;
    }
    Ok(())
}

fn format_check_line(name: &str, from: &str, to: &str, url: Option<&str>) -> String {
    match url.filter(|url| !url.is_empty()) {
        Some(url) => format!("{name} {from} -> {to}\t{url}"),
        None => format!("{name} {from} -> {to}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alpm::SigLevel;
    use std::path::PathBuf;

    struct Repository {
        root: PathBuf,
    }

    impl Repository {
        fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("proscenio-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("database/sync")).unwrap();
            Repository { root }
        }

        fn db_path(&self) -> PathBuf {
            self.root.join("database")
        }

        fn publish(&self, mirror: &str, content: &str, age: Duration) -> String {
            let folder = self.root.join(mirror);
            std::fs::create_dir_all(&folder).unwrap();
            let database = folder.join("test.db");
            std::fs::write(&database, content).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&database)
                .unwrap()
                .set_modified(std::time::SystemTime::now() - age)
                .unwrap();
            format!("file://{}", folder.display())
        }

        fn refresh(&self, servers: &[&str]) -> Result<(), String> {
            let db_path = self.db_path();
            let mut alpm = Alpm::new("/", db_path.to_str().unwrap()).unwrap();
            let database = alpm.register_syncdb_mut("test", SigLevel::NONE).unwrap();
            for server in servers {
                database.add_server(*server).unwrap();
            }
            refresh_databases(&mut alpm, &db_path)
        }

        fn read_copy(&self) -> Option<String> {
            std::fs::read_to_string(self.db_path().join("sync/test.db")).ok()
        }
    }

    impl Drop for Repository {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    const HOUR: Duration = Duration::from_secs(3600);

    #[test]
    fn another_server_replaces_the_databases_with_its_older_ones() {
        let repository = Repository::new("server");
        let newer_server = repository.publish("newer", "newer", HOUR);
        let older_server = repository.publish("older", "older", HOUR * 2);

        let first_result = repository.refresh(&[&newer_server]);
        let first_copy = repository.read_copy();
        let second_result = repository.refresh(&[&older_server]);

        assert_eq!(first_result, Ok(()));
        assert_eq!(first_copy.as_deref(), Some("newer"));
        assert_eq!(second_result, Ok(()));
        assert_eq!(repository.read_copy().as_deref(), Some("older"));
    }

    #[test]
    fn the_same_servers_in_another_order_keep_the_newer_databases() {
        let repository = Repository::new("order");
        let newer_server = repository.publish("newer", "newer", HOUR);
        let older_server = repository.publish("older", "older", HOUR * 2);

        let first_result = repository.refresh(&[&newer_server, &older_server]);
        let second_result = repository.refresh(&[&older_server, &newer_server]);

        assert_eq!(first_result, Ok(()));
        assert_eq!(second_result, Ok(()));
        assert_eq!(repository.read_copy().as_deref(), Some("newer"));
    }

    #[test]
    fn databases_without_a_record_of_their_servers_are_downloaded_anew() {
        let repository = Repository::new("unrecorded");
        let older_server = repository.publish("older", "older", HOUR * 2);
        std::fs::write(repository.db_path().join("sync/test.db"), "newer").unwrap();

        let result = repository.refresh(&[&older_server]);

        assert_eq!(result, Ok(()));
        assert_eq!(repository.read_copy().as_deref(), Some("older"));
    }

    #[test]
    fn a_failed_download_is_forced_again_even_from_the_recorded_server() {
        let repository = Repository::new("failed");
        let server = repository.publish("mirror", "first", HOUR);
        let missing_server = format!("file://{}", repository.root.join("missing").display());

        let first_result = repository.refresh(&[&server]);
        let failed_result = repository.refresh(&[&missing_server]);
        repository.publish("mirror", "earlier", HOUR * 2);
        let last_result = repository.refresh(&[&server]);

        assert_eq!(first_result, Ok(()));
        assert!(failed_result.is_err(), "{failed_result:?}");
        assert_eq!(last_result, Ok(()));
        assert_eq!(repository.read_copy().as_deref(), Some("earlier"));
    }

    #[test]
    fn a_check_line_ends_with_the_upstream_url_after_a_tab_when_there_is_one() {
        assert_eq!(
            format_check_line("linux", "7.2.9-1", "7.2.10-1", Some("https://kernel.org")),
            "linux 7.2.9-1 -> 7.2.10-1\thttps://kernel.org"
        );
        assert_eq!(
            format_check_line("linux", "7.2.9-1", "7.2.10-1", None),
            "linux 7.2.9-1 -> 7.2.10-1"
        );
        assert_eq!(
            format_check_line("linux", "7.2.9-1", "7.2.10-1", Some("")),
            "linux 7.2.9-1 -> 7.2.10-1"
        );
    }

    #[test]
    fn a_check_holds_its_database_and_clears_a_lock_a_stopped_check_left() {
        let db_path = std::env::temp_dir().join(format!("proscenio-pacman-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&db_path);
        std::fs::create_dir_all(&db_path).unwrap();
        std::fs::write(db_path.join(ALPM_LOCK), "").unwrap();
        let lock_file = lock_check_database(&db_path);
        let has_alpm_lock = db_path.join(ALPM_LOCK).exists();
        let other_file = std::fs::File::open(db_path.join(CHECK_LOCK));
        let is_locked_while_held = other_file
            .as_ref()
            .is_ok_and(|file| file.try_lock().is_err());
        drop(lock_file);
        let free_deadline = std::time::Instant::now() + Duration::from_secs(5);
        let is_free_after = other_file.is_ok_and(|file| {
            while file.try_lock().is_err() {
                if std::time::Instant::now() >= free_deadline {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            true
        });
        std::fs::remove_dir_all(&db_path).unwrap();
        assert!(!has_alpm_lock);
        assert!(is_locked_while_held);
        assert!(is_free_after);
    }
}
