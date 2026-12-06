use gtk4::{gio, glib};
use proscenio_protocol::Change;
use std::path::Path;

use super::dotfiles::{Status, read_registration};
use super::flatpak::FlatpakUpdate;
use super::packages::{LOCAL_DATABASE, version_change};
use super::reboot::find_reboot_packages;
use super::{Job, Updates};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    UpToDate,
    CheckFailed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Review {
    pub changes: Vec<Change>,
    pub aur_packages: Vec<String>,
    pub flatpak_updates: Vec<FlatpakUpdate>,
    pub reboot_packages: Vec<String>,
}

impl Review {
    pub fn count(&self) -> usize {
        self.changes.len() + self.aur_packages.len() + self.flatpak_updates.len()
    }

    pub fn is_flatpak_only(&self) -> bool {
        self.changes.is_empty() && self.aur_packages.is_empty() && !self.flatpak_updates.is_empty()
    }
}

fn choose_commit_notice(is_loaded: bool, commit_count: usize) -> Option<Notice> {
    if !is_loaded {
        return Some(Notice::CheckFailed);
    }
    (commit_count == 0).then_some(Notice::UpToDate)
}

fn choose_dotfiles_notice(status: Status) -> Option<Notice> {
    match status {
        Status::Behind(_) => None,
        Status::UpToDate => Some(Notice::UpToDate),
        Status::NoUpstream | Status::CheckFailed => Some(Notice::CheckFailed),
    }
}

impl Updates {
    pub(super) fn review_dotfiles(&self) {
        if self.is_refreshing_dotfiles.replace(true) {
            self.abandon();
            return;
        }
        let registration = read_registration();
        self.dotfiles.replace(registration.clone());
        let Some(registration) = registration else {
            self.is_refreshing_dotfiles.set(false);
            self.dotfiles_status.set(Status::default());
            self.dotfiles_commits.replace(Vec::new());
            self.notice.set(Some(Notice::CheckFailed));
            self.abandon();
            return;
        };
        let updates = self.clone();
        let start_count = self.start_count.get();
        glib::spawn_future_local(async move {
            let status = updates.load_dotfiles_commits(&registration).await;
            updates.is_refreshing_dotfiles.set(false);
            let is_awaiting_review = updates.start_count.get() == start_count
                && updates.job.get() == Some(Job::Dotfiles)
                && !updates.is_installing.get();
            if !is_awaiting_review {
                updates.listeners.notify();
                if updates.job.get().is_none() && updates.is_dotfiles_refresh_queued.get() {
                    updates.refresh_dotfiles();
                }
                return;
            }
            match choose_dotfiles_notice(status) {
                Some(notice) => {
                    updates.notice.set(Some(notice));
                    updates.abandon();
                }
                None => {
                    updates.review.replace(Some(Review::default()));
                    updates.listeners.notify();
                }
            }
        });
    }

    pub(super) fn review_shell(&self) {
        let updates = self.clone();
        glib::spawn_future_local(async move {
            let is_loaded = updates.load_commits().await != Status::CheckFailed;
            if updates.job.get() != Some(Job::Shell) || updates.is_installing.get() {
                return;
            }
            let commit_count = updates.commits.borrow().len();
            match choose_commit_notice(is_loaded, commit_count) {
                Some(notice) => {
                    updates.notice.set(Some(notice));
                    updates.abandon();
                }
                None => {
                    updates.review.replace(Some(Review::default()));
                    updates.listeners.notify();
                }
            }
        });
    }

    pub(super) fn review_system(&self) {
        let updates = self.clone();
        let start_count = self.start_count.get();
        glib::spawn_future_local(async move {
            let plan_result = updates.load_system_plan().await;
            if !updates.is_awaiting_system_review(start_count) {
                return;
            }
            let plan = match plan_result {
                Ok(plan) => plan,
                Err(message) => {
                    updates.fail_system_check(&message);
                    return;
                }
            };
            for line in &plan.log_lines {
                updates.push_log(line);
            }
            let Some(aur_packages) = plan.aur_packages else {
                updates.has_package_check_failed.set(true);
                updates.fail_system_check("Could not list the AUR packages to update");
                return;
            };
            updates.show_plan(
                &plan.changes,
                aur_packages.clone(),
                plan.flatpak_updates.clone(),
            );
            if plan.changes.is_empty() && aur_packages.is_empty() && plan.flatpak_updates.is_empty()
            {
                updates.notice.set(Some(Notice::UpToDate));
                updates.abandon();
            } else {
                updates.open_review(
                    plan.changes,
                    aur_packages,
                    plan.flatpak_updates,
                    start_count,
                );
            }
        });
    }

