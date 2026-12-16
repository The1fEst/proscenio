use gtk4::glib;
use std::path::Path;

use super::dotfiles::{
    GIT_ENVIRONMENT, GIT_TIMEOUT_SECONDS, Status, parse_commit_count, parse_commit_log,
    remove_repository_variables, run_git,
};
use super::{BRANCH, REPOSITORY, Updates};
use crate::core::{paths, process};

const CACHE_NAME: &str = "shell.git";
const VERSION: &str = env!("PROSCENIO_VERSION");
const SHORT_SHA_LENGTH: usize = 7;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installed_commit_is_the_hash_in_the_build_version() {
        assert_eq!(installed_commit("r204.e28f698"), Some("e28f698"));
        assert_eq!(installed_commit("0.1.0"), None);
        assert_eq!(installed_commit("r12."), None);
    }

    use crate::services::updates::dotfiles::tests::TempDir;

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
}
