use gtk4::glib;
use std::path::Path;
use std::process::{Command, Output};

use super::{BRANCH, REPOSITORY, Updates};
use crate::core::i18n::{tr, trn};
use crate::core::{paths, process};

const GIT_TIMEOUT_SECONDS: &str = "120";
const GIT_ENVIRONMENT: [(&str, &str); 4] = [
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

const CACHE_NAME: &str = "shell.git";
const VERSION: &str = env!("PROSCENIO_VERSION");
const SHORT_SHA_LENGTH: usize = 7;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    UpToDate,
    Behind(i32),
    CheckFailed,
}

impl Status {
    pub fn summary(self) -> String {
        match self {
            Status::UpToDate => tr("Up to date"),
            Status::Behind(count) => trn("%1 commit behind", "%1 commits behind", count as u64),
            Status::CheckFailed => tr("Could not check for updates"),
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Commit {
    pub sha: String,
    pub subject: String,
}

impl Commit {
    pub fn short_sha(&self) -> &str {
        self.sha.get(..SHORT_SHA_LENGTH).unwrap_or(&self.sha)
    }
}

impl Updates {
    pub(super) fn refresh_shell(&self) {
        if installed_commit(VERSION).is_none() {
            return;
        }
        if self.is_refreshing_shell.replace(true) {
            self.is_shell_refresh_queued.set(true);
            return;
        }
        self.listeners.notify();
        let updates = self.clone();
        glib::spawn_future_local(async move {
            updates.load_commits().await;
            updates.is_refreshing_shell.set(false);
            updates.listeners.notify();
            if updates.is_shell_refresh_queued.replace(false) {
                updates.refresh_shell();
            }
        });
    }

    pub(super) async fn load_commits(&self) -> Status {
        let Some(installed) = installed_commit(VERSION) else {
            return Status::CheckFailed;
        };
        let remote = format!("https://github.com/{REPOSITORY}.git");
        let (status, commits) =
            check_shell(&remote, &paths::cache().join(CACHE_NAME), installed).await;
        self.shell_status.set(status);
        self.commits.replace(commits);
        status
    }
}

fn installed_commit(version: &str) -> Option<&str> {
    let (count, hash) = version.strip_prefix('r')?.split_once('.')?;
    let is_numeric = !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit());
    (is_numeric && !hash.is_empty()).then_some(hash)
}

async fn check_shell(remote: &str, cache: &Path, installed: &str) -> (Status, Vec<Commit>) {
    let failure = (Status::CheckFailed, Vec::new());
    if !fetch_cache(remote, cache).await {
        return failure;
    }
    let Some(lookup) = run_git(
        &["git"],
        cache,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{installed}^{{commit}}"),
        ],
    )
    .await
    else {
        return failure;
    };
    match lookup.status.code() {
        Some(0) => {}
        Some(1) => return (Status::UpToDate, Vec::new()),
        _ => return failure,
    }
    let range = format!("{installed}..FETCH_HEAD");
    let count = run_git(&["git"], cache, &["rev-list", "--count", &range])
        .await
        .filter(|output| output.status.success())
        .and_then(|output| parse_commit_count(&String::from_utf8_lossy(&output.stdout)));
    let log = run_git(&["git"], cache, &["log", "--format=%H%x09%s", &range])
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

async fn fetch_cache(remote: &str, cache: &Path) -> bool {
    if !cache.exists() {
        return clone_cache(remote, cache).await && fetch_branch(cache).await;
    }
    if fetch_branch(cache).await {
        return true;
    }
    if is_repository(cache).await {
        return false;
    }
    let _ = std::fs::remove_dir_all(cache);
    clone_cache(remote, cache).await && fetch_branch(cache).await
}

async fn is_repository(cache: &Path) -> bool {
    run_git(&["git"], cache, &["rev-parse", "--git-dir"])
        .await
        .is_some_and(|output| output.status.success())
}

async fn fetch_branch(cache: &Path) -> bool {
    run_git(
        &["timeout", GIT_TIMEOUT_SECONDS, "git"],
        cache,
        &["fetch", "--quiet", "origin", BRANCH],
    )
    .await
    .is_some_and(|output| output.status.success())
}

async fn clone_cache(remote: &str, cache: &Path) -> bool {
    let mut command = process::command(&[
        "timeout",
        GIT_TIMEOUT_SECONDS,
        "git",
        "clone",
        "--quiet",
        "--bare",
        "--filter=tree:0",
        "--single-branch",
        "--branch",
        BRANCH,
        remote,
    ]);
    remove_repository_variables(&mut command);
    command.arg(cache).envs(GIT_ENVIRONMENT);
    process::capture(command)
        .await
        .is_some_and(|output| output.status.success())
}

async fn run_git(launcher: &[&str], repository: &Path, arguments: &[&str]) -> Option<Output> {
    process::capture(build_git_command(launcher, repository, arguments)).await
}

fn build_git_command(launcher: &[&str], repository: &Path, arguments: &[&str]) -> Command {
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

fn parse_commit_count(text: &str) -> Option<i32> {
    let count = text.trim().parse::<u64>().ok()?;
    Some(i32::try_from(count).unwrap_or(i32::MAX))
}

fn parse_commit_log(text: &str) -> Vec<Commit> {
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
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn the_installed_commit_is_the_hash_in_the_build_version() {
        assert_eq!(installed_commit("r204.e28f698"), Some("e28f698"));
        assert_eq!(installed_commit("0.1.0"), None);
        assert_eq!(installed_commit("r12."), None);
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("proscenio-commits-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            TempDir(root)
        }

        fn run_git(&self, dir: &str, arguments: &[&str]) -> String {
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

        fn commit(&self, dir: &str, subject: &str) -> String {
            self.run_git(dir, &["commit", "--allow-empty", "--quiet", "-m", subject]);
            self.run_git(dir, &["rev-parse", "HEAD"])
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn build_remote(temp_dir: &TempDir) -> String {
        temp_dir.run_git(".", &["init", "--quiet", "-b", "main", "origin"]);
        temp_dir.run_git("origin", &["config", "uploadpack.allowFilter", "true"]);
        format!("file://{}", temp_dir.0.join("origin").display())
    }

    fn check(remote: &str, cache: &Path, installed: &str) -> (Status, Vec<Commit>) {
        glib::MainContext::new().block_on(check_shell(remote, cache, installed))
    }

    #[test]
    fn a_check_counts_the_upstream_commits_after_the_installed_one() {
        let temp_dir = TempDir::new("shell-check");
        let remote = build_remote(&temp_dir);
        let cache = temp_dir.0.join("cache/shell.git");
        let installed_commit = temp_dir.commit("origin", "First");
        let short_commit = &installed_commit[..SHORT_SHA_LENGTH];
        assert_eq!(
            check(&remote, &cache, short_commit),
            (Status::UpToDate, Vec::new())
        );

        temp_dir.commit("origin", "Second");
        let third_commit = temp_dir.commit("origin", "Third");
        let (status, commits) = check(&remote, &cache, short_commit);
        assert_eq!(status, Status::Behind(2));
        assert_eq!(
            commits
                .iter()
                .map(|commit| commit.subject.as_str())
                .collect::<Vec<_>>(),
            ["Third", "Second"]
        );
        assert_eq!(commits[0].sha, third_commit);
    }

    #[test]
    fn a_commit_missing_upstream_counts_as_up_to_date() {
        let temp_dir = TempDir::new("shell-unknown");
        let remote = build_remote(&temp_dir);
        temp_dir.commit("origin", "First");
        assert_eq!(
            check(&remote, &temp_dir.0.join("shell.git"), "deadbee"),
            (Status::UpToDate, Vec::new())
        );
    }

    #[test]
    fn an_unreachable_remote_fails_the_check() {
        let temp_dir = TempDir::new("shell-unreachable");
        let remote = build_remote(&temp_dir);
        let cache = temp_dir.0.join("shell.git");
        let installed_commit = temp_dir.commit("origin", "First");
        assert_eq!(
            check("file:///nonexistent", &cache, &installed_commit),
            (Status::CheckFailed, Vec::new())
        );
        assert_eq!(
            check(&remote, &cache, &installed_commit).0,
            Status::UpToDate
        );
        std::fs::remove_dir_all(temp_dir.0.join("origin")).unwrap();
        assert_eq!(
            check(&remote, &cache, &installed_commit),
            (Status::CheckFailed, Vec::new())
        );
        assert!(cache.join("HEAD").is_file());
    }

    #[test]
    fn a_broken_cache_is_recreated() {
        let temp_dir = TempDir::new("shell-broken");
        let remote = build_remote(&temp_dir);
        let installed_commit = temp_dir.commit("origin", "First");
        let cache = temp_dir.0.join("shell.git");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("HEAD"), "garbage").unwrap();
        assert_eq!(
            check(&remote, &cache, &installed_commit),
            (Status::UpToDate, Vec::new())
        );
    }

    #[test]
    fn a_hash_shorter_than_its_short_form_is_shown_whole() {
        let commit = Commit {
            sha: "abc".to_owned(),
            subject: String::new(),
        };
        assert_eq!(commit.short_sha(), "abc");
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
            .arg(
                "services::updates::commits::tests::\
                 a_check_counts_the_upstream_commits_after_the_installed_one",
            )
            .arg("--exact")
            .env("GIT_DIR", &foreign_repository)
            .env("GIT_WORK_TREE", &temp_dir.0)
            .env("GIT_INDEX_FILE", temp_dir.0.join("index"))
            .env("GIT_OBJECT_DIRECTORY", &foreign_objects)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("1 passed; 0 failed"), "{text}");
        assert!(!foreign_repository.exists() && !foreign_objects.exists());
    }

    #[test]
    fn a_status_names_what_the_check_found() {
        assert_eq!(Status::UpToDate.summary(), tr("Up to date"));
        assert_eq!(
            Status::Behind(2).summary(),
            trn("%1 commit behind", "%1 commits behind", 2)
        );
        assert_eq!(
            Status::CheckFailed.summary(),
            tr("Could not check for updates")
        );
    }
}
