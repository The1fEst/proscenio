use gtk4::glib;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};
use toml_edit::DocumentMut;

use super::{Commit, Job, Updates};
use crate::core::i18n::{tr, trn};
use crate::core::{paths, process};

const REGISTRATION_FILE: &str = "dotfiles.toml";
const COMMIT_HASH_LENGTH: usize = 40;
pub(super) const GIT_TIMEOUT_SECONDS: &str = "120";
pub(super) const GIT_ENVIRONMENT: [(&str, &str); 4] = [
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_ASKPASS", ""),
    ("SSH_ASKPASS_REQUIRE", "never"),
    ("LC_ALL", "C"),
];
// `git rev-parse --local-env-vars` without `GIT_CONFIG_COUNT` and `GIT_CONFIG_PARAMETERS`, which carry
// the user's settings. `GIT_DIR` outranks `-C`, and git sets it for hooks.
const REPOSITORY_VARIABLES: [&str; 13] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registration {
    pub name: String,
    pub repository: PathBuf,
    pub commit: String,
    pub package: Option<PathBuf>,
    pub install_command: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    UpToDate,
    Behind(i32),
    NoUpstream,
    CheckFailed,
}

impl Status {
    pub fn summary(self) -> String {
        match self {
            Status::UpToDate => tr("Up to date"),
            Status::Behind(count) => trn("%1 commit behind", "%1 commits behind", count as u64),
            Status::NoUpstream => tr("No upstream branch"),
            Status::CheckFailed => tr("Could not check for updates"),
        }
    }
}

pub(super) fn read_registration() -> Option<Registration> {
    let path = paths::state().join(REGISTRATION_FILE);
    let text = std::fs::read_to_string(&path).ok()?;
    match parse_registration(&text).and_then(|registration| {
        check_paths(&registration)?;
        Ok(registration)
    }) {
        Ok(registration) => Some(registration),
        Err(error) => {
            eprintln!("{}: {error}", path.display());
            None
        }
    }
}

fn parse_registration(text: &str) -> Result<Registration, String> {
    let document = text
        .parse::<DocumentMut>()
        .map_err(|error| error.to_string())?;
    let read_string = |key: &str| {
        document
            .get(key)
            .and_then(|item| item.as_str())
            .filter(|value| !value.contains('\0'))
            .ok_or_else(|| format!("{key} must be a string"))
    };

    let name = read_string("name")?;
    if name.trim().is_empty() || name.chars().any(char::is_control) {
        return Err("name must be a non-empty line".to_owned());
    }
    let repository = PathBuf::from(read_string("repository")?);
    if !repository.is_absolute() || !has_only_named_components(&repository) {
        return Err("repository must be an absolute path without ..".to_owned());
    }
    let commit = read_string("commit")?;
    if !is_commit_hash(commit) {
        return Err("commit must be a full lowercase commit hash".to_owned());
    }
    let package = match document.get("package") {
        None => None,
        Some(_) => {
            let package = PathBuf::from(read_string("package")?);
            if package.as_os_str().is_empty()
                || package.is_absolute()
                || !has_only_named_components(&package)
            {
                return Err("package must be a relative path without ..".to_owned());
            }
            Some(package)
        }
    };
    let install_command = document
        .get("install")
        .and_then(|item| item.as_array())
        .and_then(|array| {
            array
                .iter()
                .map(|value| value.as_str().filter(|text| !text.contains('\0')))
                .map(|text| text.map(str::to_owned))
                .collect::<Option<Vec<String>>>()
        })
        .filter(|line| line.first().is_some_and(|program| !program.is_empty()))
        .ok_or_else(|| "install must be a non-empty array of strings".to_owned())?;

    Ok(Registration {
        name: name.to_owned(),
        repository,
        commit: commit.to_owned(),
        package,
        install_command,
    })
}

fn has_only_named_components(path: &Path) -> bool {
    path.components()
        .all(|component| matches!(component, Component::RootDir | Component::Normal(_)))
}

