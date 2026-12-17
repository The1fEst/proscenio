use std::process::ExitCode;
use std::time::{Duration, Instant};

use pam_proscenio_home::account::find_by_uid;
use pam_proscenio_home::holders::SystemHolderTerminator;
use pam_proscenio_home::runner::SystemRunner;
use pam_proscenio_home::volume::close_home;
use pam_proscenio_home::{EncryptedHome, HomeError, SystemPaths};

// Shorter than TimeoutStopSec= of user-runtime-dir@.service.
const CLOSING_TIMEOUT: Duration = Duration::from_secs(235);

fn main() -> ExitCode {
    let deadline = Instant::now() + CLOSING_TIMEOUT;
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let uid = match arguments.as_slice() {
        [command, uid] if command == "close" => uid.parse().ok(),
        _ => None,
    };
    let Some(uid) = uid else {
        eprintln!("usage: proscenio-encrypted-home close UID");
        return ExitCode::from(2);
    };
    match close_home_by_uid(uid, deadline) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("The encrypted home of user {uid} could not be closed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn close_home_by_uid(uid: u32, deadline: Instant) -> Result<(), HomeError> {
    let Some(account) = find_by_uid(uid)? else {
        return Ok(());
    };
    let Some(home) = EncryptedHome::find(SystemPaths::default(), account)? else {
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
