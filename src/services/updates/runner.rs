use gtk4::glib;
use proscenio_protocol::{Decoder, Event, Message, Request};
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::rc::Rc;

use super::dotfiles::remove_repository_variables;
use super::dotfilesupdate::PackageBuild;
use super::flatpak::build_update_commands;
use super::manager::{aur_query, aur_upgrade, build_aur_install, package_manager};
use super::output::{
    decode_events, elapsed_text, exit_code, spawn_with_merged_output, stage_text, visible_text,
    watch_output,
};
use super::packages::{private_database_dir, version_change};
use super::{BRANCH, HELPER, Job, REPOSITORY, Review, Updates};
use crate::core::i18n::trf;
use crate::core::{paths, process};
use crate::services::updates::updateprogress::UpdateProgress;

pub(super) const FAILED_STATUS: i32 = 1 << 8;
const SHELL_UPDATE: &str = "exec 2>&1
set -e
mkdir -p \"$1\"
cd \"$1\"
curl -fsSLO \"$2\"
makepkg -Acfsi --noconfirm
systemctl --user restart proscenio";
const SHELL_COMMAND: &str = "makepkg -Acfsi --noconfirm && systemctl --user restart proscenio";

pub(super) struct LoggedCommand {
    pub text: String,
    pub line: Vec<String>,
    pub current_dir: Option<PathBuf>,
    pub environment: Vec<(&'static str, String)>,
}

impl LoggedCommand {
    fn build_scope_command(&self) -> Command {
        let mut command = process::own_scope(None, &self.line);
        remove_repository_variables(&mut command);
        if let Some(dir) = &self.current_dir {
            command.current_dir(dir);
        }
        for (name, value) in &self.environment {
            command.env(name, value);
        }
        command
    }
}

pub(super) struct Session {
    stdin: RefCell<Option<ChildStdin>>,
    job: Job,
    pub manager: &'static str,
    pub package_build: Option<PackageBuild>,
    socket_and_token: RefCell<Option<(String, Vec<u8>)>>,
    review: Review,
    aur_names: RefCell<Vec<String>>,
    includes_aur: Cell<bool>,
    is_forwarding: Cell<bool>,
    is_ok: Cell<bool>,
    package_index: Cell<u32>,
}

pub(super) fn send_request(stdin: &RefCell<Option<ChildStdin>>, request: Request) {
    if let Some(stdin) = stdin.borrow_mut().as_mut() {
        let _ = stdin.write_all(&request.encode());
    }
}

pub(super) fn close_input(stdin: &RefCell<Option<ChildStdin>>) {
    send_request(stdin, Request::Quit);
    stdin.borrow_mut().take();
}

impl Session {
    fn send(&self, request: Request) {
        send_request(&self.stdin, request);
    }

    pub(super) fn close(&self) {
        close_input(&self.stdin);
    }
}

impl Updates {
    pub(super) fn end(&self, status: i32) {
        let elapsed = elapsed_text(glib::monotonic_time() - self.start_time_micros.get());
        let summary = match exit_code(status) {
            Some(0) => trf("Finished in %1", &[&elapsed]),
            Some(code) => trf(
                "Failed with exit code %1 after %2",
                &[&code.to_string(), &elapsed],
            ),
            None => trf("Stopped after %1", &[&elapsed]),
        };
        if status == 0
            && let Some(progress) = self.progress.borrow_mut().as_mut()
        {
            progress.finish();
        }
        self.push_log(&format!("\n{summary}"));
        self.session.take();
        self.review.take();
        if self.job.take() == Some(Job::System) && status == 0 {
            super::pluginrebuild::check();
        }
        self.last_job_succeeded.set(Some(status == 0));
        self.listeners.notify();
        self.refresh();
    }

    pub(super) fn run_logged(
        &self,
        command: &LoggedCommand,
        on_line: impl Fn(&str) + 'static,
        on_exit: impl FnOnce(i32) + 'static,
    ) -> Option<u32> {
        let (child, reader) = spawn_with_merged_output(command.build_scope_command())?;
        self.push_log(&format!("$ {}", command.text));

        let updates = self.clone();
        let on_bytes = process::split_lines(move |line: Option<&str>| {
            let Some(line) = line else {
                return;
            };
            let line = visible_text(line);
            updates.push_log(&line);
            on_line(&line);
        });
        watch_output(reader, glib::Pid(child.id() as i32), on_bytes, on_exit);
        Some(child.id())
    }

    pub(super) fn start_session(
        &self,
        job: Job,
        review: Review,
        package_build: Option<PackageBuild>,
    ) -> bool {
        if review.is_flatpak_only() {
            self.progress.replace(Some(UpdateProgress::system(
                0,
                0,
                false,
                review.flatpak_updates.len(),
            )));
            self.run_flatpak_after(&review, 0);
            return true;
        }
        let Some(manager) = package_manager() else {
            return false;
        };
        let mode = choose_session_mode(job);
        let mut command = process::own_scope(None, &["pkexec", HELPER, mode]);
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let Ok(mut child) = command.spawn() else {
            return false;
        };
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return false;
        };
        self.push_log(&format!("$ pkexec {HELPER} {mode}"));
        let session = Rc::new(Session {
            stdin: RefCell::new(Some(stdin)),
            job,
            manager,
            package_build,
            socket_and_token: RefCell::new(None),
            review,
            aur_names: RefCell::new(Vec::new()),
            includes_aur: Cell::new(false),
            is_forwarding: Cell::new(false),
            is_ok: Cell::new(true),
            package_index: Cell::new(0),
        });
        self.session.replace(Some(session.clone()));

