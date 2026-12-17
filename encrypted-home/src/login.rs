use std::io;

use crate::commands::{self, Key};
use crate::enrollment::enroll_password;
use crate::logout::format_watcher_unit;
use crate::recovery_key;
use crate::runner::CommandRunner;
use crate::volume::close_volume;
use crate::{EncryptedHome, HomeError, Secret};

const MAX_PROMPT_COUNT: usize = 3;

pub trait Conversation {
    fn ask_secret(&mut self, prompt: &str) -> Option<Secret>;
    fn show_error(&mut self, text: &str);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenOutcome {
    AlreadyOpen,
    Opened,
}

#[derive(Debug)]
pub enum LoginError {
    Denied,
    Home(HomeError),
}

impl<T: Into<HomeError>> From<T> for LoginError {
    fn from(error: T) -> Self {
        Self::Home(error.into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    MissingPassword,
    WrongPassword,
    WrongRecoveryKey,
    LockedTpm,
    UnusableTpm,
}

impl Refusal {
    fn classify(errors: &str) -> Self {
        if errors.contains("dictionary attack") {
            Self::LockedTpm
        } else if errors.contains("Bad password.") || errors.contains("Bad PIN.") {
            Self::WrongPassword
        } else {
            Self::UnusableTpm
        }
    }

    fn message(self) -> Option<&'static str> {
        match self {
            Self::MissingPassword => None,
            Self::WrongPassword => Some("This password does not open your encrypted home."),
            Self::WrongRecoveryKey => Some("This recovery key does not open your encrypted home."),
            Self::LockedTpm => Some(
                "The TPM is locked after too many wrong passwords. Until it \
                 unlocks, only the recovery key opens your encrypted home.",
            ),
            Self::UnusableTpm => Some("The TPM could not open your encrypted home."),
        }
    }

    fn prompt(self) -> &'static str {
        match self {
            Self::MissingPassword => "Password or recovery key: ",
            Self::LockedTpm => "Recovery key: ",
            _ => "Previous password or recovery key: ",
        }
    }
}

enum UnlockError {
    Refused(Refusal),
    Home(HomeError),
}

impl<T: Into<HomeError>> From<T> for UnlockError {
    fn from(error: T) -> Self {
        Self::Home(error.into())
    }
}

pub fn open(
    home: &EncryptedHome,
    runner: &dyn CommandRunner,
    conversation: &mut dyn Conversation,
    login_password: Option<Secret>,
) -> Result<OpenOutcome, LoginError> {
    let login_key = login_password.clone().map(Key::Pin);
    let mut refusal = match unlock(home, runner, login_key.as_ref()) {
        Ok(outcome) => return Ok(outcome),
        Err(UnlockError::Home(error)) => return Err(LoginError::Home(error)),
        Err(UnlockError::Refused(refusal)) => refusal,
    };
    let mut message = refusal.message();
    for _ in 0..MAX_PROMPT_COUNT {
        if let Some(message) = message {
            conversation.show_error(message);
        }
        let reply = conversation
            .ask_secret(refusal.prompt())
            .ok_or(LoginError::Denied)?;
        let key = match recovery_key::parse(&reply) {
            Some(recovery_key) => Key::RecoveryKey(recovery_key),
            None if reply.is_empty() => continue,
            None if refusal == Refusal::LockedTpm
                || refusal == Refusal::WrongPassword && login_password.as_ref() == Some(&reply) =>
            {
                message = refusal.message();
                continue;
            }
            None => Key::Pin(reply),
        };
        match unlock(home, runner, Some(&key)) {
            Ok(OpenOutcome::AlreadyOpen) => return Ok(OpenOutcome::AlreadyOpen),
            Ok(OpenOutcome::Opened) => {
                if let Some(password) = &login_password
                    && let Err(error) = enroll_password(home, runner, &key, password)
                {
                    conversation.show_error(&format!(
                        "Your home directory is open, but the next login may ask for the previous \
                         password or the recovery key again: {error}."
                    ));
                }
                return Ok(OpenOutcome::Opened);
            }
            Err(UnlockError::Home(error)) => return Err(LoginError::Home(error)),
            Err(UnlockError::Refused(next_refusal)) => {
                message = next_refusal.message();
                if next_refusal != Refusal::WrongRecoveryKey {
                    refusal = next_refusal;
                }
            }
        }
    }
    if let Some(message) = message {
        conversation.show_error(message);
    }
    Err(LoginError::Denied)
}

pub fn prepare_session(home: &EncryptedHome, runner: &dyn CommandRunner) -> io::Result<bool> {
    let lock = home.lock()?;
    if !home.is_mounted()? {
        return Ok(false);
    }
    drop(lock);
    let _ = runner.run(&commands::queue_unit(&format_watcher_unit(home.uid())));
    Ok(true)
}

fn unlock(
    home: &EncryptedHome,
    runner: &dyn CommandRunner,
    key: Option<&Key>,
) -> Result<OpenOutcome, UnlockError> {
    let _lock = home.lock()?;
    if home.is_mounted()? {
        return Ok(OpenOutcome::AlreadyOpen);
    }
    let device = home.find_device()?;
    let mount_unit = home.mount_unit()?;
    // systemd-cryptsetup accepts any key for a mapping that is already active. One that cannot be
    // closed is as open as a mounted home.
    if close_volume(home, runner).is_err() {
        start_mount(home, runner, &mount_unit)?;
        return Ok(OpenOutcome::AlreadyOpen);
    }
    let key = key.ok_or(UnlockError::Refused(Refusal::MissingPassword))?;
    let output = runner
        .run(&commands::attach(&home.mapping_name(), &device, key))
        .inspect_err(|_| {
            let _ = close_volume(home, runner);
        })?;
    if !output.is_success {
        return Err(match key {
            Key::Pin(_) => UnlockError::Refused(Refusal::classify(&output.errors)),
            Key::RecoveryKey(_) if output.errors.contains("Key data incorrect") => {
                UnlockError::Refused(Refusal::WrongRecoveryKey)
            }
            Key::RecoveryKey(_) => HomeError::FailedAttach.into(),
        });
    }
    start_mount(home, runner, &mount_unit)?;
    Ok(OpenOutcome::Opened)
}

fn start_mount(
    home: &EncryptedHome,
    runner: &dyn CommandRunner,
    mount_unit: &str,
) -> Result<(), HomeError> {
    let is_started = runner
        .run(&commands::start_unit(mount_unit))
        .is_ok_and(|output| output.is_success);
    if is_started && home.is_mounted().unwrap_or(false) {
        return Ok(());
    }
    let _ = close_volume(home, runner);
    Err(HomeError::FailedMount)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use std::time::{Duration, Instant};

    use crate::fakes::{FakeConversation, FakeMachine, RECOVERY_KEY, TpmState, make_secret};

    const WRONG_PASSWORD_MESSAGE: &str = "This password does not open your encrypted home.";
    const WRONG_RECOVERY_KEY: &str =
        "bcdefghi-jklnrtuv-bcdefghi-jklnrtuv-bcdefghi-jklnrtuv-bcdefghi-jklnrtuv";
    const WRONG_KEY_MESSAGE: &str = "This recovery key does not open your encrypted home.";
    const LOCKED_MESSAGE: &str = "The TPM is locked after too many wrong passwords. Until it \
                                  unlocks, only the recovery key opens your encrypted home.";
    const UNUSABLE_MESSAGE: &str = "The TPM could not open your encrypted home.";
    const PROMPT: &str = "Previous password or recovery key: ";
    const RECOVERY_PROMPT: &str = "Recovery key: ";

    fn describe(result: Result<OpenOutcome, LoginError>) -> String {
        match result {
            Ok(outcome) => format!("{outcome:?}"),
            Err(LoginError::Denied) => "Denied".to_owned(),
            Err(LoginError::Home(error)) => format!("{error:?}"),
        }
    }

    struct Case {
        name: &'static str,
        tpm: TpmState,
        login_password: Option<&'static str>,
        replies: &'static [&'static str],
        result: &'static str,
        commands: &'static [&'static str],
        transcript: &'static [&'static str],
        pin: &'static str,
    }

    #[test]
    fn the_home_opens_with_any_valid_key_and_takes_the_login_password() {
        for case in [
            Case {
                name: "the login password",
                tpm: TpmState::Working,
                login_password: Some("old"),
                replies: &[],
                result: "Opened",
                commands: &["attach old", "start"],
                transcript: &[],
                pin: "old",
            },
            Case {
                name: "the previous password",
                tpm: TpmState::Working,
                login_password: Some("new"),
                replies: &["old"],
                result: "Opened",
                commands: &["attach new", "attach old", "start", "enroll old"],
                transcript: &[WRONG_PASSWORD_MESSAGE, PROMPT],
                pin: "new",
            },
            Case {
                name: "the login password again, an empty reply and silence",
                tpm: TpmState::Working,
                login_password: Some("new"),
                replies: &["new", ""],
                result: "Denied",
                commands: &["attach new"],
                transcript: &[
                    WRONG_PASSWORD_MESSAGE,
                    PROMPT,
                    WRONG_PASSWORD_MESSAGE,
                    PROMPT,
                    WRONG_PASSWORD_MESSAGE,
                    PROMPT,
                ],
                pin: "old",
            },
            Case {
                name: "too many wrong passwords",
                tpm: TpmState::Working,
                login_password: Some("new"),
                replies: &["a", "b", "c", "old"],
                result: "Denied",
                commands: &["attach new", "attach a", "attach b", "attach c"],
                transcript: &[
                    WRONG_PASSWORD_MESSAGE,
                    PROMPT,
                    WRONG_PASSWORD_MESSAGE,
                    PROMPT,
                    WRONG_PASSWORD_MESSAGE,
                    PROMPT,
                    WRONG_PASSWORD_MESSAGE,
                ],
                pin: "old",
            },
            Case {
                name: "a locked TPM",
                tpm: TpmState::Locked,
                login_password: Some("old"),
                replies: &[WRONG_RECOVERY_KEY, "old", RECOVERY_KEY],
                result: "Opened",
                commands: &[
                    "attach old",
                    "attach recovery key",
                    "attach recovery key",
                    "start",
                    "enroll recovery key",
                ],
                transcript: &[
                    LOCKED_MESSAGE,
                    RECOVERY_PROMPT,
                    WRONG_KEY_MESSAGE,
                    RECOVERY_PROMPT,
                    LOCKED_MESSAGE,
                    RECOVERY_PROMPT,
                ],
                pin: "old",
            },
            Case {
                name: "a cleared TPM",
                tpm: TpmState::Cleared,
                login_password: Some("new"),
                replies: &[WRONG_RECOVERY_KEY, RECOVERY_KEY],
                result: "Opened",
                commands: &[
                    "attach new",
                    "attach recovery key",
                    "attach recovery key",
                    "start",
                    "enroll recovery key",
                ],
                transcript: &[UNUSABLE_MESSAGE, PROMPT, WRONG_KEY_MESSAGE, PROMPT],
                pin: "new",
            },
            Case {
                name: "a login without a password",
                tpm: TpmState::Working,
                login_password: None,
                replies: &["old"],
                result: "Opened",
                commands: &["attach old", "start"],
                transcript: &["Password or recovery key: "],
                pin: "old",
            },
        ] {
            let machine = FakeMachine::new("old");
            machine.tpm.set(case.tpm);
            let mut conversation = FakeConversation::new(case.replies);
            let result = open(
                &machine.home(),
                &machine,
                &mut conversation,
                case.login_password.map(make_secret),
            );
            assert_eq!(describe(result), case.result, "{}", case.name);
            assert_eq!(machine.take_commands(), case.commands, "{}", case.name);
            assert_eq!(conversation.transcript, case.transcript, "{}", case.name);
            assert_eq!(*machine.pin.borrow(), case.pin, "{}", case.name);
        }
    }

    #[test]
    fn an_open_home_needs_no_key() {
        let machine = FakeMachine::new("old");
        machine.create_mapping();
        machine.mount("/home/bea", "home-bea");
        for login_password in [Some("new"), None] {
            let mut conversation = FakeConversation::new(&[]);
            let result = open(
                &machine.home(),
                &machine,
                &mut conversation,
                login_password.map(make_secret),
            );
            assert_eq!(describe(result), "AlreadyOpen");
            assert_eq!(conversation.transcript, [""; 0]);
        }
        assert_eq!(machine.take_commands(), [""; 0]);
    }

    #[test]
    fn a_home_that_cannot_be_opened_asks_nothing() {
        let check = |machine: &FakeMachine, expected_error: &str, expected_commands: &[&str]| {
            let mut conversation = FakeConversation::new(&["old"]);
            let password = Some(make_secret("old"));
            let result = open(&machine.home(), machine, &mut conversation, password);
            assert_eq!(describe(result), expected_error);
            assert_eq!(machine.take_commands(), expected_commands);
            assert_eq!(conversation.transcript, [""; 0]);
        };
        let machine = FakeMachine::new("old");
        machine.failing_command.set(Some("start"));
        check(&machine, "FailedMount", &["attach old", "start", "detach"]);
        machine.remove_device();
        check(&machine, "MissingDevice", &[]);
        machine.configure("bea", "/dev/sda");
        check(&machine, "InvalidConfiguration", &[]);
    }

    #[test]
    fn a_session_in_an_open_home_starts_the_watch_for_its_end() {
        let machine = FakeMachine::new("hunter2");
        let home = machine.home();
        assert!(!prepare_session(&home, &machine).unwrap());
        assert_eq!(machine.take_commands(), Vec::<String>::new());
        machine.create_mapping();
        machine.mount("/home/bea", "home-bea");
        for failing_command in [None, Some("start")] {
            machine.failing_command.set(failing_command);
            assert!(prepare_session(&home, &machine).unwrap());
            assert_eq!(
                machine.take_commands(),
                ["start proscenio-encrypted-home-logout@1000.service"]
            );
        }
    }

    #[test]
    fn a_session_waits_for_a_home_that_is_being_closed() {
        let machine = FakeMachine::new("hunter2");
        let home = machine.home();
        machine.create_mapping();
        machine.mount("/home/bea", "home-bea");
        let lock = home.lock().unwrap();
        let inode_field = format!(":{} ", lock.metadata().unwrap().ino());
        let session = std::thread::spawn(move || {
            let idle_machine = FakeMachine::new("hunter2");
            prepare_session(&home, &idle_machine).unwrap()
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        while !session.is_finished()
            && !std::fs::read_to_string("/proc/locks")
                .unwrap()
                .lines()
                .any(|line| line.contains("->") && line.contains(&inode_field))
        {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        machine.mount("/mnt", "home-bea");
        drop(lock);
        assert!(!session.join().unwrap());
    }

    #[test]
    fn a_failed_enrollment_keeps_the_home_open() {
        let machine = FakeMachine::new("old");
        machine.failing_command.set(Some("enroll"));
        let mut conversation = FakeConversation::new(&["old"]);
        let password = Some(make_secret("new"));
        let result = open(&machine.home(), &machine, &mut conversation, password);
        assert_eq!(describe(result), "Opened");
        assert_eq!(
            conversation.transcript,
            [
                WRONG_PASSWORD_MESSAGE,
                PROMPT,
                "Your home directory is open, but the next login may ask for the previous password \
                 or the recovery key again: the password could not be enrolled."
            ]
        );
        assert_eq!(*machine.pin.borrow(), "old");
    }

    #[test]
    fn a_partition_opened_by_a_command_that_hangs_is_closed() {
        let machine = FakeMachine::new("old");
        machine.hanging_command.set(Some("attach"));
        let mut conversation = FakeConversation::new(&[]);
        let password = Some(make_secret("old"));
        let result = open(&machine.home(), &machine, &mut conversation, password);
        assert_eq!(describe(result), "System(Kind(TimedOut))");
        assert_eq!(machine.take_commands(), ["attach old", "detach"]);
    }

    #[test]
    fn a_partition_left_open_is_closed_before_a_key_is_tried() {
        for (failing_command, replies, expected_outcome, expected_commands) in [
            (
                None,
                vec!["old"],
                "Opened",
                vec!["detach", "attach old", "start"],
            ),
            (
                Some("detach"),
                vec![],
                "AlreadyOpen",
                vec!["detach", "start"],
            ),
        ] {
            let machine = FakeMachine::new("old");
            machine.create_mapping();
            machine.failing_command.set(failing_command);
            let mut conversation = FakeConversation::new(&replies);
            let result = open(&machine.home(), &machine, &mut conversation, None);
            assert_eq!(describe(result), expected_outcome);
            assert_eq!(machine.take_commands(), expected_commands);
        }
    }
}
