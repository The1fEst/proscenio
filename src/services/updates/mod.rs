mod commits;
pub mod dotfiles;
mod dotfilesupdate;
pub mod features;
pub mod flatpak;
pub mod manager;
mod output;
pub mod packages;
pub mod pluginrebuild;
mod reboot;
mod review;
mod runner;
pub mod updateprogress;

use gtk4::glib;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use crate::core::listeners::{Listeners, Subscription};
use crate::core::{config, watch};
use crate::services::updates::dotfiles::Registration;
use crate::services::updates::flatpak::FlatpakUpdate;
use crate::services::updates::updateprogress::UpdateProgress;

pub use commits::Commit;
pub use review::{Notice, Review};
use runner::Session;

pub const REPOSITORY: &str = "The1fEst/proscenio";
const BRANCH: &str = "main";
const HELPER: &str = "/usr/lib/proscenio/proscenio-packages";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Job {
    System,
    Shell,
    Dotfiles,
    Install,
}

#[derive(Clone)]
pub struct Updates {
    pub repository_packages: Rc<RefCell<Vec<String>>>,
    pub aur_packages: Rc<RefCell<Vec<String>>>,
    pub flatpak_updates: Rc<RefCell<Vec<FlatpakUpdate>>>,
    pub package_urls: Rc<RefCell<HashMap<String, String>>>,
    pub has_package_manager: Rc<Cell<bool>>,
    pub has_package_check_failed: Rc<Cell<bool>>,
    pub shell_status: Rc<Cell<dotfiles::Status>>,
    pub commits: Rc<RefCell<Vec<Commit>>>,
    pub dotfiles: Rc<RefCell<Option<Registration>>>,
    pub dotfiles_status: Rc<Cell<dotfiles::Status>>,
    pub dotfiles_commits: Rc<RefCell<Vec<Commit>>>,
    pub job: Rc<Cell<Option<Job>>>,
    pub last_job: Rc<Cell<Option<Job>>>,
    pub is_installing: Rc<Cell<bool>>,
    pub review: Rc<RefCell<Option<Review>>>,
    pub notice: Rc<Cell<Option<Notice>>>,
    session: Rc<RefCell<Option<Rc<Session>>>>,
    start_time_micros: Rc<Cell<i64>>,
    start_count: Rc<Cell<u32>>,
    pub last_job_succeeded: Rc<Cell<Option<bool>>>,
    pub is_system_outdated: Rc<Cell<bool>>,
    pub log: Rc<RefCell<String>>,
    pub progress: Rc<RefCell<Option<UpdateProgress>>>,
    listeners: Rc<Listeners>,
    output_listeners: Rc<Listeners>,
    config_watches: Rc<RefCell<Vec<watch::Watch>>>,
    pub is_refreshing_packages: Rc<Cell<bool>>,
    is_package_refresh_queued: Rc<Cell<bool>>,
    pub is_refreshing_shell: Rc<Cell<bool>>,
    is_shell_refresh_queued: Rc<Cell<bool>>,
    pub is_refreshing_dotfiles: Rc<Cell<bool>>,
    is_dotfiles_refresh_queued: Rc<Cell<bool>>,
}

impl Updates {
    pub fn new() -> Self {
        let updates = Updates {
            repository_packages: Rc::default(),
            aur_packages: Rc::default(),
            flatpak_updates: Rc::default(),
            package_urls: Rc::default(),
            has_package_manager: Rc::new(Cell::new(false)),
            has_package_check_failed: Rc::new(Cell::new(false)),
            shell_status: Rc::default(),
            commits: Rc::default(),
            dotfiles: Rc::new(RefCell::new(dotfiles::read_registration())),
            dotfiles_status: Rc::default(),
            dotfiles_commits: Rc::default(),
            job: Rc::default(),
            last_job: Rc::default(),
            is_installing: Rc::default(),
            review: Rc::default(),
            notice: Rc::default(),
            session: Rc::default(),
            start_time_micros: Rc::default(),
            start_count: Rc::default(),
            last_job_succeeded: Rc::default(),
            is_system_outdated: Rc::default(),
            log: Rc::default(),
            progress: Rc::default(),
            listeners: Rc::default(),
            output_listeners: Rc::default(),
            config_watches: Rc::default(),
            is_refreshing_packages: Rc::default(),
            is_package_refresh_queued: Rc::default(),
            is_refreshing_shell: Rc::default(),
            is_shell_refresh_queued: Rc::default(),
            is_refreshing_dotfiles: Rc::default(),
            is_dotfiles_refresh_queued: Rc::default(),
        };
        let checker = updates.clone();
        let flatpak_checker = updates.clone();
        updates.config_watches.replace(vec![
            watch::config("/updates/enableCheck", move || {
                if config::current().updates_enable_check {
                    checker.refresh();
                }
            }),
            watch::config("/updates/includeFlatpak", move || {
                if config::current().updates_enable_check && flatpak::is_installed() {
                    flatpak_checker.refresh_packages();
                }
            }),
        ]);
        updates
    }

    pub fn period() -> Duration {
        let config = config::current();
        if !config.updates_enable_check {
            return Duration::ZERO;
        }
        Duration::from_secs((config.updates_interval as u64).max(1) * 60)
    }

    pub fn count(&self) -> i32 {
        (self.repository_packages.borrow().len()
            + self.aur_packages.borrow().len()
            + self.flatpak_updates.borrow().len()) as i32
    }