fn is_commit_hash(text: &str) -> bool {
    text.len() == COMMIT_HASH_LENGTH
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn check_paths(registration: &Registration) -> Result<(), String> {
    let repository = &registration.repository;
    if std::fs::symlink_metadata(repository.join(".git")).is_err() {
        return Err(format!("{} is not a git work tree", repository.display()));
    }
    let Some(package) = &registration.package else {
        return Ok(());
    };
    let describe =
        |error: std::io::Error| format!("{}: {error}", repository.join(package).display());
    let package_dir = repository.join(package).canonicalize().map_err(describe)?;
    if !package_dir.starts_with(repository.canonicalize().map_err(describe)?) {
        return Err(format!(
            "{} is outside the repository",
            package_dir.display()
        ));
    }
    if !package_dir.join("PKGBUILD").is_file() {
        return Err(format!("{} has no PKGBUILD", package_dir.display()));
    }
    Ok(())
}

impl Updates {
    pub(super) fn refresh_dotfiles(&self) {
        if self.job.get() == Some(Job::Dotfiles) || self.is_refreshing_dotfiles.replace(true) {
            self.is_dotfiles_refresh_queued.set(true);
            return;
        }
        self.is_dotfiles_refresh_queued.set(false);
        let registration = read_registration();
        self.dotfiles.replace(registration.clone());
        let Some(registration) = registration else {
            self.is_refreshing_dotfiles.set(false);
            self.dotfiles_status.set(Status::default());
            self.dotfiles_commits.replace(Vec::new());
            self.listeners.notify();
            return;
        };
        self.listeners.notify();
        let updates = self.clone();
        glib::spawn_future_local(async move {
            updates.load_dotfiles_commits(&registration).await;
            updates.is_refreshing_dotfiles.set(false);
            updates.listeners.notify();
            if updates.is_dotfiles_refresh_queued.replace(false) {
                updates.refresh_dotfiles();
            }
        });
    }

    pub(super) async fn load_dotfiles_commits(&self, registration: &Registration) -> Status {
        let (status, commits) = check_repository(registration).await;
        self.dotfiles_status.set(status);
        self.dotfiles_commits.replace(commits);
        status
    }
}

async fn check_repository(registration: &Registration) -> (Status, Vec<Commit>) {
    let failure = (Status::CheckFailed, Vec::new());
    let no_upstream = (Status::NoUpstream, Vec::new());
    let repository = &registration.repository;
    let Some(head) = run_git(&["git"], repository, &["symbolic-ref", "--quiet", "HEAD"]).await
    else {
        return failure;
    };
    match head.status.code() {
        Some(0) => {}
        Some(1) => return no_upstream,
        _ => return failure,
    }
    let branch = String::from_utf8_lossy(&head.stdout).trim().to_owned();
    let Some(upstream) = run_git(
        &["git"],
        repository,
        &["for-each-ref", "--format=%(upstream)", &branch],
    )
    .await
    .filter(|output| output.status.success()) else {
        return failure;
    };
    let upstream = String::from_utf8_lossy(&upstream.stdout).trim().to_owned();
    if upstream.is_empty() {
        return no_upstream;
    }
    let has_fetched = run_git(
        &["timeout", GIT_TIMEOUT_SECONDS, "git"],
        repository,
        &["fetch", "--quiet"],
    )
    .await
    .is_some_and(|output| output.status.success());
    if !has_fetched {
        return failure;
    }
    let range = format!("{}..{upstream}", registration.commit);
    let count = run_git(&["git"], repository, &["rev-list", "--count", &range])
        .await
        .filter(|output| output.status.success())
        .and_then(|output| parse_commit_count(&String::from_utf8_lossy(&output.stdout)));
    let log = run_git(&["git"], repository, &["log", "--format=%H%x09%s", &range])
        .await
        .filter(|output| output.status.success());
    let (Some(count), Some(log)) = (count, log) else {
        return failure;
    };
    let status = if count > 0 {
        Status::Behind(count)
    } else {
        Status::UpToDate
    };
    (
        status,
        parse_commit_log(&String::from_utf8_lossy(&log.stdout)),
    )
}

pub(super) async fn run_git(
    launcher: &[&str],
    repository: &Path,
    arguments: &[&str],
) -> Option<Output> {
    process::capture(build_git_command(launcher, repository, arguments)).await
}

pub(super) fn build_git_command(
    launcher: &[&str],
    repository: &Path,
    arguments: &[&str],
) -> Command {
    let mut command = process::command(launcher);
    remove_repository_variables(&mut command);
    command
        .arg("-C")
        .arg(repository)
        .args(arguments)
        .envs(GIT_ENVIRONMENT);
    command
}

pub(super) fn remove_repository_variables(command: &mut Command) {
    for name in REPOSITORY_VARIABLES {
        command.env_remove(name);
    }
}

pub(super) fn parse_commit_count(text: &str) -> Option<i32> {
    let count = text.trim().parse::<u64>().ok()?;
    Some(i32::try_from(count).unwrap_or(i32::MAX))
}

pub(super) fn parse_commit_log(text: &str) -> Vec<Commit> {
    text.lines()
        .filter_map(|line| {
            let (sha, subject) = line.split_once('\t')?;
            Some(Commit {
                sha: sha.to_owned(),
                subject: subject.to_owned(),
            })
        })
        .collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const COMMIT: &str = "040c4e44a926ab1f94fcea110a313445daa7ae7c";

    fn build_registration(repository: &Path, package: Option<&str>) -> Registration {
        Registration {
            name: "dots".to_owned(),
            repository: repository.to_owned(),
            commit: COMMIT.to_owned(),
            package: package.map(PathBuf::from),
            install_command: vec!["./install.sh".to_owned(), "configs".to_owned()],
        }
    }

    pub(in crate::services::updates) struct TempDir(pub(in crate::services::updates) PathBuf);

    impl TempDir {
        pub(in crate::services::updates) fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("proscenio-dotfiles-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            TempDir(root)
        }

        pub(in crate::services::updates) fn run_git(
            &self,
            dir: &str,
            arguments: &[&str],
        ) -> String {
            let output = build_git_command(&["git"], &self.0.join(dir), arguments)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env_remove("GIT_CONFIG_COUNT")
                .env_remove("GIT_CONFIG_PARAMETERS")
                .env("GIT_AUTHOR_NAME", "a")
                .env("GIT_AUTHOR_EMAIL", "a@a")
                .env("GIT_COMMITTER_NAME", "a")
                .env("GIT_COMMITTER_EMAIL", "a@a")
                .output()
                .unwrap();
            assert!(output.status.success(), "{arguments:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        }

        pub(in crate::services::updates) fn commit(&self, dir: &str, subject: &str) -> String {
            self.run_git(dir, &["commit", "--allow-empty", "--quiet", "-m", subject]);
            self.run_git(dir, &["rev-parse", "HEAD"])
        }

        fn check(&self, registration: &Registration) -> (Status, Vec<Commit>) {
            glib::MainContext::new().block_on(check_repository(registration))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_registration_reads_every_key() {
        let text = r#"
name = "dots"
repository = "/home/user/dots"
commit = "040c4e44a926ab1f94fcea110a313445daa7ae7c"
package = "pkg/dots"
install = ["./install.sh", "configs"]
"#;
        assert_eq!(
            parse_registration(text),
            Ok(build_registration(
                Path::new("/home/user/dots"),
                Some("pkg/dots")
            ))
        );
        let without_package = text.replace("package = \"pkg/dots\"\n", "");
        assert_eq!(
            parse_registration(&without_package),
            Ok(build_registration(Path::new("/home/user/dots"), None))
        );
    }

    #[test]
    fn an_invalid_registration_is_refused() {
        let valid_entries = [
            ("name", r#""dots""#),
            ("repository", r#""/home/user/dots""#),
            ("commit", r#""040c4e44a926ab1f94fcea110a313445daa7ae7c""#),
            ("package", r#""pkg/dots""#),
            ("install", r#"["./install.sh", "configs"]"#),
        ];
        let cases = [
            ("name", None),
            ("name", Some(r#""  ""#)),
            ("name", Some(r#""a\nb""#)),
            ("name", Some("3")),
            ("repository", None),
            ("repository", Some(r#""home/user/dots""#)),
            ("repository", Some(r#""/home/user/../dots""#)),
            ("commit", None),
            ("commit", Some(r#""040c4e4""#)),
            (
                "commit",
                Some(r#""040C4E44A926AB1F94FCEA110A313445DAA7AE7C""#),
            ),
            (
                "commit",
                Some(r#""040c4e44a926ab1f94fcea110a313445daa7ae7g""#),
            ),
            ("package", Some(r#""""#)),
            ("package", Some(r#""/pkg/dots""#)),
            ("package", Some(r#""../pkg""#)),
            ("package", Some(r#""pkg/../../x""#)),
            ("package", Some("[]")),
            ("install", None),
            ("install", Some("[]")),
            ("install", Some(r#"[""]"#)),
            ("install", Some(r#""./install.sh""#)),
            ("install", Some(r#"["./install.sh", 3]"#)),
            ("install", Some(r#"["./install.sh\u0000"]"#)),
        ];
        for (key, replacement) in cases {
            let text: String = valid_entries
                .iter()
                .filter_map(|&(name, value)| {
                    let value = if name == key { replacement? } else { value };
                    Some(format!("{name} = {value}\n"))
                })
                .collect();
            assert!(parse_registration(&text).is_err(), "{text}");
        }
        assert!(parse_registration("name = ").is_err());
    }

    #[test]
    fn a_registration_needs_a_work_tree_and_a_package_inside_it() {
        let temp_dir = TempDir::new("paths");
        let repository = temp_dir.0.join("dots");
        std::fs::create_dir_all(repository.join("pkg/dots")).unwrap();
        std::fs::create_dir_all(temp_dir.0.join("outside")).unwrap();
        std::fs::write(temp_dir.0.join("outside/PKGBUILD"), "").unwrap();
        std::os::unix::fs::symlink(temp_dir.0.join("outside"), repository.join("pkg/link"))
            .unwrap();
        assert!(check_paths(&build_registration(&repository, None)).is_err());
        temp_dir.run_git("dots", &["init", "--quiet"]);
        assert_eq!(check_paths(&build_registration(&repository, None)), Ok(()));
        assert!(check_paths(&build_registration(&repository, Some("pkg/dots"))).is_err());
        std::fs::write(repository.join("pkg/dots/PKGBUILD"), "").unwrap();
        assert_eq!(
            check_paths(&build_registration(&repository, Some("pkg/dots"))),
            Ok(())
        );
        assert!(check_paths(&build_registration(&repository, Some("pkg/missing"))).is_err());
        assert!(check_paths(&build_registration(&repository, Some("pkg/link"))).is_err());
    }

    #[test]
    fn the_count_and_the_log_come_from_git_output() {
        assert_eq!(parse_commit_count("3\n"), Some(3));
        assert_eq!(parse_commit_count("4294967299"), Some(i32::MAX));
        assert_eq!(parse_commit_count(""), None);
        assert_eq!(parse_commit_count("-1"), None);
        assert_eq!(
            parse_commit_log("0123\tBar: clock\tand tabs\nno tab\nabcd\tDocs\n"),
            [
                Commit {
                    sha: "0123".to_owned(),
                    subject: "Bar: clock\tand tabs".to_owned()
                },
                Commit {
                    sha: "abcd".to_owned(),
                    subject: "Docs".to_owned()
                }
            ]
        );
    }

    #[test]
    fn git_commands_ignore_a_repository_named_by_the_environment() {
        let temp_dir = TempDir::new("environment");
        let foreign_repository = temp_dir.0.join("foreign");
        let foreign_objects = temp_dir.0.join("foreign-objects");
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["commits", "dotfiles"].map(|module| {
                format!(
                    "services::updates::{module}::tests::\
                     a_check_counts_the_upstream_commits_after_the_installed_one"
                )
            }))
            .arg("--exact")
            .env("GIT_DIR", &foreign_repository)
            .env("GIT_WORK_TREE", &temp_dir.0)
            .env("GIT_INDEX_FILE", temp_dir.0.join("index"))
            .env("GIT_OBJECT_DIRECTORY", &foreign_objects)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("2 passed; 0 failed"), "{text}");
        assert!(!foreign_repository.exists() && !foreign_objects.exists());
    }

    #[test]
    fn a_check_counts_the_upstream_commits_after_the_installed_one() {
        let temp_dir = TempDir::new("check");
        temp_dir.run_git(".", &["init", "--quiet", "--bare", "origin"]);
        temp_dir.run_git(".", &["clone", "--quiet", "origin", "author"]);
        let installed_commit = temp_dir.commit("author", "First");
        temp_dir.run_git("author", &["push", "--quiet", "origin", "HEAD"]);
        temp_dir.run_git(".", &["clone", "--quiet", "origin", "dots"]);
        let registration = Registration {
            commit: installed_commit,
            ..build_registration(&temp_dir.0.join("dots"), None)
        };
        assert_eq!(
            temp_dir.check(&registration),
            (Status::UpToDate, Vec::new())
        );

        temp_dir.commit("author", "Second");
        let third_commit = temp_dir.commit("author", "Third");
        temp_dir.run_git("author", &["push", "--quiet", "origin", "HEAD"]);
        let (status, commits) = temp_dir.check(&registration);
        assert_eq!(status, Status::Behind(2));
        assert_eq!(
            commits
                .iter()
                .map(|commit| commit.subject.as_str())
                .collect::<Vec<_>>(),
            ["Third", "Second"]
        );
        assert_eq!(commits[0].sha, third_commit);

        temp_dir.run_git("dots", &["remote", "set-url", "origin", "/nonexistent"]);
        assert_eq!(
            temp_dir.check(&registration),
            (Status::CheckFailed, Vec::new())
        );
        temp_dir.run_git("dots", &["branch", "--quiet", "--unset-upstream"]);
        assert_eq!(
            temp_dir.check(&registration),
            (Status::NoUpstream, Vec::new())
        );
        temp_dir.run_git("dots", &["checkout", "--quiet", "--detach"]);
        assert_eq!(
            temp_dir.check(&registration),
            (Status::NoUpstream, Vec::new())
        );
        let missing_repository = build_registration(&temp_dir.0.join("missing"), None);
        assert_eq!(
            temp_dir.check(&missing_repository),
            (Status::CheckFailed, Vec::new())
        );
    }

    #[test]
    fn a_status_names_what_the_check_found() {
        assert_eq!(Status::UpToDate.summary(), tr("Up to date"));
        assert_eq!(
            Status::Behind(2).summary(),
            trn("%1 commit behind", "%1 commits behind", 2)
        );
        assert_eq!(Status::NoUpstream.summary(), tr("No upstream branch"));
        assert_eq!(
            Status::CheckFailed.summary(),
            tr("Could not check for updates")
        );
    }
}
