use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::account::Account;
use crate::commands::Invocation;
use crate::login::Conversation;
use crate::runner::{CommandOutput, CommandRunner};
use crate::{EncryptedHome, HomeError, Secret, SystemPaths};

pub const RECOVERY_KEY: &str =
    "cbdefghi-jklnrtuv-cbdefghi-jklnrtuv-cbdefghi-jklnrtuv-cbdefghi-jklnrtuv";
pub const UUID: &str = "0a1b2c3d-1111-2222-3333-444455556666";

static DIRECTORY_COUNT: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TpmState {
    Working,
    Locked,
    Cleared,
}

pub struct FakeMachine {
    root: PathBuf,
    pub pin: RefCell<String>,
    pub login_password: Cell<&'static str>,
    pub tpm: Cell<TpmState>,
    pub failing_command: Cell<Option<&'static str>>,
    pub hanging_command: Cell<Option<&'static str>>,
    pub sessions: RefCell<Vec<FakeSession>>,
    pub late_session: RefCell<Option<FakeSession>>,
    pub is_lingering: Cell<bool>,
    commands: RefCell<Vec<String>>,
}

pub struct FakeSession {
    pub id: &'static str,
    pub uid: u32,
    pub class: &'static str,
    pub state: &'static str,
}

impl FakeMachine {
    pub fn new(pin: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "proscenio-encrypted-home-{}-{}",
            std::process::id(),
            DIRECTORY_COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        for directory in ["homes", "devices", "mappings", "locks"] {
            fs::create_dir_all(root.join(directory)).unwrap();
        }
        fs::write(root.join("devices").join(UUID), "").unwrap();
        fs::write(root.join("mounts"), "").unwrap();
        let machine = Self {
            root,
            pin: RefCell::new(pin.to_owned()),
            login_password: Cell::new(""),
            tpm: Cell::new(TpmState::Working),
            failing_command: Cell::new(None),
            hanging_command: Cell::new(None),
            sessions: RefCell::default(),
            late_session: RefCell::default(),
            is_lingering: Cell::new(false),
            commands: RefCell::new(Vec::new()),
        };
        machine.configure("bea", &format!("{UUID}\n"));
        machine
    }

    pub fn configure(&self, user: &str, text: &str) {
        fs::write(self.root.join("homes").join(user), text).unwrap();
    }

    pub fn remove_device(&self) {
        fs::remove_file(self.root.join("devices").join(UUID)).unwrap();
    }

    pub fn find_home(&self, user: &str) -> Result<Option<EncryptedHome>, HomeError> {
        self.find_home_at(user, &format!("/home/{user}"))
    }

    pub fn find_home_at(
        &self,
        user: &str,
        home_directory: &str,
    ) -> Result<Option<EncryptedHome>, HomeError> {
        let paths = SystemPaths {
            configuration_directory: self.root.join("homes"),
            device_directory: self.root.join("devices"),
            mapping_directory: self.root.join("mappings"),
            mount_table: self.root.join("mounts"),
            lock_directory: self.root.join("locks"),
        };
        let account = Account {
            name: user.to_owned(),
            uid: 1000,
            home_directory: home_directory.to_owned(),
        };
        EncryptedHome::find(paths, account)
    }

    pub fn home(&self) -> EncryptedHome {
        self.find_home("bea").unwrap().unwrap()
    }

    pub fn take_commands(&self) -> Vec<String> {
        self.commands.take()
    }

    pub fn create_mapping(&self) {
        fs::write(self.mapping(), "").unwrap();
    }

    pub fn mount(&self, mount_point: &str, source: &str) {
        let source = self.root.join("mappings").join(source);
        let table = format!(
            "28 1 0:25 / / rw,relatime shared:1 - btrfs /dev/mapper/root rw\n\
             90 28 0:60 / {mount_point} rw,nosuid shared:2 - btrfs {} rw\n",
            source.display()
        );
        fs::write(self.root.join("mounts"), table).unwrap();
    }

    pub fn add_mount(&self, line: &str) {
        let path = self.root.join("mounts");
        let source = self.mapping().display().to_string();
        let table = fs::read_to_string(&path).unwrap() + &line.replace("SOURCE", &source) + "\n";
        fs::write(path, table).unwrap();
    }

    fn remove_mount(&self, mount_point: &str) {
        let path = self.root.join("mounts");
        let mut table = String::new();
        for line in fs::read_to_string(&path).unwrap().lines() {
            if line.split(' ').nth(4).unwrap().replace("\\040", " ") != mount_point {
                table += &format!("{line}\n");
            }
        }
        fs::write(path, table).unwrap();
    }

    pub fn is_locked(&self) -> bool {
        File::open(self.root.join("locks/proscenio-home-bea.lock"))
            .is_ok_and(|file| file.try_lock().is_err())
    }

    fn mapping(&self) -> PathBuf {
        self.root.join("mappings/home-bea")
    }