    pub fn is_upgrade_advised(&self) -> bool {
        self.has_package_manager.get() && self.count() >= config::current().updates_advise
    }

    pub fn is_upgrade_strongly_advised(&self) -> bool {
        self.has_package_manager.get() && self.count() >= config::current().updates_strongly_advise
    }

    pub fn is_shell_behind(&self) -> bool {
        matches!(self.shell_status.get(), dotfiles::Status::Behind(_))
    }

    pub fn has_shell_check_failed(&self) -> bool {
        self.shell_status.get() == dotfiles::Status::CheckFailed
    }

    pub fn is_dotfiles_behind(&self) -> bool {
        matches!(self.dotfiles_status.get(), dotfiles::Status::Behind(_))
    }

    pub fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.listeners.add(listener)
    }

    pub fn subscribe_output(&self, listener: impl Fn() + 'static) -> Subscription {
        self.output_listeners.add(listener)
    }

    pub fn refresh(&self) {
        self.refresh_packages();
        self.refresh_shell();
        self.refresh_dotfiles();
    }

    pub fn check(&self, job: Job) {
        match job {
            Job::System | Job::Install => self.refresh_packages(),
            Job::Shell => self.refresh_shell(),
            Job::Dotfiles => self.refresh_dotfiles(),
        }
    }

    pub fn last_update_succeeded(&self) -> Option<bool> {
        select_update_outcome(self.last_job.get(), self.last_job_succeeded.get())
    }

    pub fn can_start(&self, job: Job) -> bool {
        is_start_allowed(
            job,
            self.job.get(),
            self.has_package_manager.get(),
            self.dotfiles.borrow().is_some() && !self.is_refreshing_dotfiles.get(),
        )
    }

    pub fn start(&self, job: Job) {
        if self.job.get().is_some() || job == Job::Install {
            return;
        }
        self.begin(job);
        match job {
            Job::System => self.review_system(),
            Job::Shell => self.review_shell(),
            Job::Dotfiles => self.review_dotfiles(),
            Job::Install => {}
        }
        self.listeners.notify();
        self.output_listeners.notify();
    }

    fn begin(&self, job: Job) {
        self.log.borrow_mut().clear();
        self.progress.replace(None);
        self.last_job_succeeded.set(None);
        self.is_system_outdated.set(false);
        self.notice.set(None);
        self.review.take();
        self.is_installing.set(false);
        self.start_time_micros.set(glib::monotonic_time());
        self.start_count.set(self.start_count.get().wrapping_add(1));
        self.job.set(Some(job));
        self.last_job.set(Some(job));
    }

    fn push_log(&self, line: &str) {
        {
            let mut log = self.log.borrow_mut();
            log.push_str(line);
            log.push('\n');
        }
        self.output_listeners.notify();
    }
}

fn select_update_outcome(last_job: Option<Job>, succeeded: Option<bool>) -> Option<bool> {
    succeeded.filter(|_| last_job != Some(Job::Install))
}

fn is_start_allowed(
    job: Job,
    running_job: Option<Job>,
    has_package_manager: bool,
    are_dotfiles_ready: bool,
) -> bool {
    running_job.is_none()
        && match job {
            Job::System => has_package_manager,
            Job::Shell => true,
            Job::Dotfiles => are_dotfiles_ready,
            Job::Install => true,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_install_outcome_is_not_an_update_outcome() {
        let cases = [
            (Some(Job::Install), Some(false), None),
            (Some(Job::Install), Some(true), None),
            (Some(Job::System), Some(false), Some(false)),
            (Some(Job::Shell), Some(true), Some(true)),
            (Some(Job::Dotfiles), None, None),
            (None, None, None),
        ];
        for (index, (last_job, succeeded, expected)) in cases.into_iter().enumerate() {
            assert_eq!(
                select_update_outcome(last_job, succeeded),
                expected,
                "case {index}"
            );
        }
    }

    #[test]
    fn a_job_starts_only_when_none_runs_and_has_what_it_updates() {
        let cases = [
            (Job::System, None, true, false, true),
            (Job::System, None, false, true, false),
            (Job::System, Some(Job::System), true, true, false),
            (Job::System, Some(Job::Shell), true, true, false),
            (Job::System, Some(Job::Dotfiles), true, true, false),
            (Job::Shell, None, true, false, true),
            (Job::Shell, None, false, false, true),
            (Job::Shell, Some(Job::System), false, true, false),
            (Job::Shell, Some(Job::Shell), true, true, false),
            (Job::Shell, Some(Job::Dotfiles), true, true, false),
            (Job::Dotfiles, None, false, true, true),
            (Job::Dotfiles, None, true, false, false),
            (Job::Dotfiles, Some(Job::System), true, true, false),
            (Job::Dotfiles, Some(Job::Shell), true, true, false),
            (Job::Dotfiles, Some(Job::Dotfiles), true, true, false),
            (Job::Install, None, false, false, true),
            (Job::Install, Some(Job::System), true, true, false),
            (Job::Install, Some(Job::Install), true, true, false),
            (Job::System, Some(Job::Install), true, true, false),
        ];
        for (index, (job, running_job, has_package_manager, are_dotfiles_ready, expected)) in
            cases.into_iter().enumerate()
        {
            assert_eq!(
                is_start_allowed(job, running_job, has_package_manager, are_dotfiles_ready),
                expected,
                "case {index}",
            );
        }
    }
}
