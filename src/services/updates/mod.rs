mod commits;
mod diskspace;
pub mod features;
pub mod flatpak;
pub mod manager;
mod output;
pub mod packages;
pub mod pluginrebuild;
mod reboot;
mod review;
mod runner;
mod setup;
pub mod updateprogress;

use gtk4::glib;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use crate::core::i18n::{tr, trf};
use crate::core::listeners::{Listeners, Subscription};
use crate::core::{config, watch};
use crate::services::session::inhibitor::{Guard, InhibitorGuard, InhibitorSwitch};
use crate::services::session::start_inhibitor;
use crate::services::updates::flatpak::FlatpakUpdate;
use crate::services::updates::updateprogress::UpdateProgress;

pub use commits::{Commit, Status};
pub use diskspace::LowSpace;
pub use review::{Notice, Review};
use runner::Session;

pub const REPOSITORY: &str = "The1fEst/proscenio";
const BRANCH: &str = "main";
const HELPER: &str = "/usr/lib/proscenio/proscenio-packages";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Job {
    System,
    Shell,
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
    pub shell_status: Rc<Cell<Status>>,
    pub commits: Rc<RefCell<Vec<Commit>>>,
    pub job: Rc<Cell<Option<Job>>>,
    pub last_job: Rc<Cell<Option<Job>>>,
    pub is_installing: Rc<Cell<bool>>,
    pub review: Rc<RefCell<Option<Review>>>,
    pub notice: Rc<Cell<Option<Notice>>>,
    pub low_space: Rc<RefCell<Option<LowSpace>>>,
    session: Rc<RefCell<Option<Rc<Session>>>>,
    start_time_micros: Rc<Cell<i64>>,
    start_count: Rc<Cell<u32>>,
    pub last_job_succeeded: Rc<Cell<Option<bool>>>,
    failed_hooks: Rc<RefCell<Vec<String>>>,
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
}

impl Updates {
    fn with_sleep_inhibitor(sleep_inhibitor: Rc<InhibitorSwitch>) -> Self {
        let updates = Updates {
            repository_packages: Rc::default(),
            aur_packages: Rc::default(),
            flatpak_updates: Rc::default(),
            package_urls: Rc::default(),
            has_package_manager: Rc::new(Cell::new(false)),
            has_package_check_failed: Rc::new(Cell::new(false)),
            shell_status: Rc::default(),
            commits: Rc::default(),
            job: Rc::default(),
            last_job: Rc::default(),
            is_installing: Rc::default(),
            review: Rc::default(),
            notice: Rc::default(),
            low_space: Rc::default(),
            session: Rc::default(),
            start_time_micros: Rc::default(),
            start_count: Rc::default(),
            last_job_succeeded: Rc::default(),
            failed_hooks: Rc::default(),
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
        };
        let job = updates.job.clone();
        let is_installing = updates.is_installing.clone();
        updates
            .listeners
            .add(move || {
                sleep_inhibitor.set_held(job.get().is_some() && is_installing.get());
            })
            .detach();
        updates
    }

