use gtk4::gio;
use gtk4::glib;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use crate::core::listeners::{Listeners, Subscription};
use crate::core::process;
use crate::platform::hyprland::hypr::{self, Events};
use crate::platform::hyprland::windowfocus;
use crate::services::session::Session;
use crate::services::session::blockers::{self, BlockerList};
use crate::services::session::boot::BootNumber;
use crate::services::session::states::States;

const ASK_DELAY: Duration = Duration::from_secs(2);
const CHECK_PERIOD: Duration = Duration::from_millis(500);
const WINDOW_EVENTS: [&str; 4] = ["openwindow", "closewindow", "movewindowv2", "windowtitlev2"];
const LOGIN: &str = "org.freedesktop.login1";
const LOGIN_PATH: &str = "/org/freedesktop/login1";
const LOGIN_MANAGER: &str = "org.freedesktop.login1.Manager";
const DBUS_TIMEOUT_MILLIS: i32 = 2000;
const SIGTERM_BIT: u64 = 1 << 14;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Logout,
    Poweroff,
    Reboot,
    RebootToFirmware,
    RebootInto(BootNumber),
}

impl Exit {
    fn can_be_inhibited(self) -> bool {
        self != Exit::Logout
    }
}

fn find_system_commands(exit: Exit) -> Option<(&'static str, &'static str)> {
    match exit {
        Exit::Logout => None,
        Exit::Poweroff => Some(("systemctl poweroff", "loginctl poweroff")),
        Exit::Reboot | Exit::RebootInto(_) => Some(("systemctl reboot", "loginctl reboot")),
        Exit::RebootToFirmware => Some((
            "systemctl reboot --firmware-setup",
            "loginctl reboot --firmware-setup",
        )),
    }
}

pub fn build_script(exit: Exit, ignores_inhibitors: bool) -> String {
    let Some((system, login)) = find_system_commands(exit) else {
        return "systemctl --user stop graphical-session.target; pkill -i Hyprland".to_owned();
    };
    let flag = if ignores_inhibitors { " -i" } else { "" };
    format!("{system}{flag} || {login}")
}

