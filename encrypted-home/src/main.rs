use std::process::ExitCode;

use pam_proscenio_home::account::find_by_uid;
use pam_proscenio_home::runner::SystemRunner;
use pam_proscenio_home::volume::close_home;
use pam_proscenio_home::{EncryptedHome, HomeError, SystemPaths};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let uid = match arguments.as_slice() {
        [command, uid] if command == "close" => uid.parse().ok(),
        _ => None,
    };
    let Some(uid) = uid else {
        eprintln!("usage: proscenio-encrypted-home close UID");
        return ExitCode::from(2);
    };
    match close_home_by_uid(uid) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("The encrypted home of user {uid} could not be closed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn close_home_by_uid(uid: u32) -> Result<(), HomeError> {
    let Some(account) = find_by_uid(uid)? else {
        return Ok(());
    };
    let Some(home) = EncryptedHome::find(SystemPaths::default(), account)? else {
        return Ok(());
    };
    let on_failure = |text: &str| eprintln!("{text}");
    close_home(&home, &SystemRunner::new(&on_failure))
}
