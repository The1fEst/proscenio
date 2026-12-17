use std::ffi::{c_char, c_int};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::Secret;
use crate::commands::Invocation;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(5);
const MAX_ERROR_SIZE: usize = 16 * 1024;
const MAX_TEXT_SIZE: usize = 1024 * 1024;
const MAX_ARGUMENT_COUNT: usize = 15;
const FIRST_INHERITED_DESCRIPTOR: u32 = 3;

pub struct CommandOutput {
    pub is_success: bool,
    pub exit_code: Option<i32>,
    pub text: String,
    pub errors: String,
}

pub trait CommandRunner {
    fn run(&self, invocation: &Invocation) -> io::Result<CommandOutput>;
}

pub struct SystemRunner<'a> {
    on_failure: &'a dyn Fn(&str),
    timeout: Duration,
    deadline: Option<Instant>,
}

impl<'a> SystemRunner<'a> {
    pub fn new(on_failure: &'a dyn Fn(&str)) -> Self {
        Self {
            on_failure,
            timeout: COMMAND_TIMEOUT,
            deadline: None,
        }
    }

    pub fn with_deadline(on_failure: &'a dyn Fn(&str), deadline: Instant) -> Self {
        Self {
            deadline: Some(deadline),
            ..Self::new(on_failure)
        }
    }

    fn execute(&self, invocation: &Invocation) -> io::Result<CommandOutput> {
        let start_time = Instant::now();
        let deadline = start_time + self.timeout;
        let deadline = self.deadline.map_or(deadline, |limit| limit.min(deadline));
        if deadline <= start_time {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let _guard = ChildSignalGuard::install()?;
        let mut child = spawn(invocation)?;
        let output = read_output(&mut child, deadline);
        if output.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        output
    }
}

impl CommandRunner for SystemRunner<'_> {
    fn run(&self, invocation: &Invocation) -> io::Result<CommandOutput> {
        let output = self.execute(invocation);
        match &output {
            Ok(output) if output.is_success => {}
            Ok(output) => (self.on_failure)(&format!("{}: {}", invocation.program, output.errors)),
            Err(error) => (self.on_failure)(&format!("{}: {error}", invocation.program)),
        }
        output
    }
}

fn spawn(invocation: &Invocation) -> io::Result<Child> {
    let input = match &invocation.input {
        Some(input) => Stdio::from(fill_pipe(input)?),
        None => Stdio::null(),
    };
    let image = ProcessImage::new(invocation);
    let mut command = Command::new(invocation.program);
    command
        .current_dir("/")
        .process_group(0)
        .stdin(input)
        .stdout(if invocation.has_output {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::piped());
    // A set-user-ID program such as passwd has the caller's real user ID.
    if unsafe { libc::geteuid() } == 0 {
        command.gid(0).uid(0);
    }
    // Command keeps copies of the environment that it never wipes, so the child replaces itself here.
    unsafe { command.pre_exec(move || Err(image.execute())) };
    command.spawn()
}

// The whole input fits into the pipe's buffer. Written while this process holds the reading end, it
// cannot raise SIGPIPE when the child ends early.
fn fill_pipe(input: &Secret) -> io::Result<io::PipeReader> {
    let (reader, mut writer) = io::pipe()?;
    writer.write_all(input)?;
    Ok(reader)
}

struct ProcessImage {
    program: Secret,
    arguments: Vec<Secret>,
    environment: Vec<Secret>,
}

impl ProcessImage {
    fn new(invocation: &Invocation) -> Self {
        let program = encode_c_string(invocation.program);
        let arguments = std::iter::once(program.clone())
            .chain(
                invocation
                    .arguments
                    .iter()
                    .map(|text| encode_c_string(text)),
            )
            .collect();
        Self {
            program,
            arguments,
            environment: invocation.environment.clone(),
        }
    }

    // Runs between fork and exec, where allocating can deadlock.
    fn execute(&self) -> io::Error {
        let (Some(arguments), Some(environment)) = (
            collect_pointers(&self.arguments),
            collect_pointers(&self.environment),
        ) else {
            return io::Error::from_raw_os_error(libc::E2BIG);
        };
        unsafe {
            libc::close_range(
                FIRST_INHERITED_DESCRIPTOR,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC as c_int,
            );
            // When passwd is interrupted, systemd-cryptenroll loses its standard error between
            // adding the new slot and wiping the old one.
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
            libc::execve(
                self.program.as_ptr().cast(),
                arguments.as_ptr(),
                environment.as_ptr(),
            );
        }
        io::Error::last_os_error()
    }
}

fn encode_c_string(text: &str) -> Secret {
    let mut bytes = Secret::new(Vec::with_capacity(text.len() + 1));
    bytes.extend_from_slice(text.as_bytes());
    bytes.push(0);
    bytes
}

fn collect_pointers(strings: &[Secret]) -> Option<[*const c_char; MAX_ARGUMENT_COUNT + 1]> {
    let mut pointers = [std::ptr::null(); MAX_ARGUMENT_COUNT + 1];
    if strings.len() > MAX_ARGUMENT_COUNT {
        return None;
    }
    for (pointer, string) in pointers.iter_mut().zip(strings) {
        *pointer = string.as_ptr().cast();
    }
    Some(pointers)
}

fn read_output(child: &mut Child, deadline: Instant) -> io::Result<CommandOutput> {
    let errors = child.stderr.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let mut errors = OutputStream::new(errors, MAX_ERROR_SIZE);
    let mut text = child
        .stdout
        .take()
        .map(|text| OutputStream::new(text, MAX_TEXT_SIZE));
    read_streams(
        std::iter::once(&mut errors).chain(&mut text).collect(),
        deadline,
    )?;
    if text.as_ref().is_some_and(|text| text.is_truncated) {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(CommandOutput {
                is_success: status.success(),
                exit_code: status.code(),
                text: text.map(OutputStream::into_text).unwrap_or_default(),
                errors: errors.into_text(),
            });
        }
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(EXIT_POLL_INTERVAL);
    }
}