        let mut decoder = Decoder::default();
        let updates = self.clone();
        let on_bytes = {
            let session = session.clone();
            move |bytes: Option<&[u8]>| {
                for message in decode_events(&mut decoder, bytes) {
                    match message {
                        Ok(event) => updates.handle_session_event(&session, event),
                        Err(error) => updates.push_log(&format!("protocol error: {error:?}")),
                    }
                }
            }
        };

        let updates = self.clone();
        let pid = glib::Pid(child.id() as i32);
        watch_output(stdout, pid, on_bytes, move |code| {
            let status = if code == 0 && !session.is_ok.get() {
                FAILED_STATUS
            } else {
                code
            };
            match &session.package_build {
                Some(build) if status == 0 => updates.run_dotfiles_install(&build.registration),
                Some(_) => updates.end(status),
                None => updates.run_flatpak_after(&session.review, status),
            }
        });
        true
    }

    pub(super) fn show_event(&self, event: &Event, package_index: &Cell<u32>) {
        if let Some(progress) = self.progress.borrow_mut().as_mut() {
            progress.handle_event(event);
        }
        self.output_listeners.notify();
        match event {
            Event::Stage(stage) => self.push_log(stage_text(*stage)),
            Event::Transaction {
                package_count,
                download_bytes,
            } => self.push_log(&format!(
                "Packages ({package_count}), {} to download",
                glib::format_size(*download_bytes)
            )),
            Event::Package {
                index, count, name, ..
            } => {
                if package_index.replace(*index) != *index {
                    self.push_log(&format!("({index}/{count}) {name}"));
                }
            }
            Event::Hook { index, count, name } => {
                self.push_log(&format!("({index}/{count}) {name}"));
            }
            Event::Line(line) => self.push_log(&visible_text(line)),
            Event::Done {
                is_ok: false,
                message,
            } => {
                let lines: Vec<String> = message.lines().map(visible_text).collect();
                self.push_log(&lines.join("\n"));
            }
            Event::Ready { .. }
            | Event::Done { .. }
            | Event::Download { .. }
            | Event::Planned(_) => {}
        }
    }

    fn handle_session_event(&self, session: &Rc<Session>, event: Event) {
        self.show_event(&event, &session.package_index);
        match event {
            Event::Ready {
                version,
                socket,
                token,
            } => {
                if version != proscenio_protocol::VERSION {
                    self.push_log(&format!(
                        "{HELPER} speaks protocol {version}, the shell {}",
                        proscenio_protocol::VERSION
                    ));
                    session.is_ok.set(false);
                    session.close();
                    return;
                }
                session.socket_and_token.replace(Some((socket, token)));
                match session.job {
                    Job::System => self.install_plan(session),
                    Job::Shell => self.start_build(session),
                    Job::Dotfiles => self.start_package_build(session),
                    Job::Install => {
                        session
                            .aur_names
                            .replace(session.review.aur_packages.clone());
                        self.start_aur(session);
                    }
                }
            }
            Event::Done { is_ok, .. } => {
                session.package_index.set(0);
                if !is_ok {
                    session.is_ok.set(false);
                }
                if session.is_forwarding.get() {
                    return;
                }
                if is_ok && session.includes_aur.get() {
                    self.start_aur(session);
                } else {
                    session.close();
                }
            }
            Event::Stage(_)
            | Event::Transaction { .. }
            | Event::Package { .. }
            | Event::Hook { .. }
            | Event::Line(_)
            | Event::Download { .. }
            | Event::Planned(_) => {}
        }
    }

    fn install_plan(&self, session: &Rc<Session>) {
        let changes = session.review.changes.clone();
        let aur_names: Vec<String> = session
            .review
            .aur_packages
            .iter()
            .filter_map(|line| version_change(line))
            .map(|(name, _, _)| name.to_owned())
            .collect();
        let has_aur = aur_query(session.manager).is_some();
        self.progress.replace(Some(UpdateProgress::system(
            changes.len(),
            aur_names.len(),
            has_aur,
            session.review.flatpak_updates.len(),
        )));
        session.includes_aur.set(has_aur && !aur_names.is_empty());
        session.aur_names.replace(aur_names);
        self.output_listeners.notify();
        session.send(Request::Upgrade {
            changes,
            private_path: private_database_dir().to_string_lossy().into_owned(),
        });
    }