pub fn build_asked_script(exit: Exit) -> String {
    let Some((system, _)) = find_system_commands(exit) else {
        return build_script(exit, true);
    };
    match exit {
        Exit::RebootInto(number) => {
            format!("pkexec bash -c 'efibootmgr --bootnext {number} && {system} -i'")
        }
        _ => format!("{system} -i"),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ForceOrder {
    StopAppsFirst,
    AskFirst,
}

pub fn choose_force_order(exit: Exit, has_inhibitors: bool) -> ForceOrder {
    if exit.can_be_inhibited() && has_inhibitors {
        ForceOrder::AskFirst
    } else {
        ForceOrder::StopAppsFirst
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Run,
    Wait,
    Ask,
}

pub fn choose_step(has_blockers: bool, elapsed: Duration) -> Step {
    match (has_blockers, elapsed >= ASK_DELAY) {
        (false, _) => Step::Run,
        (true, false) => Step::Wait,
        (true, true) => Step::Ask,
    }
}

fn resolve_list(list: Option<BlockerList>, has_listed: bool) -> Option<BlockerList> {
    match list {
        Some(list) => Some(list),
        None if has_listed => None,
        None => Some(BlockerList::default()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub exit: Exit,
    pub blockers: BlockerList,
}

struct ExitRequest {
    exit: Exit,
    generation: u64,
    is_locked: bool,
    on_blocked: Option<Rc<dyn Fn(Exit, bool)>>,
    started_micros: Option<i64>,
    blockers: Option<BlockerList>,
    has_listed: bool,
}

pub struct ExitCoordinator {
    session: Rc<Session>,
    states: States,
    system: Option<gio::DBusConnection>,
    exit_request: RefCell<Option<ExitRequest>>,
    generation: Cell<u64>,
    is_checking: Cell<bool>,
    is_stale: Cell<bool>,
    is_forcing: Cell<bool>,
    listeners: Listeners,
    subscriptions: RefCell<Vec<Subscription>>,
    sleep_subscription: RefCell<Option<gio::SignalSubscription>>,
}

impl ExitCoordinator {
    pub fn new(
        session: &Rc<Session>,
        events: &Events,
        states: &States,
        system: Option<&gio::DBusConnection>,
    ) -> Rc<Self> {
        let coordinator = Rc::new(ExitCoordinator {
            session: session.clone(),
            states: states.clone(),
            system: system.cloned(),
            exit_request: RefCell::new(None),
            generation: Cell::new(0),
            is_checking: Cell::new(false),
            is_stale: Cell::new(false),
            is_forcing: Cell::new(false),
            listeners: Listeners::default(),
            subscriptions: RefCell::new(Vec::new()),
            sleep_subscription: RefCell::new(None),
        });
        let events_subscription = events.subscribe({
            let coordinator = Rc::downgrade(&coordinator);
            move |event, _| {
                if WINDOW_EVENTS.contains(&event)
                    && let Some(coordinator) = coordinator.upgrade()
                {
                    coordinator.check();
                }
            }
        });
        let states_subscription = states.subscribe({
            let coordinator = Rc::downgrade(&coordinator);
            move || {
                let Some(coordinator) = coordinator.upgrade() else {
                    return;
                };
                let is_locked = coordinator.states.is_screen_locked.get();
                let has_changed = coordinator
                    .exit_request
                    .borrow()
                    .as_ref()
                    .is_some_and(|exit_request| exit_request.is_locked != is_locked);
                if has_changed {
                    coordinator.cancel();
                }
            }
        });
        coordinator
            .subscriptions
            .replace(vec![events_subscription, states_subscription]);
        if let Some(system) = system {
            let subscription = system.subscribe_to_signal(
                Some(LOGIN),
                Some(LOGIN_MANAGER),
                Some("PrepareForSleep"),
                Some(LOGIN_PATH),
                None,
                gio::DBusSignalFlags::NONE,
                {
                    let coordinator = Rc::downgrade(&coordinator);
                    move |signal| {
                        if signal.parameters.child_value(0).get::<bool>() == Some(true)
                            && let Some(coordinator) = coordinator.upgrade()
                        {
                            coordinator.cancel();
                        }
                    }
                },
            );
            coordinator.sleep_subscription.replace(Some(subscription));
        }
        coordinator
    }

    pub fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.listeners.add(listener)
    }

    pub fn prompt(&self) -> Option<Prompt> {
        let exit_request = self.exit_request.borrow();
        let exit_request = exit_request.as_ref()?;
        Some(Prompt {
            exit: exit_request.exit,
            blockers: exit_request.blockers.clone()?,
        })
    }

    pub fn request(self: &Rc<Self>, exit: Exit) {
        self.start(exit, None);
    }

    pub fn request_locked(self: &Rc<Self>, exit: Exit, on_blocked: impl Fn(Exit, bool) + 'static) {
        self.start(exit, Some(Rc::new(on_blocked)));
    }

    pub fn request_forced(self: &Rc<Self>, exit: Exit, on_inhibited: impl Fn(Exit) + 'static) {
        self.exit_request.take();
        self.announce();
        let coordinator = self.clone();
        glib::spawn_future_local(async move {
            let inhibitors = coordinator.fetch_inhibitors().await;
            if !coordinator.states.is_screen_locked.get()
                || coordinator.exit_request.borrow().is_some()
            {
                return;
            }
            let has_inhibitors = inhibitors.is_none_or(|inhibitors| !inhibitors.is_empty());
            if choose_force_order(exit, has_inhibitors) == ForceOrder::AskFirst {
                on_inhibited(exit);
                return;
            }
            coordinator.close_forcibly(exit);
        });
    }

    fn start(self: &Rc<Self>, exit: Exit, on_blocked: Option<Rc<dyn Fn(Exit, bool)>>) {
        if self.is_forcing.get() || (self.states.is_screen_locked.get() && on_blocked.is_none()) {
            return;
        }
        let is_requested = match self.exit_request.borrow_mut().as_mut() {
            Some(exit_request) => {
                exit_request.exit = exit;
                if !exit.can_be_inhibited()
                    && let Some(blockers) = exit_request.blockers.as_mut()
                {
                    blockers.inhibitors.clear();
                }
                true
            }
            None => false,
        };
        if is_requested {
            self.announce();
            self.check();
            return;
        }
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.exit_request.replace(Some(ExitRequest {
            exit,
            generation,
            is_locked: self.states.is_screen_locked.get(),
            on_blocked,
            started_micros: None,
            blockers: None,
            has_listed: false,
        }));
        let coordinator = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let has_listed = gio::spawn_blocking(close_windows).await.unwrap_or(false);
            if let Some(coordinator) = coordinator.upgrade() {
                coordinator.begin_waiting(generation, has_listed);
            }
        });
    }

    pub fn force(self: &Rc<Self>) {
        let (exit, has_inhibitors) = match self.exit_request.borrow().as_ref() {
            Some(exit_request) => (
                exit_request.exit,
                exit_request
                    .blockers
                    .as_ref()
                    .is_some_and(|list| !list.inhibitors.is_empty()),
            ),
            None => return,
        };
        if choose_force_order(exit, has_inhibitors) == ForceOrder::StopAppsFirst {
            self.exit_request.take();
            self.announce();
            self.close_forcibly(exit);
            return;
        }
        if self.is_forcing.replace(true) {
            return;
        }
        let generation = self.generation.get();
        let coordinator = self.clone();
        glib::spawn_future_local(async move {
            let script = build_asked_script(exit);
            let is_accepted = gio::spawn_blocking(move || process::run(&["bash", "-c", &script]))
                .await
                .unwrap_or(false);
            coordinator.is_forcing.set(false);
            if !is_accepted || !coordinator.is_current(generation) {
                return;
            }
            coordinator.exit_request.take();
            coordinator.announce();
            let _ = gio::spawn_blocking(stop_apps).await;
        });
    }

    pub fn cancel(&self) {
        if self.is_forcing.get() {
            return;
        }
        if self.exit_request.take().is_some() {
            self.announce();
        }
    }

    pub fn focus(&self, address: String) {
        self.cancel();
        glib::spawn_future_local(async move {
            let _ = gio::spawn_blocking(move || windowfocus::reveal_window(&address)).await;
        });
    }

    fn announce(&self) {
        self.listeners.notify();
    }

    fn begin_waiting(self: &Rc<Self>, generation: u64, has_listed: bool) {
        match self.exit_request.borrow_mut().as_mut() {
            Some(exit_request) if exit_request.generation == generation => {
                exit_request.started_micros = Some(glib::monotonic_time());
                exit_request.has_listed = has_listed;
            }
            _ => return,
        }
        let coordinator = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            glib::timeout_future(ASK_DELAY).await;
            if let Some(coordinator) = coordinator.upgrade()
                && coordinator.is_current(generation)
            {
                coordinator.check();
            }
        });
        let coordinator = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            loop {
                glib::timeout_future(CHECK_PERIOD).await;
                let Some(coordinator) = coordinator.upgrade() else {
                    return;
                };
                if !coordinator.is_current(generation) {
                    return;
                }
                coordinator.check();
            }
        });
        self.check();
    }

    fn is_current(&self, generation: u64) -> bool {
        self.exit_request
            .borrow()
            .as_ref()
            .is_some_and(|exit_request| exit_request.generation == generation)
    }

    fn check(self: &Rc<Self>) {
        if self.is_forcing.get() {
            return;
        }
        let (generation, exit) = match self.exit_request.borrow().as_ref() {
            Some(exit_request) if exit_request.started_micros.is_some() => {
                (exit_request.generation, exit_request.exit)
            }
            _ => return,
        };
        if self.is_checking.replace(true) {
            self.is_stale.set(true);
            return;
        }
        let coordinator = self.clone();
        glib::spawn_future_local(async move {
            let clients = gio::spawn_blocking(fetch_clients).await.ok().flatten();
            let inhibitors = if exit.can_be_inhibited() {
                coordinator.fetch_inhibitors().await.unwrap_or_default()
            } else {
                Vec::new()
            };
            coordinator.is_checking.set(false);
            let own_pid = Some(i64::from(std::process::id()));
            let list = clients.map(|clients| BlockerList {
                apps: blockers::group_apps(blockers::list_windows(&clients, own_pid)),
                inhibitors,
            });
            coordinator.apply(generation, exit, list);
            if coordinator.is_stale.replace(false) {
                coordinator.check();
            }
        });
    }

    async fn fetch_inhibitors(&self) -> Option<Vec<blockers::Inhibitor>> {
        let Some(system) = &self.system else {
            return Some(Vec::new());
        };
        let reply = system
            .call_future(
                Some(LOGIN),
                LOGIN_PATH,
                LOGIN_MANAGER,
                "ListInhibitors",
                None,
                None,
                gio::DBusCallFlags::NONE,
                DBUS_TIMEOUT_MILLIS,
            )
            .await;
        let entries = reply.ok().and_then(|reply| {
            reply
                .child_value(0)
                .get::<Vec<(String, String, String, String, u32, u32)>>()
        })?;
        Some(blockers::parse_inhibitors(&entries))
    }

    fn apply(self: &Rc<Self>, generation: u64, exit: Exit, list: Option<BlockerList>) {
        if self.is_forcing.get() {
            return;
        }
        let (step, has_inhibitors) = {
            let mut slot = self.exit_request.borrow_mut();
            let Some(exit_request) = slot
                .as_mut()
                .filter(|exit_request| exit_request.generation == generation)
            else {
                return;
            };
            if exit_request.exit != exit {
                drop(slot);
                self.is_stale.set(true);
                return;
            }
            let Some(list) = resolve_list(list, exit_request.has_listed) else {
                return;
            };
            exit_request.has_listed = true;
            let started = exit_request.started_micros.unwrap_or_default();
            let elapsed = Duration::from_micros((glib::monotonic_time() - started).max(0) as u64);
            let step = choose_step(!list.is_empty(), elapsed);
            let has_inhibitors = !list.inhibitors.is_empty();
            if step == Step::Ask && !exit_request.is_locked {
                if exit_request.blockers.as_ref() == Some(&list) {
                    return;
                }
                exit_request.blockers = Some(list);
            }
            (step, has_inhibitors)
        };
        match step {
            Step::Wait => {}
            Step::Run => {
                let Some(exit_request) = self.exit_request.take() else {
                    return;
                };
                self.announce();
                self.session.leave(exit_request.exit);
            }
            Step::Ask => {
                let blocked = self
                    .exit_request
                    .borrow()
                    .as_ref()
                    .filter(|exit_request| exit_request.is_locked)
                    .and_then(|exit_request| {
                        Some((exit_request.on_blocked.clone()?, exit_request.exit))
                    });
                match blocked {
                    Some((on_blocked, exit)) => {
                        self.exit_request.take();
                        self.announce();
                        on_blocked(exit, has_inhibitors);
                    }
                    None => self.announce(),
                }
            }
        }
    }

    fn close_forcibly(self: &Rc<Self>, exit: Exit) {
        let session = self.session.clone();
        glib::spawn_future_local(async move {
            let _ = gio::spawn_blocking(stop_apps).await;
            session.leave_forcibly(exit);
        });
    }
}