    pub fn new() -> Self {
        let updates = Self::with_sleep_inhibitor(InhibitorSwitch::new(|| {
            start_inhibitor("sleep", "Updating or installing")
                .map(|running| Box::new(InhibitorGuard(running)) as Guard)
        }));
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

    pub fn is_running_job(&self) -> bool {
        self.job.get().is_some() && self.is_installing.get()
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
        matches!(self.shell_status.get(), Status::Behind(_))
    }

    pub fn has_shell_check_failed(&self) -> bool {
        self.shell_status.get() == Status::CheckFailed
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
    }

    pub fn check(&self, job: Job) {
        match job {
            Job::System | Job::Install => self.refresh_packages(),
            Job::Shell => self.refresh_shell(),
        }
    }

    pub fn last_update_succeeded(&self) -> Option<bool> {
        select_update_outcome(self.last_job.get(), self.last_job_succeeded.get())
    }

    pub fn describe_outcome(&self, is_ok: bool) -> String {
        let status = if is_ok { tr("Done") } else { tr("Failed") };
        let failed_hooks = self.failed_hooks.borrow();
        if failed_hooks.is_empty() {
            return status;
        }
        let warning = trf(
            "Packages were installed, but something failed afterward:\n%1\nCheck the log before you restart the computer.",
            &[&failed_hooks.join("\n")],
        );
        if is_ok {
            warning
        } else {
            format!("{status}\n{warning}")
        }
    }

    pub fn can_start(&self, job: Job) -> bool {
        is_start_allowed(job, self.job.get(), self.has_package_manager.get())
    }

    pub fn start(&self, job: Job) {
        if self.job.get().is_some() || job == Job::Install {
            return;
        }
        self.begin(job);
        match job {
            Job::System => self.review_system(),
            Job::Shell => self.review_shell(),
            Job::Install => {}
        }
        self.listeners.notify();
        self.output_listeners.notify();
    }

    fn begin(&self, job: Job) {
        self.log.borrow_mut().clear();
        self.progress.replace(None);
        self.last_job_succeeded.set(None);
        self.failed_hooks.borrow_mut().clear();
        self.is_system_outdated.set(false);
        self.notice.set(None);
        self.low_space.take();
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

fn is_start_allowed(job: Job, running_job: Option<Job>, has_package_manager: bool) -> bool {
    running_job.is_none()
        && match job {
            Job::System => has_package_manager,
            Job::Shell => true,
            Job::Install => true,
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::i18n;
    use crate::services::session::inhibitor::Inhibition;
    use proscenio_protocol::Event;

    struct FakeGuard(Rc<Cell<u32>>);

    impl Inhibition for FakeGuard {
        fn release(self: Box<Self>, on_released: Box<dyn FnOnce()>) {
            on_released();
        }
    }

    impl Drop for FakeGuard {
        fn drop(&mut self) {
            self.0.set(self.0.get() - 1);
        }
    }

    #[test]
    fn sleep_is_inhibited_only_while_a_confirmed_job_runs() {
        for job in [Job::System, Job::Shell, Job::Install] {
            let guard_count = Rc::new(Cell::new(0));
            let updates = Updates::with_sleep_inhibitor(InhibitorSwitch::new({
                let guard_count = guard_count.clone();
                move || {
                    guard_count.set(guard_count.get() + 1);
                    Some(Box::new(FakeGuard(guard_count.clone())) as Guard)
                }
            }));
            updates.begin(job);
            updates.listeners.notify();
            assert_eq!(guard_count.get(), 0);
            updates.is_installing.set(true);
            updates.listeners.notify();
            updates.listeners.notify();
            assert_eq!(guard_count.get(), 1);
            updates.job.set(None);
            updates.listeners.notify();
            assert_eq!(guard_count.get(), 0);
            updates.begin(job);
            updates.is_installing.set(true);
            updates.listeners.notify();
            updates.abandon();
            assert_eq!(guard_count.get(), 0);
        }
    }

    #[test]
    fn an_install_outcome_is_not_an_update_outcome() {
        let cases = [
            (Some(Job::Install), Some(false), None),
            (Some(Job::Install), Some(true), None),
            (Some(Job::System), Some(false), Some(false)),
            (Some(Job::Shell), Some(true), Some(true)),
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
    fn a_failed_hook_replaces_done_and_adds_to_failed() {
        i18n::use_language("en_US");
        let updates = Updates::with_sleep_inhibitor(InhibitorSwitch::new(|| None));
        updates.begin(Job::System);
        assert_eq!(updates.describe_outcome(true), "Done");
        assert_eq!(updates.describe_outcome(false), "Failed");
        for name in ["Updating linux initcpios...", "a\u{1b}[1m.hook", "a.hook"] {
            updates.show_event(&Event::HookFailed(name.to_owned()), &Cell::new(0));
        }
        let warning = "Packages were installed, but something failed afterward:\n\
             Updating linux initcpios...\n\
             a.hook\n\
             Check the log before you restart the computer.";
        assert_eq!(updates.describe_outcome(true), warning);
        assert_eq!(
            updates.describe_outcome(false),
            format!("Failed\n{warning}")
        );
        updates.begin(Job::Install);
        assert_eq!(updates.describe_outcome(true), "Done");
    }

    #[test]
    fn a_job_starts_only_when_none_runs_and_has_what_it_updates() {
        let cases = [
            (Job::System, None, true, true),
            (Job::System, None, false, false),
            (Job::System, Some(Job::System), true, false),
            (Job::System, Some(Job::Shell), true, false),
            (Job::Shell, None, true, true),
            (Job::Shell, None, false, true),
            (Job::Shell, Some(Job::System), false, false),
            (Job::Shell, Some(Job::Shell), true, false),
            (Job::Install, None, false, true),
            (Job::Install, Some(Job::System), true, false),
            (Job::Install, Some(Job::Install), true, false),
            (Job::System, Some(Job::Install), true, false),
        ];
        for (index, (job, running_job, has_package_manager, expected)) in
            cases.into_iter().enumerate()
        {
            assert_eq!(
                is_start_allowed(job, running_job, has_package_manager),
                expected,
                "case {index}",
            );
        }
    }
}