    fn start_aur(&self, session: &Rc<Session>) {
        if let Some(progress) = self.progress.borrow_mut().as_mut() {
            progress.start_aur();
        }
        let names = session.aur_names.borrow().clone();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let line = if session.job == Job::Install {
            build_aur_install(session.manager, &names)
        } else {
            aur_upgrade(session.manager, &names)
        };
        let updates = self.clone();
        self.run_forwarded(
            session,
            LoggedCommand {
                text: line.join(" "),
                line: line.into_iter().map(str::to_owned).collect(),
                current_dir: None,
                environment: Vec::new(),
            },
            move |line| {
                if let Some(progress) = updates.progress.borrow_mut().as_mut() {
                    progress.handle_aur_line(line);
                }
            },
            |session| session.close(),
        );
    }

    fn start_build(&self, session: &Rc<Session>) {
        let line: Vec<String> = [
            "bash".to_owned(),
            "-c".to_owned(),
            SHELL_UPDATE.to_owned(),
            "bash".to_owned(),
            paths::cache()
                .join("package")
                .to_string_lossy()
                .into_owned(),
            format!("https://raw.githubusercontent.com/{REPOSITORY}/{BRANCH}/packaging/PKGBUILD"),
        ]
        .into();
        self.run_forwarded(
            session,
            LoggedCommand {
                text: SHELL_COMMAND.to_owned(),
                line,
                current_dir: None,
                environment: vec![("PACMAN_AUTH", HELPER.to_owned())],
            },
            |_| {},
            |session| session.close(),
        );
    }

    pub(super) fn run_forwarded(
        &self,
        session: &Rc<Session>,
        mut command: LoggedCommand,
        on_line: impl Fn(&str) + 'static,
        on_success: impl FnOnce(&Rc<Session>) + 'static,
    ) {
        let Some((socket, token)) = session.socket_and_token.borrow().clone() else {
            session.close();
            return;
        };
        session.is_forwarding.set(true);
        command
            .environment
            .push((proscenio_protocol::SOCKET_VARIABLE, socket));
        command.environment.push((
            proscenio_protocol::TOKEN_VARIABLE,
            proscenio_protocol::hex(&token),
        ));
        let child_pid = self.run_logged(&command, on_line, {
            let session = session.clone();
            move |status| {
                if status == 0 && session.is_ok.get() {
                    on_success(&session);
                } else {
                    session.is_ok.set(false);
                    session.close();
                }
            }
        });
        match child_pid {
            Some(pid) => session.send(Request::Allow(pid)),
            None => {
                self.push_log(&format!("Could not start {}", command.text));
                session.is_ok.set(false);
                session.close();
            }
        }
    }

    fn run_flatpak_after(&self, review: &Review, status: i32) {
        let commands = build_update_commands(&review.flatpak_updates);
        if status != 0 || commands.is_empty() {
            self.end(status);
            return;
        }
        if let Some(progress) = self.progress.borrow_mut().as_mut() {
            progress.start_flatpak();
        }
        self.output_listeners.notify();
        self.run_flatpak(commands, true);
    }

    fn run_flatpak(&self, mut commands: Vec<Vec<String>>, is_ok: bool) {
        if commands.is_empty() {
            self.end(if is_ok { 0 } else { FAILED_STATUS });
            return;
        }
        let line = commands.remove(0);
        let updates = self.clone();
        let child_pid = self.run_logged(
            &LoggedCommand {
                text: line.join(" "),
                line,
                current_dir: None,
                environment: Vec::new(),
            },
            |_| {},
            move |status| {
                updates.run_flatpak(commands, is_ok && status == 0);
            },
        );
        if child_pid.is_none() {
            self.push_log("Could not start Flatpak");
            self.end(FAILED_STATUS);
        }
    }
}

fn choose_session_mode(job: Job) -> &'static str {
    match job {
        Job::System | Job::Shell | Job::Dotfiles => "session",
        Job::Install => "install-session",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn a_logged_command_keeps_its_environment_and_drops_git_s_repository() {
        let command = LoggedCommand {
            text: String::new(),
            line: vec!["git".to_owned(), "pull".to_owned()],
            current_dir: None,
            environment: vec![("LC_ALL", "C".to_owned())],
        }
        .build_scope_command();
        let environment: Vec<_> = command.get_envs().collect();
        for (name, value) in [
            ("LC_ALL", Some("C")),
            ("GIT_DIR", None),
            ("GIT_WORK_TREE", None),
            ("GIT_INDEX_FILE", None),
        ] {
            let expected_variable = (OsStr::new(name), value.map(OsStr::new));
            assert!(environment.contains(&expected_variable), "{name}");
        }
    }

    #[test]
    fn every_session_mode_has_a_polkit_action_of_its_own() {
        let policy = include_str!("../../../packaging/dev.fEst.Proscenio.policy");
        for (job, mode) in [
            (Job::System, "session"),
            (Job::Shell, "session"),
            (Job::Dotfiles, "session"),
            (Job::Install, "install-session"),
        ] {
            assert_eq!(choose_session_mode(job), mode);
            assert_eq!(
                policy
                    .matches(&format!("exec.argv1\">{mode}</annotate>"))
                    .count(),
                1,
                "{mode}"
            );
        }
    }
}
