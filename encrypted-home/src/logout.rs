use std::ffi::{CString, c_int};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::commands::{self, Invocation};
use crate::runner::CommandRunner;

pub const SESSION_DIRECTORY: &str = "/run/systemd/sessions";

const LOGOUT_DELAY: Duration = Duration::from_secs(10);
const RETRY_INTERVAL: Duration = Duration::from_secs(30);
const LINGERING_INTERVAL: Duration = Duration::from_secs(600);

pub(crate) fn format_watcher_unit(uid: u32) -> String {
    format!("proscenio-encrypted-home-logout@{uid}.service")
}

pub fn watch(
    uid: u32,
    runner: &dyn CommandRunner,
    watcher: &mut DirectoryWatcher,
    on_message: &dyn Fn(&str),
) -> io::Error {
    let mut closing_start = None;
    loop {
        let timeout = end_leftover_sessions(uid, runner, &mut closing_start, Instant::now())
            .unwrap_or_else(|error| {
                on_message(&format!(
                    "The leftovers of the user's sessions could not be ended: {error}"
                ));
                Some(RETRY_INTERVAL)
            });
        if let Err(error) = watcher.wait(timeout) {
            return error;
        }
    }
}

fn end_leftover_sessions(
    uid: u32,
    runner: &dyn CommandRunner,
    closing_start: &mut Option<Instant>,
    now: Instant,
) -> io::Result<Option<Duration>> {
    if find_leftover_sessions(uid, runner)?.is_empty() {
        *closing_start = None;
        return Ok(None);
    }
    let start_time = *closing_start.get_or_insert(now);
    let delay = LOGOUT_DELAY.saturating_sub(now.saturating_duration_since(start_time));
    if !delay.is_zero() {
        return Ok(Some(delay));
    }
    if is_lingering(uid, runner)? {
        return Ok(Some(LINGERING_INTERVAL));
    }
    let mut result = Ok(Some(RETRY_INTERVAL));
    // logind ignores a request to terminate a session, or its user, once the session is closing.
    // The sessions are read again because the user may have logged in since.
    for session in find_leftover_sessions(uid, runner)? {
        if !session.scope.is_empty()
            && let Err(error) = query(runner, &commands::stop_unit(&session.scope))
        {
            result = Err(error);
        }
    }
    result
}

struct Session {
    scope: String,
    is_closing: bool,
}

fn find_leftover_sessions(uid: u32, runner: &dyn CommandRunner) -> io::Result<Vec<Session>> {
    let sessions = find_sessions(uid, runner)?;
    if sessions.iter().all(|session| session.is_closing) {
        Ok(sessions)
    } else {
        Ok(Vec::new())
    }
}

fn find_sessions(uid: u32, runner: &dyn CommandRunner) -> io::Result<Vec<Session>> {
    let mut sessions = Vec::new();
    for id in list_sessions(uid, runner)? {
        let properties = match query(runner, &commands::show_session(&id)) {
            Err(_) if !list_sessions(uid, runner)?.contains(&id) => continue,
            properties => properties?,
        };
        if find_property(&properties, "Class")?.starts_with("manager") {
            continue;
        }
        sessions.push(Session {
            scope: find_property(&properties, "Scope")?.to_owned(),
            is_closing: find_property(&properties, "State")? == "closing",
        });
    }
    Ok(sessions)
}

fn list_sessions(uid: u32, runner: &dyn CommandRunner) -> io::Result<Vec<String>> {
    let uid = uid.to_string();
    let list = query(runner, &commands::list_sessions())?;
    Ok(list
        .lines()
        .filter_map(|line| {
            let mut columns = line.split_whitespace();
            let id = columns.next()?;
            (columns.next()? == uid).then(|| id.to_owned())
        })
        .collect())
}

fn is_lingering(uid: u32, runner: &dyn CommandRunner) -> io::Result<bool> {
    let properties = query(runner, &commands::show_lingering(uid))?;
    Ok(find_property(&properties, "Linger")? == "yes")
}

fn query(runner: &dyn CommandRunner, invocation: &Invocation) -> io::Result<String> {
    let output = runner.run(invocation)?;
    if output.is_success {
        Ok(output.text)
    } else {
        Err(io::Error::other(format!(
            "{}: {}",
            invocation.program, output.errors
        )))
    }
}

fn find_property<'a>(properties: &'a str, name: &str) -> io::Result<&'a str> {
    properties
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
        .ok_or_else(|| io::Error::other(format!("loginctl did not show {name}")))
}

pub struct DirectoryWatcher {
    events: File,
}

impl DirectoryWatcher {
    pub fn new(directory: &Path) -> io::Result<Self> {
        let directory = CString::new(directory.as_os_str().as_bytes())?;
        let descriptor = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        if descriptor < 0 {
            return Err(io::Error::last_os_error());
        }
        let events = unsafe { File::from_raw_fd(descriptor) };
        let mask = libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_DELETE | libc::IN_ONLYDIR;
        if unsafe { libc::inotify_add_watch(descriptor, directory.as_ptr(), mask) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { events })
    }

