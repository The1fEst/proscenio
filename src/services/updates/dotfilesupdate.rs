use gtk4::glib;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::rc::Rc;

use super::dotfiles::{GIT_ENVIRONMENT, GIT_TIMEOUT_SECONDS, Registration, check_paths};
use super::manager::build_dependency_install;
use super::runner::{FAILED_STATUS, LoggedCommand, Session};
use super::{HELPER, Job, Review, Updates};
use crate::core::{paths, process};

const BUILD_ROOT: &str = "dotfiles";
const MAKEPKG_LINE: [&str; 4] = ["makepkg", "-Acfsi", "--nocheck", "--noconfirm"];
const MISSING_DEPENDENCIES_STATUS: i32 = 127;
const QUERY_TIMEOUT_SECONDS: &str = "60";
const DEPENDENCY_KEYS: [&str; 2] = ["depends", "makedepends"];

pub(super) struct PackageBuild {
    pub registration: Registration,
    pub package_dir: PathBuf,
    pub missing_dependencies: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct SourceInfo {
    name: String,
    version: String,
    dependencies: Vec<String>,
}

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
                if status != 0 {
                    updates.end(status);
                    return;
                }
                glib::spawn_future_local(async move {
                    updates.update_dotfiles_package(registration).await;
                });
            },
        )
        .is_some()
    }

    async fn update_dotfiles_package(&self, registration: Registration) {
        let Some(package) = registration.package.clone() else {
            self.run_dotfiles_install(&registration);
            return;
        };
        match self
            .plan_package_build(registration.clone(), &package)
            .await
        {
            Ok(Some(build)) => {
                if !self.start_session(Job::Dotfiles, Review::default(), Some(build)) {
                    self.push_log("Could not start the update");
                    self.end(FAILED_STATUS);
                }
            }
            Ok(None) => self.run_dotfiles_install(&registration),
            Err(message) => {
                self.push_log(&message);
                self.end(FAILED_STATUS);
            }
        }
    }

    async fn plan_package_build(
        &self,
        registration: Registration,
        package: &Path,
    ) -> Result<Option<PackageBuild>, String> {
        check_paths(&registration)?;
        let package_dir = registration.repository.join(package);
        let output = self
            .run_query(&["makepkg", "--printsrcinfo"], Some(&package_dir))
            .await
            .ok_or("Could not run makepkg")?;
        if !output.status.success() {
            return Err(describe_failure("makepkg --printsrcinfo", &output));
        }
        let info = parse_source_info(
            &String::from_utf8_lossy(&output.stdout),
            std::env::consts::ARCH,
        )?;

        let output = self
            .run_query(&["pacman", "-Q", &info.name], None)
            .await
            .ok_or("Could not run pacman -Q")?;
        let installed_version = read_installed_version(&output, &info.name)?;
        if installed_version.as_deref() == Some(info.version.as_str()) {
            self.push_log(&format!("{} {} is installed", info.name, info.version));
            return Ok(None);
        }
        self.push_log(&format!(
            "{} {} → {}",
            info.name,
            installed_version.as_deref().unwrap_or("none"),
            info.version
        ));
        let missing_dependencies = self.find_missing_dependencies(&info.dependencies).await?;
        Ok(Some(PackageBuild {
            registration,
            package_dir,
            missing_dependencies,
        }))
    }

    async fn run_query(&self, line: &[&str], current_dir: Option<&Path>) -> Option<Output> {
        self.push_log(&format!(
            "$ timeout {QUERY_TIMEOUT_SECONDS} {}",
            line.join(" ")
        ));
        let mut command = process::command(&["timeout", QUERY_TIMEOUT_SECONDS]);
        command.args(line).env("LC_ALL", "C");
        if let Some(dir) = current_dir {
            command.current_dir(dir);
        }
        process::capture(command).await
    }

    async fn find_missing_dependencies(
        &self,
        dependencies: &[String],
    ) -> Result<Vec<String>, String> {
        if dependencies.is_empty() {
            return Ok(Vec::new());
        }
        let line: Vec<&str> = ["pacman", "-T"]
            .into_iter()
            .chain(dependencies.iter().map(String::as_str))
            .collect();
        let output = self
            .run_query(&line, None)
            .await
            .ok_or("Could not run pacman -T")?;
        let missing_dependencies: Vec<String> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        match output.status.code() {
            Some(0) => Ok(Vec::new()),
            Some(MISSING_DEPENDENCIES_STATUS) if !missing_dependencies.is_empty() => {
                Ok(missing_dependencies)
            }
            _ => Err(describe_failure("pacman -T", &output)),
        }
    }

    pub(super) fn start_package_build(&self, session: &Rc<Session>) {
        let Some(build) = &session.package_build else {
            session.close();
            return;
        };
        let build_root = paths::cache().join(BUILD_ROOT);
        let build_path = |name: &str| build_root.join(name).to_string_lossy().into_owned();
        let build_command = LoggedCommand {
            text: MAKEPKG_LINE.join(" "),
            line: MAKEPKG_LINE.map(str::to_owned).into(),
            current_dir: Some(build.package_dir.clone()),
            environment: vec![
                ("PACMAN_AUTH", HELPER.to_owned()),
                ("BUILDDIR", build_path("build")),
                ("PKGDEST", build_path("packages")),
                ("SRCDEST", build_path("sources")),
            ],
        };
        let names: Vec<&str> = build
            .missing_dependencies
            .iter()
            .map(|dependency| strip_version(dependency))
            .collect();
        let dependency_command = build_dependency_install(session.manager, &names)
            .filter(|_| !names.is_empty())
            .map(|line| LoggedCommand {
                text: line.join(" "),
                line: line.into_iter().map(str::to_owned).collect(),
                current_dir: None,
                environment: Vec::new(),
            });
        let Some(dependency_command) = dependency_command else {
            if !names.is_empty() {
                self.push_log(
                    "No paru or yay: missing dependencies come from the repositories only",
                );
            }
            self.run_forwarded(session, build_command, |_| {}, |session| session.close());
            return;
        };
        let updates = self.clone();
        self.run_forwarded(
            session,
            dependency_command,
            |_| {},
            move |session| {
                updates.run_forwarded(session, build_command, |_| {}, |session| session.close());
            },
        );
    }

    pub(super) fn run_dotfiles_install(&self, registration: &Registration) {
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

fn describe_failure(command_text: &str, output: &Output) -> String {
    let error_text = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if !error_text.is_empty() {
        return error_text;
    }
    match output.status.code() {
        Some(code) => format!("{command_text} failed with exit code {code}"),
        None => format!("{command_text} was stopped"),
    }
}

fn parse_source_info(text: &str, architecture: &str) -> Result<SourceInfo, String> {
    let mut names = Vec::new();
    let (mut epoch, mut pkgver, mut pkgrel) = (None, None, None);
    let mut dependency_keys: Vec<&str> = Vec::new();
    let mut base_lists: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut package_lists: HashMap<&str, Vec<&str>> = HashMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        let is_dependency = DEPENDENCY_KEYS.iter().any(|dependency_key| {
            key == *dependency_key
                || key
                    .strip_prefix(dependency_key)
                    .and_then(|suffix| suffix.strip_prefix('_'))
                    == Some(architecture)
        });
        match key {
            "pkgname" => names.push(value),
            "epoch" => epoch = Some(value),
            "pkgver" => pkgver = Some(value),
            "pkgrel" => pkgrel = Some(value),
            _ if is_dependency => {
                if !dependency_keys.contains(&key) {
                    dependency_keys.push(key);
                }
                let lists = if names.is_empty() {
                    &mut base_lists
                } else {
                    &mut package_lists
                };
                let list = lists.entry(key).or_default();
                if !value.is_empty() {
                    list.push(value);
                }
            }
            _ => {}
        }
    }
    let mut dependencies: Vec<String> = Vec::new();
    for key in dependency_keys {
        let list = package_lists.get(key).or(base_lists.get(key));
        for dependency in list.into_iter().flatten() {
            if !dependencies
                .iter()
                .any(|known_dependency| known_dependency == dependency)
            {
                dependencies.push((*dependency).to_owned());
            }
        }
    }
    let [name] = names[..] else {
        return Err("The PKGBUILD must build exactly one package".to_owned());
    };
    if !is_package_name(name) {
        return Err(format!("{name} is not a package name"));
    }
    let (Some(pkgver), Some(pkgrel)) = (pkgver, pkgrel) else {
        return Err("The PKGBUILD has no pkgver or pkgrel".to_owned());
    };
    if let Some(dependency) = dependencies
        .iter()
        .find(|dependency| dependency.starts_with('-'))
    {
        return Err(format!("{dependency} is not a dependency"));
    }
    Ok(SourceInfo {
        name: name.to_owned(),
        version: format_version(epoch, pkgver, pkgrel),
        dependencies,
    })
}