struct OutputStream {
    pipe: File,
    content: Vec<u8>,
    max_size: usize,
    is_truncated: bool,
}

impl OutputStream {
    fn new(pipe: impl Into<OwnedFd>, max_size: usize) -> Self {
        Self {
            pipe: pipe.into().into(),
            content: Vec::new(),
            max_size,
            is_truncated: false,
        }
    }

    fn read_chunk(&mut self) -> io::Result<bool> {
        let mut chunk = [0; 1024];
        let count = self.pipe.read(&mut chunk)?;
        let space = self.max_size.saturating_sub(self.content.len());
        self.is_truncated |= count > space;
        self.content.extend(chunk.iter().take(count.min(space)));
        Ok(count > 0)
    }

    fn into_text(self) -> String {
        String::from_utf8_lossy(&self.content).trim().to_owned()
    }
}

fn read_streams(mut streams: Vec<&mut OutputStream>, deadline: Instant) -> io::Result<()> {
    while !streams.is_empty() {
        let timeout = deadline.saturating_duration_since(Instant::now());
        if timeout.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let mut descriptors: Vec<libc::pollfd> = streams
            .iter()
            .map(|stream| libc::pollfd {
                fd: stream.pipe.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        let timeout_millis = c_int::try_from(timeout.as_millis()).unwrap_or(c_int::MAX);
        let count = descriptors.len() as libc::nfds_t;
        if unsafe { libc::poll(descriptors.as_mut_ptr(), count, timeout_millis.max(1)) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        let mut open_streams = Vec::with_capacity(streams.len());
        for (stream, descriptor) in streams.into_iter().zip(&descriptors) {
            if descriptor.revents == 0 || stream.read_chunk()? {
                open_streams.push(stream);
            }
        }
        streams = open_streams;
    }
    Ok(())
}

// A host that ignores SIGCHLD, or reaps every child in a handler, would take the exit status away.
struct ChildSignalGuard {
    previous_action: libc::sigaction,
}

impl ChildSignalGuard {
    fn install() -> io::Result<Self> {
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = libc::SIG_DFL;
            let mut previous_action: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(libc::SIGCHLD, &action, &mut previous_action) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { previous_action })
        }
    }
}

impl Drop for ChildSignalGuard {
    fn drop(&mut self) {
        unsafe { libc::sigaction(libc::SIGCHLD, &self.previous_action, std::ptr::null_mut()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::os::fd::FromRawFd;
    use std::sync::{Mutex, MutexGuard, PoisonError};

    static SIGNAL_LOCK: Mutex<()> = Mutex::new(());

    fn lock_signals() -> MutexGuard<'static, ()> {
        SIGNAL_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run_script(
        script: &str,
        input: Option<&str>,
        timeout: Duration,
    ) -> io::Result<CommandOutput> {
        let runner = SystemRunner {
            on_failure: &|_| {},
            timeout,
            deadline: None,
        };
        runner.run(&script_invocation(script, input))
    }

    fn script_invocation(script: &str, input: Option<&str>) -> Invocation {
        Invocation {
            program: "/bin/sh",
            arguments: vec!["-c".to_owned(), script.to_owned()],
            environment: vec![encode_c_string("PIN=hunter2")],
            input: input.map(|text| Secret::new(text.as_bytes().to_vec())),
            has_output: false,
        }
    }

    #[test]
    fn a_child_gets_the_secrets_and_nothing_else_of_the_host() {
        let _lock = lock_signals();
        let inherited_descriptor =
            unsafe { OwnedFd::from_raw_fd(libc::fcntl(2, libc::F_DUPFD, 100)) };
        let script = format!(
            "{{ /usr/bin/env | grep -v -e ^PWD= -e ^SHLVL= -e ^_=; cat /dev/stdin; pwd; \
             test -e /proc/self/fd/{} && echo leaked; }} >&2; exit 3",
            inherited_descriptor.as_raw_fd()
        );
        let output = run_script(&script, Some("cbde\n"), COMMAND_TIMEOUT).unwrap();
        assert_eq!((output.is_success, output.exit_code), (false, Some(3)));
        assert_eq!(output.errors, "PIN=hunter2\ncbde\n/");
    }

    #[test]
    fn the_exit_status_survives_a_host_that_ignores_children() {
        let _lock = lock_signals();
        let previous_handler = unsafe { libc::signal(libc::SIGCHLD, libc::SIG_IGN) };
        let output = run_script("exit 0", None, COMMAND_TIMEOUT);
        let replaced_handler = unsafe { libc::signal(libc::SIGCHLD, previous_handler) };
        assert!(output.unwrap().is_success);
        assert_eq!(replaced_handler, libc::SIG_IGN);
    }

    #[test]
    fn the_output_is_kept_apart_and_never_cut_off() {
        let _lock = lock_signals();
        let run_query = |script: &str| {
            let mut invocation = script_invocation(script, None);
            invocation.has_output = true;
            SystemRunner::new(&|_| {}).run(&invocation)
        };
        let script = "head -c 100000 /dev/zero | tr '\\0' e >&2; seq 20000";
        let output = run_query(script).unwrap();
        assert_eq!(output.text.lines().count(), 20000);
        assert_eq!(output.errors, "e".repeat(MAX_ERROR_SIZE));
        let error = run_query("yes | head -c 2000000").err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::FileTooLarge);
    }

    #[test]
    fn no_command_runs_past_the_deadline() {
        let _lock = lock_signals();
        let start_time = Instant::now();
        let deadline = start_time + Duration::from_millis(50);
        let runner = SystemRunner::with_deadline(&|_| {}, deadline);
        for script in ["exec sleep 60", "exit 0"] {
            let error = runner.run(&script_invocation(script, None)).err().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        }
        assert!(start_time.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn a_child_outlives_its_standard_error() {
        let _lock = lock_signals();
        let output = run_script("kill -PIPE $$; echo alive >&2", None, COMMAND_TIMEOUT).unwrap();
        assert!(output.is_success);
        assert_eq!(output.errors, "alive");
    }

    #[test]
    fn a_child_that_hangs_is_killed() {
        let _lock = lock_signals();
        let start_time = Instant::now();
        for script in ["exec sleep 60", "exec sleep 60 2>&-"] {
            let error = run_script(script, None, Duration::from_millis(50))
                .err()
                .unwrap();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        }
        assert!(start_time.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn failures_are_reported_without_secrets() {
        let _lock = lock_signals();
        let reports = RefCell::new(Vec::new());
        let on_failure = |text: &str| reports.borrow_mut().push(text.to_owned());
        let runner = SystemRunner::new(&on_failure);
        runner.run(&script_invocation("true", None)).unwrap();
        runner
            .run(&script_invocation("echo broken >&2; false", Some("cbde")))
            .unwrap();
        assert_eq!(reports.into_inner(), ["/bin/sh: broken"]);
    }
}