    fn check_key(&self, invocation: &Invocation) -> Result<(), &'static str> {
        if let Some(input) = &invocation.input {
            return if input.as_slice() == RECOVERY_KEY.as_bytes() {
                Ok(())
            } else {
                Err("Failed to activate with key file '/dev/stdin'. (Key data incorrect?)")
            };
        }
        match self.tpm.get() {
            TpmState::Locked => Err("TPM is in dictionary attack lock-out mode."),
            TpmState::Cleared => Err("Failed to unseal secret using TPM2: State not recoverable"),
            TpmState::Working if read_variable(invocation, "PIN") == *self.pin.borrow() => Ok(()),
            TpmState::Working => Err("Bad password."),
        }
    }

    fn format_output(&self, command: &str, invocation: &Invocation) -> String {
        let sessions = self.sessions.borrow();
        match command {
            "list-sessions" => sessions
                .iter()
                .map(|session| {
                    let FakeSession { id, uid, class, .. } = session;
                    format!(" {id} {uid} bea - 841 {class} - no -\n")
                })
                .collect(),
            "show-session" => {
                let id = invocation.arguments.last().unwrap();
                let Some(session) = sessions.iter().find(|session| session.id == id) else {
                    return String::new();
                };
                format!(
                    "Scope=session-{id}.scope\nClass={}\nState={}",
                    session.class, session.state
                )
            }
            "show-user" => format!(
                "Linger={}",
                if self.is_lingering.get() { "yes" } else { "no" }
            ),
            _ => String::new(),
        }
    }

    fn apply(&self, command: &str, invocation: &Invocation) -> Result<(), &'static str> {
        if self.failing_command.get() == Some(command) {
            return Err("failed");
        }
        match command {
            "attach" => {
                self.check_key(invocation)?;
                self.create_mapping();
            }
            "enroll" => {
                self.check_key(invocation)?;
                self.pin.replace(read_variable(invocation, "NEWPIN"));
                self.tpm.set(TpmState::Working);
            }
            "verify" => {
                let password = format!("{}\0", self.login_password.get());
                if invocation.input != Some(make_secret(&password)) {
                    return Err("");
                }
            }
            "start" => {
                if invocation.arguments.last().unwrap() == "home-bea.mount" {
                    self.mount("/home/bea", "home-bea");
                }
            }
            "show-user" => self.sessions.borrow_mut().extend(self.late_session.take()),
            "show-session" if invocation.arguments.last().unwrap() == "gone" => {
                self.sessions.borrow_mut().clear();
                return Err("No session 'gone' known");
            }
            "stop" | "list-sessions" | "show-session" => {}
            "unmount" => self.remove_mount(&invocation.arguments[1]),
            "detach" => fs::remove_file(self.mapping()).unwrap(),
            _ => panic!("{command}"),
        }
        Ok(())
    }
}

impl Drop for FakeMachine {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl CommandRunner for FakeMachine {
    fn run(&self, invocation: &Invocation) -> io::Result<CommandOutput> {
        let command = match invocation.program {
            "/usr/bin/systemd-cryptenroll" => "enroll",
            "/usr/bin/systemctl" | "/usr/bin/loginctl" => {
                let mut arguments = invocation.arguments.iter();
                arguments
                    .find(|argument| !argument.starts_with("--"))
                    .unwrap()
            }
            "/usr/bin/unix_chkpwd" => "verify",
            "/usr/bin/umount" => "unmount",
            _ => &invocation.arguments[0],
        };
        let detail = match &invocation.input {
            _ if matches!(command, "start" | "stop") => {
                let unit = invocation.arguments.last().unwrap();
                format!(" {unit}").replace(" home-bea.mount", "")
            }
            Some(_) if command == "verify" => String::new(),
            Some(_) => " recovery key".to_owned(),
            None => match read_variable(invocation, "PIN") {
                pin if pin.is_empty() => pin,
                pin => format!(" {pin}"),
            },
        };
        self.commands
            .borrow_mut()
            .push(format!("{command}{detail}"));
        let needs_lock = matches!(command, "attach" | "enroll" | "unmount" | "detach")
            || invocation.arguments.last().unwrap() == "home-bea.mount";
        assert!(!needs_lock || self.is_locked(), "{command}");
        let result = self.apply(command, invocation);
        if self.hanging_command.get() == Some(command) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(CommandOutput {
            is_success: result.is_ok(),
            exit_code: Some(match result {
                Ok(()) => 0,
                Err(_) if command == "verify" && self.failing_command.get() != Some("verify") => 7,
                Err(_) => 1,
            }),
            text: self.format_output(command, invocation),
            errors: result.err().unwrap_or_default().to_owned(),
        })
    }
}

fn read_variable(invocation: &Invocation, name: &str) -> String {
    invocation
        .environment
        .iter()
        .map(|variable| String::from_utf8(variable.to_vec()).unwrap())
        .find_map(|variable| {
            let value = variable.strip_prefix(name)?.strip_prefix('=')?;
            Some(value.trim_end_matches('\0').to_owned())
        })
        .unwrap_or_default()
}

pub struct FakeConversation {
    replies: VecDeque<String>,
    pub transcript: Vec<String>,
}

impl FakeConversation {
    pub fn new(replies: &[&str]) -> Self {
        Self {
            replies: replies.iter().map(|reply| (*reply).to_owned()).collect(),
            transcript: Vec::new(),
        }
    }
}

impl Conversation for FakeConversation {
    fn ask_secret(&mut self, prompt: &str) -> Option<Secret> {
        self.transcript.push(prompt.to_owned());
        self.replies.pop_front().map(|reply| make_secret(&reply))
    }

    fn show_error(&mut self, text: &str) {
        self.transcript.push(text.to_owned());
    }
}

pub fn make_secret(text: &str) -> Secret {
    Secret::new(text.as_bytes().to_vec())
}
