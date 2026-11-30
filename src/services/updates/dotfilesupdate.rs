use std::path::Path;

use super::Updates;
use super::dotfiles::{GIT_ENVIRONMENT, GIT_TIMEOUT_SECONDS, Registration};
use super::runner::{FAILED_STATUS, LoggedCommand};

impl Updates {
    pub(super) fn start_dotfiles_update(&self) -> bool {
        let Some(registration) = self.dotfiles.borrow().clone() else {
            return false;
        };
        let line: Vec<String> = [
            "timeout",
            GIT_TIMEOUT_SECONDS,
            "git",
            "-C",
            &registration.repository.to_string_lossy(),
            "pull",
            "--ff-only",
        ]
        .map(str::to_owned)
        .into();
        let updates = self.clone();
        self.run_logged(
            &LoggedCommand {
                text: line.join(" "),
                line,
                current_dir: None,
                environment: GIT_ENVIRONMENT
                    .map(|(name, value)| (name, value.to_owned()))
                    .into(),
            },
            |_| {},
            move |status| {
                if status == 0 {
                    updates.run_dotfiles_install(&registration);
                } else {
                    updates.end(status);
                }
            },
        )
        .is_some()
    }

    fn run_dotfiles_install(&self, registration: &Registration) {
        let line = resolve_install_line(&registration.repository, &registration.install_command);
        let updates = self.clone();
        let child_pid = self.run_logged(
            &LoggedCommand {
                text: registration.install_command.join(" "),
                line,
                current_dir: Some(registration.repository.clone()),
                environment: Vec::new(),
            },
            |_| {},
            move |status| updates.end(status),
        );
        if child_pid.is_none() {
            self.push_log(&format!(
                "Could not start {}",
                registration.install_command[0]
            ));
            self.end(FAILED_STATUS);
        }
    }
}

fn resolve_install_line(repository: &Path, install_command: &[String]) -> Vec<String> {
    let mut line = install_command.to_vec();
    if let Some(program) = line.first_mut()
        && program.contains('/')
        && !program.starts_with('/')
    {
        *program = repository.join(&*program).to_string_lossy().into_owned();
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_install_program_runs_from_the_repository() {
        let repository = Path::new("/home/user/dots");
        let line = |install_command: &[&str]| {
            let install_command: Vec<String> =
                install_command.iter().copied().map(str::to_owned).collect();
            resolve_install_line(repository, &install_command)
        };
        assert_eq!(
            line(&["./install.sh", "configs"]),
            ["/home/user/dots/./install.sh", "configs"]
        );
        assert_eq!(line(&["bin/install"]), ["/home/user/dots/bin/install"]);
        assert_eq!(
            line(&["/usr/bin/make", "install"]),
            ["/usr/bin/make", "install"]
        );
        assert_eq!(line(&["make", "./install"]), ["make", "./install"]);
    }
}