fn fetch_clients() -> Option<Vec<Value>> {
    hypr::json("clients")?.as_array().cloned()
}

fn close_windows() -> bool {
    let Some(clients) = fetch_clients() else {
        return false;
    };
    let own_pid = i64::from(std::process::id());
    let windows = blockers::list_windows(&clients, None);
    let sigterm_pids: Vec<i64> = blockers::list_process_ids(&windows)
        .into_iter()
        .filter(|pid| *pid != own_pid && is_catching_sigterm(*pid))
        .collect();
    let mut line = vec!["kill".to_owned()];
    line.extend(sigterm_pids.iter().map(i64::to_string));
    if line.len() > 1 {
        let _ = process::quiet(&line).status();
    }
    for window in windows
        .iter()
        .filter(|window| !sigterm_pids.contains(&window.pid))
    {
        hypr::close_window(&window.address);
    }
    true
}

fn is_catching_sigterm(pid: i64) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .is_ok_and(|status| catches_sigterm(&status))
}

fn catches_sigterm(status: &str) -> bool {
    let mask = |name: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
            .and_then(|value| u64::from_str_radix(value.trim(), 16).ok())
            .unwrap_or(0)
    };
    mask("SigCgt") & SIGTERM_BIT != 0 && mask("SigIgn") & SIGTERM_BIT == 0
}

