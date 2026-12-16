use crate::commands::{self, Key};
use crate::pam::PAM_AUTH_ERR;
use crate::runner::CommandRunner;
use crate::{EncryptedHome, HomeError, Secret};

pub fn enroll_password(
    home: &EncryptedHome,
    runner: &dyn CommandRunner,
    key: &Key,
    password: &Secret,
) -> Result<(), HomeError> {
    let _lock = home.lock()?;
    let device = home.find_device()?;
    let output = runner.run(&commands::enroll(&device, key, password))?;
    if output.is_success {
        Ok(())
    } else {
        Err(HomeError::FailedEnrollment)
    }
}

pub fn change_password(
    home: &EncryptedHome,
    runner: &dyn CommandRunner,
    previous_password: Option<Secret>,
    password: Option<Secret>,
) -> Result<(), HomeError> {
    let Some(password) = password else {
        return Ok(());
    };
    // libpam runs this module even when pam_unix could not set the password.
    let output = runner.run(&commands::verify_password(home.user(), &password))?;
    if output.exit_code == Some(PAM_AUTH_ERR) {
        return Ok(());
    }
    if !output.is_success {
        return Err(HomeError::FailedEnrollment);
    }
    let previous_password = previous_password.ok_or(HomeError::FailedEnrollment)?;
    enroll_password(home, runner, &Key::Pin(previous_password), &password)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakes::{FakeMachine, make_secret};

    #[test]
    fn a_password_is_enrolled_once_it_is_the_login_password() {
        let failure = Err("FailedEnrollment".to_owned());
        for (previous_password, password, expected_result, expected_pin, expected_commands) in [
            (
                Some("old"),
                Some("new"),
                Ok(()),
                "new",
                "verify, enroll old",
            ),
            (
                Some("stale"),
                Some("new"),
                failure.clone(),
                "old",
                "verify, enroll stale",
            ),
            (None, Some("new"), failure, "old", "verify"),
            (Some("old"), Some("unset"), Ok(()), "old", "verify"),
            (Some("old"), None, Ok(()), "old", ""),
        ] {
            let machine = FakeMachine::new("old");
            machine.login_password.set("new");
            let result = change_password(
                &machine.home(),
                &machine,
                previous_password.map(make_secret),
                password.map(make_secret),
            );
            let result = result.map_err(|error| format!("{error:?}"));
            assert_eq!(result, expected_result);
            assert_eq!(*machine.pin.borrow(), expected_pin);
            assert_eq!(machine.take_commands().join(", "), expected_commands);
        }
    }

    #[test]
    fn a_password_that_cannot_be_verified_is_reported() {
        let machine = FakeMachine::new("old");
        machine.failing_command.set(Some("verify"));
        let secrets = ["old", "new"].map(|text| Some(make_secret(text)));
        let [previous_password, password] = secrets;
        let result = change_password(&machine.home(), &machine, previous_password, password);
        assert!(matches!(result, Err(HomeError::FailedEnrollment)));
    }
}
