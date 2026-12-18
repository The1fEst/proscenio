use proscenio_protocol::Event;
use proscenio_protocol::system::locate;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::errors::describe_path_error;
use crate::files::{create_dirs, replace_file};
use crate::output::emit;
use crate::pacman::run_relayed;

const BACKUP_DIR: &str = "/var/lib/proscenio/backup";

pub trait CommandRunner {
    fn run(&mut self, program: &str, args: &[&str]) -> bool;
    fn run_quietly(&mut self, program: &str, args: &[&str]) -> bool;
    fn report(&mut self, line: &str);
}

pub struct LiveRunner;

impl CommandRunner for LiveRunner {
    fn run(&mut self, program: &str, args: &[&str]) -> bool {
        emit(&Event::Line(format!("{program} {}", args.join(" "))));
        match run_relayed(program, args) {
            Ok(status) => status.success(),
            Err(message) => {
                emit(&Event::Line(message));
                false
            }
        }
    }

    fn run_quietly(&mut self, program: &str, args: &[&str]) -> bool {
        run_discarding_output(program, args)
    }

    fn report(&mut self, line: &str) {
        emit(&Event::Line(line.to_owned()));
    }
}

pub struct TextRunner;

impl CommandRunner for TextRunner {
    fn run(&mut self, program: &str, args: &[&str]) -> bool {
        println!("{program} {}", args.join(" "));
        match Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .status()
        {
            Ok(status) => status.success(),
            Err(error) => {
                println!("could not run {program}: {error}");
                false
            }
        }
    }

    fn run_quietly(&mut self, program: &str, args: &[&str]) -> bool {
        run_discarding_output(program, args)
    }

    fn report(&mut self, line: &str) {
        println!("{line}");
    }
}

fn run_discarding_output(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

pub struct Host<R: CommandRunner> {
    root: PathBuf,
    backup_dir: PathBuf,
    runner: R,
}

impl<R: CommandRunner> Host<R> {
    pub fn live(runner: R) -> Self {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        Host::new(
            PathBuf::from("/"),
            Path::new(BACKUP_DIR).join(seconds.to_string()),
            runner,
        )
    }

    pub fn new(root: PathBuf, backup_dir: PathBuf, runner: R) -> Self {
        Host {
            root,
            backup_dir,
            runner,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn locate(&self, path: &str) -> PathBuf {
        locate(&self.root, path)
    }

    pub fn read(&self, path: &str) -> Option<String> {
        fs::read_to_string(self.locate(path)).ok()
    }

    pub fn read_bytes(&self, path: &str) -> Option<Vec<u8>> {
        fs::read(self.locate(path)).ok()
    }

    pub fn exists(&self, path: &str) -> bool {
        self.locate(path).exists()
    }

    pub fn run(&mut self, program: &str, args: &[&str]) -> bool {
        self.runner.run(program, args)
    }

    pub fn run_quietly(&mut self, program: &str, args: &[&str]) -> bool {
        self.runner.run_quietly(program, args)
    }

    pub fn report(&mut self, line: &str) {
        self.runner.report(line);
    }

    pub fn back_up(&mut self, path: &str) -> Result<(), String> {
        let source = self.locate(path);
        let target = locate(&self.backup_dir, path);
        match fs::symlink_metadata(&target) {
            Ok(_) => return Ok(()),
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(describe_path_error(&target, error));
            }
            Err(_) => {}
        }
        if let Some(parent) = target.parent() {
            create_dirs(parent)?;
        }
        fs::copy(&source, &target).map_err(|error| describe_path_error(&source, error))?;
        self.report(&format!("backed up {path} to {}", target.display()));
        Ok(())
    }

    pub fn replace(&mut self, path: &str, bytes: &[u8], mode: u32) -> Result<(), String> {
        let target = self.locate(path);
        if let Some(parent) = target.parent() {
            create_dirs(parent)?;
        }
        replace_file(&target, bytes, mode)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::rc::Rc;

    #[derive(Clone, Default)]
    pub struct FakeRunner {
        calls: Rc<RefCell<Vec<String>>>,
        lines: Rc<RefCell<Vec<String>>>,
        failing_calls: Rc<RefCell<HashSet<String>>>,
    }

    impl FakeRunner {
        pub fn fail(&self, call: &str) {
            self.failing_calls.borrow_mut().insert(call.to_owned());
        }

        pub fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }

        pub fn lines(&self) -> Vec<String> {
            self.lines.borrow().clone()
        }

        fn call(&mut self, program: &str, args: &[&str]) -> bool {
            let call = format!("{program} {}", args.join(" "));
            let is_ok = !self.failing_calls.borrow().contains(&call);
            self.calls.borrow_mut().push(call);
            is_ok
        }
    }

    impl CommandRunner for FakeRunner {
        fn run(&mut self, program: &str, args: &[&str]) -> bool {
            self.call(program, args)
        }

        fn run_quietly(&mut self, program: &str, args: &[&str]) -> bool {
            self.call(program, args)
        }

        fn report(&mut self, line: &str) {
            self.lines.borrow_mut().push(line.to_owned());
        }
    }

    pub struct Scratch {
        root: PathBuf,
        pub runner: FakeRunner,
    }

    impl Scratch {
        pub fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("proscenio-host-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("system")).unwrap();
            Scratch {
                root,
                runner: FakeRunner::default(),
            }
        }

        pub fn host(&self) -> Host<FakeRunner> {
            Host::new(
                self.root.join("system"),
                self.root.join("backup"),
                self.runner.clone(),
            )
        }

        pub fn locate(&self, path: &str) -> PathBuf {
            locate(&self.root.join("system"), path)
        }

        pub fn write(&self, path: &str, text: &str) {
            let target = self.locate(path);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, text).unwrap();
        }

        pub fn read(&self, path: &str) -> Option<String> {
            fs::read_to_string(self.locate(path)).ok()
        }

        pub fn read_backup(&self, path: &str) -> Option<String> {
            fs::read_to_string(locate(&self.root.join("backup"), path)).ok()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn the_text_runner_succeeds_only_when_the_program_exits_with_zero() {
        let cases = [
            ("/bin/sh", vec!["-c", "exit 0"], true),
            ("/bin/sh", vec!["-c", "exit 3"], false),
            ("/nonexistent/program", vec![], false),
        ];
        for (program, args, expected) in cases {
            assert_eq!(
                TextRunner.run(program, &args),
                expected,
                "{program} {args:?}"
            );
        }
    }

    #[test]
    fn a_replaced_file_is_backed_up_once_with_its_first_contents() {
        let scratch = Scratch::new("backup");
        scratch.write("/etc/pam.d/login", "first\n");
        let mut host = scratch.host();
        host.back_up("/etc/pam.d/login").unwrap();
        host.replace("/etc/pam.d/login", b"second\n", 0o644)
            .unwrap();
        host.back_up("/etc/pam.d/login").unwrap();
        host.replace("/etc/pam.d/login", b"third\n", 0o644).unwrap();
        assert_eq!(scratch.read("/etc/pam.d/login").as_deref(), Some("third\n"));
        assert_eq!(
            scratch.read_backup("/etc/pam.d/login").as_deref(),
            Some("first\n")
        );
        let names: Vec<_> = fs::read_dir(scratch.locate("/etc/pam.d"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["login"]);
        assert_eq!(scratch.runner.lines().len(), 1);
    }
}