fn stop_apps() {
    let own_pid = Some(i64::from(std::process::id()));
    let windows = blockers::list_windows(&fetch_clients().unwrap_or_default(), own_pid);
    let mut line = vec!["kill".to_owned()];
    line.extend(
        blockers::list_process_ids(&windows)
            .iter()
            .map(i64::to_string),
    );
    if line.len() > 1 {
        let _ = process::quiet(&line).status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session::boot;

    #[test]
    fn only_a_process_that_catches_and_does_not_ignore_sigterm_counts() {
        let build_status = |caught_mask: &str, ignored_mask: &str| {
            format!("Name:\tapp\nSigIgn:\t{ignored_mask}\nSigCgt:\t{caught_mask}\n")
        };
        for (text, expected) in [
            (build_status("0000000000004000", "0000000000000000"), true),
            (build_status("0000000000004002", "0000000000000000"), true),
            (build_status("0000000000000000", "0000000000004000"), false),
            (build_status("0000000000000000", "0000000000000000"), false),
            (build_status("0000000000004000", "0000000000004000"), false),
            (build_status("0000000000000002", "0000000000000000"), false),
            (build_status("zz", "0000000000000000"), false),
            ("Name:\tapp\nSigIgn:\t0000000000000000\n".to_owned(), false),
            (String::new(), false),
        ] {
            assert_eq!(catches_sigterm(&text), expected, "{text}");
        }
    }

    #[test]
    fn the_exit_runs_at_once_when_nothing_is_left_and_asks_only_after_the_delay() {
        let early = Duration::from_millis(300);
        for (has_blockers, elapsed, expected) in [
            (false, Duration::ZERO, Step::Run),
            (false, ASK_DELAY * 3, Step::Run),
            (true, Duration::ZERO, Step::Wait),
            (true, early, Step::Wait),
            (true, ASK_DELAY - Duration::from_millis(1), Step::Wait),
            (true, ASK_DELAY, Step::Ask),
            (true, ASK_DELAY * 10, Step::Ask),
        ] {
            assert_eq!(
                choose_step(has_blockers, elapsed),
                expected,
                "{has_blockers} after {elapsed:?}"
            );
        }
    }

    #[test]
    fn a_failed_read_of_the_windows_never_counts_as_an_empty_list_once_one_has_succeeded() {
        let list = BlockerList {
            apps: Vec::new(),
            inhibitors: vec![blockers::Inhibitor {
                who: "Backup".to_owned(),
                why: "Copying".to_owned(),
            }],
        };
        assert_eq!(resolve_list(Some(list.clone()), false), Some(list.clone()));
        assert_eq!(resolve_list(Some(list.clone()), true), Some(list));
        assert_eq!(resolve_list(None, true), None);
        assert_eq!(resolve_list(None, false), Some(BlockerList::default()));
    }

    #[test]
    fn leaving_anyway_asks_systemd_to_ignore_inhibitors_only_for_the_system_exits() {
        let number = boot::parse_boot_list("Boot0001* Linux")[0].number;
        for (exit, expected, forced) in [
            (
                Exit::Poweroff,
                "systemctl poweroff || loginctl poweroff",
                false,
            ),
            (
                Exit::Poweroff,
                "systemctl poweroff -i || loginctl poweroff",
                true,
            ),
            (Exit::Reboot, "systemctl reboot || loginctl reboot", false),
            (Exit::Reboot, "systemctl reboot -i || loginctl reboot", true),
            (
                Exit::RebootInto(number),
                "systemctl reboot -i || loginctl reboot",
                true,
            ),
            (
                Exit::RebootToFirmware,
                "systemctl reboot --firmware-setup -i || loginctl reboot --firmware-setup",
                true,
            ),
            (
                Exit::Logout,
                "systemctl --user stop graphical-session.target; pkill -i Hyprland",
                true,
            ),
        ] {
            assert_eq!(
                build_script(exit, forced),
                expected,
                "{exit:?} forced: {forced}"
            );
        }
        assert!(!Exit::Logout.can_be_inhibited());
        assert!(Exit::Poweroff.can_be_inhibited());
    }

    #[test]
    fn the_exit_asked_for_before_stopping_apps_has_no_fallback_that_could_prompt_again() {
        let number = boot::parse_boot_list("Boot0001* Linux")[0].number;
        for (exit, expected) in [
            (Exit::Poweroff, "systemctl poweroff -i"),
            (Exit::Reboot, "systemctl reboot -i"),
            (
                Exit::RebootInto(number),
                "pkexec bash -c 'efibootmgr --bootnext 0001 && systemctl reboot -i'",
            ),
            (
                Exit::RebootToFirmware,
                "systemctl reboot --firmware-setup -i",
            ),
        ] {
            assert_eq!(build_asked_script(exit), expected, "{exit:?}");
        }
    }

    #[test]
    fn the_exit_is_asked_for_before_the_apps_are_stopped_only_when_an_inhibitor_can_refuse_it() {
        let number = boot::parse_boot_list("Boot0001* Linux")[0].number;
        for (exit, has_inhibitors, expected) in [
            (Exit::Poweroff, true, ForceOrder::AskFirst),
            (Exit::Reboot, true, ForceOrder::AskFirst),
            (Exit::RebootToFirmware, true, ForceOrder::AskFirst),
            (Exit::RebootInto(number), true, ForceOrder::AskFirst),
            (Exit::Poweroff, false, ForceOrder::StopAppsFirst),
            (Exit::RebootInto(number), false, ForceOrder::StopAppsFirst),
            (Exit::Logout, true, ForceOrder::StopAppsFirst),
            (Exit::Logout, false, ForceOrder::StopAppsFirst),
        ] {
            assert_eq!(
                choose_force_order(exit, has_inhibitors),
                expected,
                "{exit:?} with inhibitors: {has_inhibitors}"
            );
        }
    }
}