    pub fn wait(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        let timeout_millis = timeout.map_or(-1, |timeout| {
            c_int::try_from(timeout.as_millis())
                .unwrap_or(c_int::MAX)
                .max(1)
        });
        let mut descriptor = libc::pollfd {
            fd: self.events.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        if unsafe { libc::poll(&mut descriptor, 1, timeout_millis) } < 0 {
            let error = io::Error::last_os_error();
            return match error.kind() {
                io::ErrorKind::Interrupted => Ok(()),
                _ => Err(error),
            };
        }
        let mut buffer = [0; 4096];
        loop {
            match self.events.read(&mut buffer) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakes::{FakeMachine, FakeSession};
    use std::fs;

    fn make_session(
        id: &'static str,
        uid: u32,
        class: &'static str,
        state: &'static str,
    ) -> FakeSession {
        FakeSession {
            id,
            uid,
            class,
            state,
        }
    }

    #[test]
    fn leftover_sessions_end_once_no_other_is_open() {
        let machine = FakeMachine::new("hunter2");
        let start = Instant::now();
        let mut closing_start = None;
        let mut check = |sessions: Vec<FakeSession>, seconds: u64| {
            machine.sessions.replace(sessions);
            let now = start + Duration::from_secs(seconds);
            let timeout = end_leftover_sessions(1000, &machine, &mut closing_start, now).unwrap();
            let mut commands = machine.take_commands();
            commands.retain(|command| command.starts_with("stop"));
            (timeout.map(|timeout| timeout.as_secs()), commands)
        };
        let manager = || make_session("1", 1000, "manager", "active");
        let desktop = |state| make_session("2", 1000, "user", state);
        let tmux = || make_session("5", 1000, "user", "closing");
        let other_user = || make_session("7", 1001, "user", "active");
        let nothing: Vec<String> = Vec::new();
        for state in ["active", "online", "opening"] {
            assert_eq!(
                check(vec![manager(), desktop(state), tmux()], 0),
                (None, nothing.clone()),
                "{state}"
            );
        }
        let all_closed = || vec![manager(), desktop("closing"), tmux(), other_user()];
        assert_eq!(check(all_closed(), 100), (Some(10), nothing.clone()));
        assert_eq!(check(all_closed(), 104), (Some(6), nothing.clone()));
        assert_eq!(
            check(vec![desktop("active"), tmux()], 105),
            (None, nothing.clone())
        );
        assert_eq!(check(all_closed(), 106), (Some(10), nothing.clone()));
        assert_eq!(
            check(all_closed(), 116),
            (
                Some(30),
                vec![
                    "stop session-2.scope".to_owned(),
                    "stop session-5.scope".to_owned()
                ]
            )
        );
        assert_eq!(check(vec![manager(), other_user()], 117), (None, nothing));
    }

    #[test]
    fn a_login_at_the_last_moment_keeps_everything_running() {
        let machine = FakeMachine::new("hunter2");
        machine
            .sessions
            .replace(vec![make_session("5", 1000, "user", "closing")]);
        machine
            .late_session
            .replace(Some(make_session("8", 1000, "user", "opening")));
        let now = Instant::now();
        let mut closing_start = now.checked_sub(LOGOUT_DELAY);
        end_leftover_sessions(1000, &machine, &mut closing_start, now).unwrap();
        let commands = machine.take_commands();
        assert!(!commands.iter().any(|command| command.starts_with("stop")));
    }

    #[test]
    fn a_session_that_is_gone_after_it_was_listed_is_no_failure() {
        let machine = FakeMachine::new("hunter2");
        machine
            .sessions
            .replace(vec![make_session("gone", 1000, "user", "closing")]);
        assert!(find_sessions(1000, &machine).unwrap().is_empty());
    }

    #[test]
    fn nothing_ends_for_a_lingering_user_or_without_an_answer() {
        let machine = FakeMachine::new("hunter2");
        machine.sessions.replace(vec![
            make_session("2", 1000, "user", "closing"),
            make_session("5", 1000, "user", "closing"),
        ]);
        let now = Instant::now();
        let check = || {
            let mut closing_start = now.checked_sub(LOGOUT_DELAY);
            let result = end_leftover_sessions(1000, &machine, &mut closing_start, now);
            let has_stopped = machine
                .take_commands()
                .contains(&"stop session-5.scope".to_owned());
            (result.is_ok(), has_stopped)
        };
        assert_eq!(check(), (true, true));
        machine.is_lingering.set(true);
        assert_eq!(check(), (true, false));
        machine.is_lingering.set(false);
        for command in ["list-sessions", "show-session", "show-user", "stop"] {
            machine.failing_command.set(Some(command));
            assert_eq!(check(), (false, command == "stop"), "{command}");
        }
    }

    #[test]
    fn a_changed_session_file_ends_the_wait() {
        let directory =
            std::env::temp_dir().join(format!("proscenio-sessions-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let mut watcher = DirectoryWatcher::new(&directory).unwrap();
        let timeout = Duration::from_secs(20);
        let start_time = Instant::now();
        fs::write(directory.join("new"), "").unwrap();
        watcher.wait(Some(timeout)).unwrap();
        fs::rename(directory.join("new"), directory.join("5")).unwrap();
        watcher.wait(Some(timeout)).unwrap();
        fs::remove_file(directory.join("5")).unwrap();
        watcher.wait(Some(timeout)).unwrap();
        assert!(start_time.elapsed() < timeout);
        let start_time = Instant::now();
        watcher.wait(Some(Duration::from_millis(50))).unwrap();
        assert!(start_time.elapsed() >= Duration::from_millis(50));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn the_packaged_unit_watches_the_user_it_is_started_for() {
        let unit = include_str!("../../packaging/proscenio-encrypted-home-logout@.service");
        assert!(
            unit.contains("\nExecStart=/usr/lib/proscenio/proscenio-encrypted-home watch %i\n")
        );
        assert!(unit.contains("\nPartOf=user-runtime-dir@%i.service\n"));
        assert!(unit.contains("\nIgnoreOnIsolate=yes\n"));
        assert_eq!(
            format_watcher_unit(1000),
            "proscenio-encrypted-home-logout@1000.service"
        );
    }
}