fn strip_version(dependency: &str) -> &str {
    dependency
        .split(['<', '>', '='])
        .next()
        .unwrap_or(dependency)
}

fn is_package_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '.'])
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"@._+-".contains(&byte))
}

fn format_version(epoch: Option<&str>, pkgver: &str, pkgrel: &str) -> String {
    match epoch.filter(|epoch| *epoch != "0") {
        Some(epoch) => format!("{epoch}:{pkgver}-{pkgrel}"),
        None => format!("{pkgver}-{pkgrel}"),
    }
}

fn read_installed_version(output: &Output, name: &str) -> Result<Option<String>, String> {
    if !output.status.success() {
        let is_missing = String::from_utf8_lossy(&output.stderr).contains("was not found");
        return if is_missing {
            Ok(None)
        } else {
            Err(describe_failure("pacman -Q", output))
        };
    }
    Ok(parse_installed_version(
        &String::from_utf8_lossy(&output.stdout),
        name,
    ))
}

fn parse_installed_version(text: &str, name: &str) -> Option<String> {
    let (installed_name, version) = text.lines().next()?.split_once(' ')?;
    (installed_name == name).then(|| version.trim().to_owned())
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

    const SOURCE_INFO: &str = "pkgbase = dots
\tpkgdesc = Everything the configs run on
\tpkgver = 1.0
\tpkgrel = 7
\tarch = any
\tdepends = fish
\tdepends = bibata-cursor-theme-bin
\tdepends = kitty>=0.40
\tmakedepends = git
\tdepends_x86_64 = x86-tool
\tdepends_aarch64 = arm-tool
\tcheckdepends = tester
\toptdepends = mpvpaper: video wallpapers

pkgname = dots
";

    #[test]
    fn the_source_info_gives_the_name_the_version_and_the_dependencies() {
        assert_eq!(
            parse_source_info(SOURCE_INFO, "x86_64"),
            Ok(SourceInfo {
                name: "dots".to_owned(),
                version: "1.0-7".to_owned(),
                dependencies: [
                    "fish",
                    "bibata-cursor-theme-bin",
                    "kitty>=0.40",
                    "git",
                    "x86-tool"
                ]
                .map(str::to_owned)
                .into(),
            })
        );
        assert_eq!(
            parse_source_info(SOURCE_INFO, "aarch64").map(|info| info.dependencies.len()),
            Ok(5)
        );
        let epoch_source_info = SOURCE_INFO.replace("\tpkgrel = 7", "\tpkgrel = 7\n\tepoch = 2");
        assert_eq!(
            parse_source_info(&epoch_source_info, "x86_64").map(|info| info.version),
            Ok("2:1.0-7".to_owned())
        );
    }

    #[test]
    fn a_package_section_replaces_the_base_list_of_the_same_key() {
        let override_source_info = format!("{SOURCE_INFO}\tdepends = fish\n\tdepends = only=1.0\n");
        assert_eq!(
            parse_source_info(&override_source_info, "x86_64").map(|info| info.dependencies),
            Ok(["fish", "only=1.0", "git", "x86-tool"]
                .map(str::to_owned)
                .into())
        );
        let empty_override_source_info = format!("{SOURCE_INFO}\tdepends = \n");
        assert_eq!(
            parse_source_info(&empty_override_source_info, "x86_64").map(|info| info.dependencies),
            Ok(["git", "x86-tool"].map(str::to_owned).into())
        );
    }

    #[test]
    fn source_info_that_could_steer_pacman_is_refused() {
        let cases = [
            SOURCE_INFO.replace("pkgname = dots", "pkgname = dots\n\npkgname = more"),
            SOURCE_INFO.replace("pkgname = dots", ""),
            SOURCE_INFO.replace("pkgname = dots", "pkgname = -dots"),
            SOURCE_INFO.replace("pkgname = dots", "pkgname = .dots"),
            SOURCE_INFO.replace("pkgname = dots", "pkgname = do ts"),
            SOURCE_INFO.replace("\tpkgver = 1.0\n", ""),
            SOURCE_INFO.replace("\tpkgrel = 7\n", ""),
            SOURCE_INFO.replace("depends = fish\n\tdepends", "depends = --sudo=x\n\tdepends"),
        ];
        for text in cases {
            assert!(parse_source_info(&text, "x86_64").is_err(), "{text}");
        }
    }

    #[test]
    fn an_aur_helper_gets_the_names_of_the_missing_dependencies() {
        assert_eq!(strip_version("kitty>=0.40"), "kitty");
        assert_eq!(strip_version("glibc<3"), "glibc");
        assert_eq!(strip_version("foo=1.0-2"), "foo");
        assert_eq!(strip_version("fish"), "fish");
    }

    #[test]
    fn a_version_matches_pacman_only_with_its_epoch_when_that_is_not_zero() {
        assert_eq!(format_version(None, "1.0", "7"), "1.0-7");
        assert_eq!(format_version(Some("0"), "1.0", "7"), "1.0-7");
        assert_eq!(format_version(Some("1"), "r12.abc", "1"), "1:r12.abc-1");
        assert_eq!(
            parse_installed_version("dots 1:r12.abc-1\n", "dots"),
            Some("1:r12.abc-1".to_owned())
        );
        assert_eq!(parse_installed_version("dots-git 1.0-7\n", "dots"), None);
        assert_eq!(parse_installed_version("", "dots"), None);
    }

    #[test]
    fn only_a_missing_package_reads_as_not_installed() {
        let run = |script: &str| {
            std::process::Command::new("sh")
                .args(["-c", script])
                .output()
                .unwrap()
        };
        assert_eq!(
            read_installed_version(&run("echo dots 1.0-7"), "dots"),
            Ok(Some("1.0-7".to_owned()))
        );
        assert_eq!(
            read_installed_version(
                &run("echo \"error: package 'dots' was not found\" >&2; exit 1"),
                "dots"
            ),
            Ok(None)
        );
        assert_eq!(
            read_installed_version(&run("exit 124"), "dots"),
            Err("pacman -Q failed with exit code 124".to_owned())
        );
    }

    #[test]
    fn a_failure_without_error_output_is_named_by_its_exit_code() {
        let run = |script: &str| {
            std::process::Command::new("sh")
                .args(["-c", script])
                .output()
                .unwrap()
        };
        assert_eq!(
            describe_failure("pacman -T", &run("echo locked >&2; exit 1")),
            "locked"
        );
        assert_eq!(
            describe_failure("pacman -T", &run("exit 3")),
            "pacman -T failed with exit code 3"
        );
        assert_eq!(
            describe_failure("pacman -T", &run("kill -TERM $$")),
            "pacman -T was stopped"
        );
    }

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