    fn fail_system_check(&self, message: &str) {
        self.push_log(message);
        self.notice.set(Some(Notice::CheckFailed));
        self.abandon();
    }

    fn is_awaiting_system_review(&self, start_count: u32) -> bool {
        self.start_count.get() == start_count && self.job.get() == Some(Job::System)
    }

    fn open_review(
        &self,
        changes: Vec<Change>,
        aur_packages: Vec<String>,
        flatpak_updates: Vec<FlatpakUpdate>,
        start_count: u32,
    ) {
        let installed_packages: Vec<(String, String)> = changes
            .iter()
            .filter(|change| !change.to.is_empty())
            .map(|change| (change.name.clone(), change.from.clone()))
            .chain(
                aur_packages
                    .iter()
                    .filter_map(|line| version_change(line))
                    .map(|(name, from, _)| (name.to_owned(), from.to_owned())),
            )
            .collect();
        let updates = self.clone();
        glib::spawn_future_local(async move {
            let reboot_packages = gio::spawn_blocking(move || {
                find_reboot_packages(Path::new(LOCAL_DATABASE), &installed_packages)
            })
            .await
            .unwrap_or_default();
            if !updates.is_awaiting_system_review(start_count) {
                return;
            }
            updates.review.replace(Some(Review {
                changes,
                aur_packages,
                flatpak_updates,
                reboot_packages,
            }));
            updates.listeners.notify();
        });
    }

    pub fn confirm(&self) {
        let Some(review) = self.review.take() else {
            return;
        };
        let Some(job) = self.job.get() else {
            return;
        };
        self.is_installing.set(true);
        self.start_time_micros.set(glib::monotonic_time());
        let is_started = match job {
            Job::Dotfiles => self.start_dotfiles_update(),
            Job::System | Job::Shell | Job::Install => self.start_session(job, review, None),
        };
        if !is_started {
            self.push_log("Could not start the update");
            self.last_job_succeeded.set(Some(false));
            self.abandon();
            return;
        }
        self.listeners.notify();
        self.output_listeners.notify();
    }

    pub fn cancel(&self) {
        if self.job.get().is_none() || self.is_installing.get() {
            return;
        }
        self.abandon();
    }

    pub(super) fn abandon(&self) {
        self.session.take();
        self.review.take();
        self.is_installing.set(false);
        self.job.set(None);
        self.listeners.notify();
        self.output_listeners.notify();
        if self.is_package_refresh_queued.get() {
            self.refresh_packages();
        }
        if self.is_dotfiles_refresh_queued.get() {
            self.refresh_dotfiles();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::flatpak::Installation;
    use super::*;

    #[test]
    fn a_shell_refresh_opens_no_dialog_when_it_failed_or_found_no_commit() {
        assert_eq!(choose_commit_notice(false, 0), Some(Notice::CheckFailed));
        assert_eq!(choose_commit_notice(false, 5), Some(Notice::CheckFailed));
        assert_eq!(choose_commit_notice(true, 0), Some(Notice::UpToDate));
        assert_eq!(choose_commit_notice(true, 3), None);
    }

    #[test]
    fn a_dotfiles_update_opens_a_dialog_only_with_commits_to_pull() {
        assert_eq!(choose_dotfiles_notice(Status::Behind(2)), None);
        assert_eq!(
            choose_dotfiles_notice(Status::UpToDate),
            Some(Notice::UpToDate)
        );
        assert_eq!(
            choose_dotfiles_notice(Status::NoUpstream),
            Some(Notice::CheckFailed)
        );
        assert_eq!(
            choose_dotfiles_notice(Status::CheckFailed),
            Some(Notice::CheckFailed)
        );
    }

    #[test]
    fn a_review_counts_flatpak_updates_with_the_packages() {
        let build_flatpak_update = |application: &str| FlatpakUpdate {
            application: application.to_owned(),
            version: String::new(),
            branch: "stable".to_owned(),
            origin: "flathub".to_owned(),
            installation: Installation::User,
        };
        let mut review = Review::default();
        assert_eq!(review.count(), 0);
        assert!(!review.is_flatpak_only());
        review.flatpak_updates = vec![build_flatpak_update("org.a.App")];
        assert_eq!(review.count(), 1);
        assert!(review.is_flatpak_only());
        review.changes = vec![Change::new("linux", "1-1", "2-1")];
        review.aur_packages = vec!["foo 1-1 -> 2-1".to_owned()];
        review
            .flatpak_updates
            .push(build_flatpak_update("org.b.App"));
        assert_eq!(review.count(), 4);
        assert!(!review.is_flatpak_only());
    }
}
