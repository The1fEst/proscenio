use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use pam_proscenio_home::account::find_by_uid;
use pam_proscenio_home::holders::SystemHolderTerminator;
use pam_proscenio_home::logout::{DirectoryWatcher, SESSION_DIRECTORY, watch};
use pam_proscenio_home::runner::SystemRunner;
use pam_proscenio_home::volume::close_home;
use pam_proscenio_home::{EncryptedHome, HomeError, SystemPaths};

// Shorter than TimeoutStopSec= of user-runtime-dir@.service.
const CLOSING_TIMEOUT: Duration = Duration::from_secs(235);

fn main() -> ExitCode {
    let deadline = Instant::now() + CLOSING_TIMEOUT;
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (command, uid) = match arguments.as_slice() {
        [command, uid] => (command.as_str(), uid.parse().ok()),
        _ => ("", None),
    };
    let (result, failure) = match (command, uid) {
        ("close", Some(uid)) => (close_home_by_uid(uid, deadline), "could not be closed"),
        ("watch", Some(uid)) => (watch_logout_by_uid(uid), "is not watched for a logout"),
        _ => {
            eprintln!("usage: proscenio-encrypted-home close|watch UID");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!(
                "The encrypted home of user {} {failure}: {error}",
                uid.unwrap_or_default()
            );
            ExitCode::FAILURE
        }
    }
}

fn find_home_by_uid(uid: u32) -> Result<Option<EncryptedHome>, HomeError> {
    match find_by_uid(uid)? {
        Some(account) => EncryptedHome::find(SystemPaths::default(), account),
        None => Ok(None),
    }
}

fn close_home_by_uid(uid: u32, deadline: Instant) -> Result<(), HomeError> {
    let Some(home) = find_home_by_uid(uid)? else {
        return Ok(());
    };
    std::env::set_current_dir("/")?;
    let on_message = |text: &str| eprintln!("{text}");
    close_home(
        &home,
        &SystemRunner::with_deadline(&on_message, deadline),
        &mut SystemHolderTerminator::new(&on_message, deadline),
    )
}

fn watch_logout_by_uid(uid: u32) -> Result<(), HomeError> {
    if find_home_by_uid(uid)?.is_none() {
        return Ok(());
    }
    let mut watcher = DirectoryWatcher::new(Path::new(SESSION_DIRECTORY))?;
    let on_message = |text: &str| eprintln!("{text}");
    let runner = SystemRunner::new(&|_| {});
    Err(watch(uid, &runner, &mut watcher, &on_message).into())
}
