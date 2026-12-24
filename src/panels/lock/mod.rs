mod exporter;
pub mod greeter;
mod keyring;
mod palette;
mod scene;
mod surfaces;
mod wallpaper;

use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use crate::core::i18n::tr;
use crate::core::listeners::Listeners;
use crate::core::{config, persistent};
use crate::platform::dbus::fprint::Reader;
use crate::platform::dbus::lockhint;
use crate::platform::dbus::sleep::SleepWatcher;
use crate::platform::greeter::passwd;
use crate::platform::hyprland::hypr;
use crate::platform::security::pam;
use crate::platform::wayland::locknotify::LockNotifier;
use crate::platform::wayland::sessionlock::SessionLock;
use crate::services::Services;
use crate::services::session;
use crate::services::session::exits::Exit;
use crate::ui::theme::SharedTheme;
use exporter::GreeterExporter;
use keyring::unlock_keyring;
use palette::LockPalette;
use surfaces::{Surface, SurfaceCallbacks, SurfaceSources};
use wallpaper::LockWallpaper;

const PAM_SERVICE: &str = "login";
const CLEAR_AFTER: Duration = Duration::from_secs(10);
const GRANT_TIMEOUT: Duration = Duration::from_secs(6);
const LOCK_WAIT: Duration = Duration::from_millis(500);
const SLEEP_DELAY_LIMIT: Duration = Duration::from_secs(2);
const DRAW_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_REPLACEMENTS: u32 = 2;
const STALL_LIMIT: Duration = Duration::from_secs(1);
const XRAY_OPTION: &str = "misc:session_lock_xray";
const UNLOCK_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Unlock,
    Poweroff,
    Reboot,
}

#[derive(Clone, Debug, PartialEq)]
struct Question {
    text: String,
    is_secret: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct BlockedExit {
    exit: Exit,
    has_inhibitors: bool,
}

#[derive(Default)]
struct Context {
    text: RefCell<String>,
    is_in_progress: Cell<bool>,
    has_failed: Cell<bool>,
    pam_message: RefCell<Option<String>>,
    has_refused_suspend: Cell<bool>,
    info_message: RefCell<Option<String>>,
    question: RefCell<Option<Question>>,
    is_fingerprint_active: Cell<bool>,
    target: Cell<Option<Target>>,
    should_also_inhibit: Cell<bool>,
    blocked_exit: Cell<Option<BlockedExit>>,
    is_ctrl_held: Cell<bool>,
    can_keep_awake: Cell<bool>,
    display_name: RefCell<String>,
    attempt: Cell<u64>,
    clear_timer: Cell<Option<glib::SourceId>>,
    changed: Listeners,
    shake_requested: Listeners,
    focus_requested: Listeners,
}

impl Context {
    fn target(&self) -> Target {
        self.target.get().unwrap_or(Target::Unlock)
    }

    fn can_submit(&self) -> bool {
        !self.is_in_progress.get()
            && (self.question.borrow().is_some() || !self.text.borrow().is_empty())
    }

    fn set_text(self: &Rc<Self>, password_text: &str) {
        if *self.text.borrow() == password_text {
            return;
        }
        self.replace_text(password_text.to_owned());
        if !password_text.is_empty() {
            self.has_failed.set(false);
        }
        self.restart_clear();
        self.changed.notify();
    }

    fn restart_clear(self: &Rc<Self>) {
        if let Some(source) = self.clear_timer.take() {
            source.remove();
        }
        let context = Rc::downgrade(self);
        self.clear_timer
            .set(Some(glib::timeout_add_local_once(CLEAR_AFTER, move || {
                if let Some(context) = context.upgrade() {
                    context.clear_timer.set(None);
                    if !context.try_expire() {
                        context.restart_clear();
                    }
                }
            })));
    }

    fn try_expire(self: &Rc<Self>) -> bool {
        if self.is_in_progress.get() || self.question.borrow().is_some() {
            return false;
        }
        self.reset();
        true
    }

    fn show_blocked_exit(self: &Rc<Self>, blocked_exit: BlockedExit) {
        let message = if blocked_exit.has_inhibitors {
            tr("Something is keeping the computer from turning off or restarting. Unlock it first.")
        } else {
            tr("Programs are still open. Select the button again to close them anyway.")
        };
        self.blocked_exit.set(Some(blocked_exit));
        self.pam_message.replace(Some(message));
        self.restart_clear();
        self.changed.notify();
    }

    fn show_refused_suspend(self: &Rc<Self>, message: String) {
        self.blocked_exit.take();
        self.has_refused_suspend.set(true);
        self.pam_message.replace(Some(message));
        self.restart_clear();
        self.changed.notify();
    }

    fn reset(self: &Rc<Self>) {
        let has_refused_suspend = self.has_refused_suspend.take();
        if self.blocked_exit.take().is_some() || has_refused_suspend {
            self.pam_message.replace(None);
        }
        self.target.set(None);
        self.is_in_progress.set(false);
        self.replace_text(String::new());
        self.changed.notify();
    }

    fn toggle_target(&self, target: Target) {
        if self.target.get() == Some(target) {
            self.target.set(None);
        } else {
            self.target.set(Some(target));
            self.focus_requested.notify();
        }
        self.changed.notify();
    }

    fn replace_text(&self, password_text: String) {
        let previous_text = self.text.replace(password_text);
        pam::wipe(&mut previous_text.into_bytes());
    }
}

pub struct Lock {
    palette: Rc<LockPalette>,
    services: Rc<Services>,
    instance: RefCell<Option<Rc<SessionLock>>>,
    context: Rc<Context>,
    wallpaper: Rc<LockWallpaper>,
    surfaces: RefCell<Vec<Rc<Surface>>>,
    retired_surfaces: RefCell<Vec<Rc<Surface>>>,
    replacement_counts: RefCell<HashMap<String, u32>>,
    notifier: RefCell<Option<Rc<LockNotifier>>>,
    reader: RefCell<Option<Rc<Reader>>>,
    is_session_locked: Cell<bool>,
    is_granted: Cell<bool>,
    has_seen_session_lock: Cell<bool>,
    grant_timer: RefCell<Option<glib::SourceId>>,
    unlock_timer: RefCell<Option<glib::SourceId>>,
    sleep_watcher: RefCell<Option<Rc<SleepWatcher>>>,
    sleep_timer: RefCell<Option<glib::SourceId>>,
    _exporter: Option<Rc<GreeterExporter>>,
}

#[derive(Debug, PartialEq)]
enum StallAction {
    Keep,
    Replace,
    GiveUp,
}

fn choose_stall_action(stall: Duration, replacement_count: u32) -> StallAction {
    if stall < STALL_LIMIT {
        return StallAction::Keep;
    }
    if replacement_count >= MAX_REPLACEMENTS {
        return StallAction::GiveUp;
    }
    StallAction::Replace
}

fn report_workspaces_under_lock() {
    if hypr::option_bool(XRAY_OPTION) == Some(true) {
        eprintln!(
            "lock: Hyprland has {XRAY_OPTION} on, so it shows the workspaces until each lock surface has drawn"
        );
    }
}

fn is_ready_for_sleep(is_granted: bool, settled_flags: &[bool]) -> bool {
    is_granted && !settled_flags.is_empty() && settled_flags.iter().all(|is_settled| *is_settled)
}

fn should_lock_at_start(
    is_locked_hint_set: bool,
    is_compositor_locked: Option<bool>,
    is_new_instance: bool,
    should_launch_on_startup: bool,
) -> bool {
    if is_compositor_locked == Some(true) {
        return true;
    }
    if is_new_instance {
        return should_launch_on_startup || is_locked_hint_set;
    }
    is_compositor_locked.is_none() && is_locked_hint_set
}

impl Lock {
    pub fn new(theme: &SharedTheme, services: &Rc<Services>) -> Rc<Self> {
        let wallpaper = LockWallpaper::new(Some(&services.net));
        let palette = LockPalette::new(theme, &wallpaper);
        let lock = Rc::new(Lock {
            _exporter: GreeterExporter::start(&palette, &wallpaper, &services.events),
            palette,
            services: services.clone(),
            instance: RefCell::new(None),
            context: Rc::new(Context {
                can_keep_awake: Cell::new(true),
                ..Context::default()
            }),
            wallpaper,
            surfaces: RefCell::new(Vec::new()),
            retired_surfaces: RefCell::new(Vec::new()),
            replacement_counts: RefCell::new(HashMap::new()),
            notifier: RefCell::new(None),
            reader: RefCell::new(None),
            is_session_locked: Cell::new(false),
            is_granted: Cell::new(false),
            has_seen_session_lock: Cell::new(false),
            grant_timer: RefCell::new(None),
            unlock_timer: RefCell::new(None),
            sleep_watcher: RefCell::new(None),
            sleep_timer: RefCell::new(None),
        });
        let notifier = LockNotifier::watch(
            {
                let lock = Rc::downgrade(&lock);
                move |is_locked| {
                    if let Some(lock) = lock.upgrade() {
                        lock.on_session_changed(is_locked);
                    }
                }
            },
            {
                let lock = Rc::downgrade(&lock);
                move || {
                    if let Some(lock) = lock.upgrade() {
                        lock.notifier.take();
                    }
                }
            },
        );
        lock.notifier.replace(notifier);
        lock.palette
            .listeners
            .add({
                let lock = Rc::downgrade(&lock);
                move || {
                    let Some(lock) = lock.upgrade() else {
                        return;
                    };
                    let surfaces: Vec<Rc<Surface>> = lock
                        .surfaces
                        .borrow()
                        .iter()
                        .chain(lock.retired_surfaces.borrow().iter())
                        .cloned()
                        .collect();
                    for surface in &surfaces {
                        surface.follow_palette();
                    }
                }
            })
            .detach();
        services
            .events
            .subscribe({
                let lock = Rc::downgrade(&lock);
                move |event, _| {
                    let is_granted = lock.upgrade().is_some_and(|lock| lock.is_granted.get());
                    if event == "configreloaded" && is_granted {
                        report_workspaces_under_lock();
                    }
                }
            })
            .detach();
        let weak = Rc::downgrade(&lock);
        glib::spawn_future_local(async move {
            let Ok(system) = gio::bus_get_future(gio::BusType::System).await else {
                return;
            };
            let Some(lock) = weak.upgrade() else {
                return;
            };
            let watcher = SleepWatcher::watch(&system, "Show the lock screen before sleep", {
                let lock = Rc::downgrade(&lock);
                move |is_sleeping| {
                    if let Some(lock) = lock.upgrade() {
                        lock.on_sleep_changed(is_sleeping);
                    }
                }
            });
            lock.sleep_watcher.replace(Some(watcher));
        });
        lock
    }

    fn on_sleep_changed(self: &Rc<Self>, is_sleeping: bool) {
        if let Some(timer) = self.sleep_timer.take() {
            timer.remove();
        }
        if !is_sleeping {
            self.renew_surfaces();
            return;
        }
        self.cancel_unlock();
        self.start_sleep_timer(LOCK_WAIT, |lock| {
            if lock.instance.borrow().is_none() {
                lock.release_sleep();
                return;
            }
            lock.start_sleep_timer(SLEEP_DELAY_LIMIT - LOCK_WAIT, |lock| lock.release_sleep());
        });
        self.check_sleep();
    }

    fn start_sleep_timer(
        self: &Rc<Self>,
        delay: Duration,
        action: impl FnOnce(&Rc<Self>) + 'static,
    ) {
        let lock = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(delay, move || {
            if let Some(lock) = lock.upgrade() {
                lock.sleep_timer.take();
                action(&lock);
            }
        });
        self.sleep_timer.replace(Some(timer));
    }

    fn check_sleep(&self) {
        if self.sleep_timer.borrow().is_none() {
            return;
        }
        let settled_flags: Vec<bool> = self
            .surfaces
            .borrow()
            .iter()
            .map(|surface| surface.is_settled.get())
            .collect();
        if is_ready_for_sleep(self.is_granted.get(), &settled_flags) {
            self.release_sleep();
        }
    }

    fn release_sleep(&self) {
        if let Some(timer) = self.sleep_timer.take() {
            timer.remove();
        }
        if let Some(watcher) = self.sleep_watcher.borrow().as_ref() {
            watcher.release();
        }
    }

    fn renew_surfaces(self: &Rc<Self>) {
        if !self.is_granted.get() {
            return;
        }
        self.replacement_counts.borrow_mut().clear();
        let surfaces = self.surfaces.take();
        for surface in &surfaces {
            surface.destroy();
        }
        self.retired_surfaces.borrow_mut().extend(surfaces);
        let monitors: Vec<gdk::Monitor> = gdk::Display::default()
            .map(|display| {
                display
                    .monitors()
                    .iter::<gdk::Monitor>()
                    .flatten()
                    .collect()
            })
            .unwrap_or_default();
        for monitor in monitors {
            self.cover(&monitor);
        }
    }

    fn retire(&self, surface: &Rc<Surface>) {
        self.surfaces
            .borrow_mut()
            .retain(|tracked_surface| !Rc::ptr_eq(tracked_surface, surface));
        surface.destroy();
        self.retired_surfaces.borrow_mut().push(surface.clone());
    }

    fn release_surface(&self, surface: &Rc<Surface>) {
        let mut released_surfaces = Vec::new();
        for surfaces in [&self.surfaces, &self.retired_surfaces] {
            released_surfaces.extend(
                surfaces
                    .borrow_mut()
                    .extract_if(.., |listed_surface| Rc::ptr_eq(listed_surface, surface)),
            );
        }
        if released_surfaces.is_empty() {
            return;
        }
        self.replacement_counts
            .borrow_mut()
            .remove(&crate::connector(&surface.monitor));
        self.check_sleep();
        self.check_left();
    }

    fn is_tracked(&self, surface: &Rc<Surface>) -> bool {
        self.surfaces
            .borrow()
            .iter()
            .any(|tracked_surface| Rc::ptr_eq(tracked_surface, surface))
    }

    fn watch_frames(self: &Rc<Self>, surface: &Rc<Surface>) {
        let last_frame_time = Rc::new(Cell::new(glib::monotonic_time()));
        let tick_callback = surface.window.add_tick_callback({
            let last_frame_time = last_frame_time.clone();
            move |_, _| {
                last_frame_time.set(glib::monotonic_time());
                glib::ControlFlow::Continue
            }
        });
        let lock = Rc::downgrade(self);
        let weak_surface = Rc::downgrade(surface);
        glib::timeout_add_local_once(DRAW_TIMEOUT, move || {
            tick_callback.remove();
            let stall_micros = glib::monotonic_time() - last_frame_time.get();
            let stall = Duration::from_micros(stall_micros.max(0) as u64);
            if let (Some(lock), Some(surface)) = (lock.upgrade(), weak_surface.upgrade()) {
                lock.replace_if_stalled(&surface, stall);
            }
        });
    }

    fn replace_if_stalled(self: &Rc<Self>, surface: &Rc<Surface>, stall: Duration) {
        if !self.is_granted.get() || !self.is_tracked(surface) {
            return;
        }
        let connector = crate::connector(&surface.monitor);
        let replacement_count = self
            .replacement_counts
            .borrow()
            .get(&connector)
            .copied()
            .unwrap_or(0);
        match choose_stall_action(stall, replacement_count) {
            StallAction::Keep => {}
            StallAction::GiveUp => eprintln!(
                "lock: the lock surface on {connector} has had no frame for {} ms, and its {MAX_REPLACEMENTS} replacements are used up",
                stall.as_millis()
            ),
            StallAction::Replace => {
                eprintln!(
                    "lock: the lock surface on {connector} has had no frame for {} ms, replacing it ({} of {MAX_REPLACEMENTS})",
                    stall.as_millis(),
                    replacement_count + 1
                );
                self.replacement_counts
                    .borrow_mut()
                    .insert(connector, replacement_count + 1);
                self.retire(surface);
                self.cover(&surface.monitor);
                self.check_sleep();
            }
        }
    }

    pub fn lock(self: &Rc<Self>) {
        if self.is_unlocking() {
            self.cancel_unlock();
            return;
        }
        if config::value_bool("/lock/useHyprlock", false)
            && crate::core::process::exists("hyprlock")
        {
            crate::platform::system::desktop::run_shell("pidof hyprlock || hyprlock");
            return;
        }
        if self.instance.borrow().is_some() {
            return;
        }
        self.context.pam_message.replace(None);
        self.context.reset();
        self.wallpaper.reload();
        let instance = Rc::new(SessionLock::new());
        instance.connect_monitor({
            let lock = Rc::downgrade(self);
            move |monitor| {
                if let Some(lock) = lock.upgrade() {
                    lock.cover(monitor);
                }
            }
        });
        instance.connect_locked({
            let lock = Rc::downgrade(self);
            move || {
                if let Some(lock) = lock.upgrade() {
                    lock.on_granted();
                }
            }
        });
        instance.connect_unlocked({
            let lock = Rc::downgrade(self);
            move || {
                if let Some(lock) = lock.upgrade() {
                    lock.on_released();
                }
            }
        });
        instance.connect_failed({
            let lock = Rc::downgrade(self);
            move || {
                if let Some(lock) = lock.upgrade() {
                    lock.on_released();
                }
            }
        });
        self.instance.replace(Some(instance.clone()));
        self.is_granted.set(false);
        self.has_seen_session_lock.set(false);
        self.services.states.set_screen_locked(true);
        instance.lock();
        if self.instance.borrow().is_none() {
            return;
        }
        self.watch_finger();
        let grant_timer = glib::timeout_add_local_once(GRANT_TIMEOUT, {
            let lock = Rc::downgrade(self);
            move || {
                if let Some(lock) = lock.upgrade() {
                    lock.grant_timer.take();
                    if !lock.is_granted.get() {
                        lock.stop_finger();
                        lock.services.states.set_screen_locked(false);
                    }
                }
            }
        });
        self.grant_timer.replace(Some(grant_timer));
    }

    fn watch_finger(self: &Rc<Self>) {
        let lock = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(system) = gio::bus_get_future(gio::BusType::System).await else {
                return;
            };
            let user = glib::user_name().to_string_lossy().into_owned();
            let Some(reader) = Reader::open(&system, &user).await else {
                return;
            };
            let Some(lock) = lock
                .upgrade()
                .filter(|lock| lock.instance.borrow().is_some() && !lock.is_unlocking())
            else {
                return;
            };
            if let Some(previous) = lock.reader.replace(Some(reader.clone())) {
                previous.stop();
            }
            lock.context.is_fingerprint_active.set(true);
            lock.context.changed.notify();
            let lock = Rc::downgrade(&lock);
            reader
                .verify(move || {
                    if let Some(lock) = lock.upgrade() {
                        lock.run_target(lock.context.target(), None);
                    }
                })
                .await;
        });
    }

    fn on_granted(self: &Rc<Self>) {
        if let Some(grant_timer) = self.grant_timer.take() {
            grant_timer.remove();
        }
        let notifier = self.notifier.borrow().clone();
        if let Some(notifier) = notifier {
            notifier.pump();
        }
        self.is_granted.set(true);
        lockhint::set(true);
        report_workspaces_under_lock();
        self.has_seen_session_lock.set(self.is_session_locked.get());
        if !self.services.states.is_screen_locked.get() {
            self.services.states.set_screen_locked(true);
            self.watch_finger();
        }
        let surfaces = self.surfaces.borrow().clone();
        for surface in &surfaces {
            self.watch_frames(surface);
        }
        self.check_sleep();
    }

    fn on_session_changed(self: &Rc<Self>, is_locked: bool) {
        self.is_session_locked.set(is_locked);
        if !self.is_granted.get() {
            return;
        }
        if is_locked {
            self.has_seen_session_lock.set(true);
            return;
        }
        if !self.has_seen_session_lock.get() {
            return;
        }
        let instance = self.instance.borrow().clone();
        match instance {
            Some(instance) => instance.unlock(),
            None => self.on_released(),
        }
    }

    pub fn focus(&self) {
        self.context.focus_requested.notify();
    }

    pub fn start(self: &Rc<Self>) {
        let is_compositor_locked = self
            .notifier
            .borrow()
            .is_some()
            .then(|| self.is_session_locked.get());
        let is_locked_hint_set = is_compositor_locked != Some(true) && lockhint::is_set();
        let is_new_instance = persistent::is_new_hyprland_instance();
        let should_launch_on_startup = config::value_bool("/lock/launchOnStartup", false);
        if should_lock_at_start(
            is_locked_hint_set,
            is_compositor_locked,
            is_new_instance,
            should_launch_on_startup,
        ) {
            self.lock();
            return;
        }
        if is_locked_hint_set {
            lockhint::set(false);
        }
    }

    fn on_released(self: &Rc<Self>) {
        if let Some(grant_timer) = self.grant_timer.take() {
            grant_timer.remove();
        }
        if self.is_granted.replace(false) {
            lockhint::set(false);
        }
        self.has_seen_session_lock.set(false);
        self.instance.replace(None);
        if let Some(unlock_timer) = self.unlock_timer.take() {
            unlock_timer.remove();
        }
        self.stop_finger();
        self.surfaces.borrow_mut().clear();
        self.replacement_counts.borrow_mut().clear();
        let retired_surfaces = self.retired_surfaces.take();
        glib::idle_add_local_once(move || drop(retired_surfaces));
        self.services.states.set_screen_locked(false);
    }

    fn stop_finger(&self) {
        if let Some(reader) = self.reader.take() {
            reader.stop();
        }
        self.context.is_fingerprint_active.set(false);
    }

    fn try_unlock(self: &Rc<Self>, should_also_inhibit: bool) {
        if !self.context.can_submit() {
            return;
        }
        self.context.is_in_progress.set(true);
        self.context.should_also_inhibit.set(should_also_inhibit);
        self.context.pam_message.replace(None);
        self.context.changed.notify();
        let password = self.context.text.borrow().clone();
        let unlock_password = password.clone();
        let target = self.context.target();
        let attempt = self.context.attempt.get();
        let user = glib::user_name().to_string_lossy().into_owned();
        let lock = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let auth_result =
                gio::spawn_blocking(move || pam::authenticate(PAM_SERVICE, &user, password)).await;
            let Some(lock) = lock
                .upgrade()
                .filter(|lock| lock.context.attempt.get() == attempt)
            else {
                pam::wipe(&mut unlock_password.into_bytes());
                return;
            };
            let verdict = auth_result.unwrap_or_default();
            if verdict.is_granted {
                lock.run_target(target, Some(unlock_password));
                return;
            }
            pam::wipe(&mut unlock_password.into_bytes());
            if lock.is_unlocking() {
                return;
            }
            lock.context.replace_text(String::new());
            lock.context.is_in_progress.set(false);
            lock.context.has_failed.set(true);
            lock.context.blocked_exit.set(None);
            lock.context.pam_message.replace(verdict.message);
            lock.context.changed.notify();
            lock.context.shake_requested.notify();
        });
    }

    fn run_target(self: &Rc<Self>, target: Target, password: Option<String>) {
        if let Some(password) = password {
            if target == Target::Unlock
                && !password.is_empty()
                && config::value_bool("/lock/security/unlockKeyring", true)
            {
                self.services.prompter.answer_with_login_password(&password);
                gio::spawn_blocking(move || unlock_keyring(password));
            } else {
                pam::wipe(&mut password.into_bytes());
            }
        }
        if self.is_unlocking() {
            self.keep_awake_if_asked();
            return;
        }
        match target {
            Target::Poweroff => {
                self.request_exit(Exit::Poweroff);
                return;
            }
            Target::Reboot => {
                self.request_exit(Exit::Reboot);
                return;
            }
            Target::Unlock => {}
        }
        self.start_unlock();
        self.context.reset();
        if self.is_unlocking() {
            self.context.is_in_progress.set(true);
            self.context.changed.notify();
        }
        self.keep_awake_if_asked();
    }

    fn request_exit(&self, exit: Exit) {
        let blocked_exit = self.context.blocked_exit.take();
        if blocked_exit.is_some() {
            self.context.pam_message.replace(None);
        }
        let is_confirmed = blocked_exit
            == Some(BlockedExit {
                exit,
                has_inhibitors: false,
            });
        self.context.reset();
        if is_confirmed {
            let context = Rc::downgrade(&self.context);
            self.services.exits.request_forced(exit, move |exit| {
                if let Some(context) = context.upgrade() {
                    context.show_blocked_exit(BlockedExit {
                        exit,
                        has_inhibitors: true,
                    });
                }
            });
            return;
        }
        let context = Rc::downgrade(&self.context);
        self.services
            .exits
            .request_locked(exit, move |exit, has_inhibitors| {
                if let Some(context) = context.upgrade() {
                    context.show_blocked_exit(BlockedExit {
                        exit,
                        has_inhibitors,
                    });
                }
            });
    }

    fn keep_awake_if_asked(&self) {
        if self.context.should_also_inhibit.replace(false)
            && !self.services.session.keeps_awake.get()
        {
            self.services.session.toggle_keep_awake();
        }
    }

    fn press_power(self: &Rc<Self>, target: Target) {
        if self.is_unlocking() {
            return;
        }
        if config::value_bool("/lock/security/requirePasswordToPower", false) {
            self.context.toggle_target(target);
        } else {
            self.run_target(target, None);
        }
    }

    fn is_unlocking(&self) -> bool {
        self.unlock_timer.borrow().is_some()
    }

    fn start_unlock(self: &Rc<Self>) {
        let Some(instance) = self.instance.borrow().clone() else {
            return;
        };
        if !self.is_granted.get() {
            instance.unlock();
            return;
        }
        if self.is_unlocking() {
            return;
        }
        let unlock_timer = glib::timeout_add_local_once(UNLOCK_TIMEOUT, {
            let lock = Rc::downgrade(self);
            move || {
                if let Some(lock) = lock.upgrade() {
                    lock.unlock_timer.take();
                    lock.release_instance();
                }
            }
        });
        self.unlock_timer.replace(Some(unlock_timer));
        self.stop_finger();
        let surfaces = self.surfaces.borrow().clone();
        for surface in &surfaces {
            self.leave(surface, false);
        }
        self.check_left();
    }

    fn cancel_unlock(self: &Rc<Self>) {
        let Some(unlock_timer) = self.unlock_timer.take() else {
            return;
        };
        unlock_timer.remove();
        self.context.attempt.set(self.context.attempt.get() + 1);
        self.context.reset();
        self.renew_surfaces();
        self.watch_finger();
    }

    fn leave(self: &Rc<Self>, surface: &Rc<Surface>, is_immediate: bool) {
        let lock = Rc::downgrade(self);
        surface.leave(is_immediate, move || {
            if let Some(lock) = lock.upgrade() {
                lock.check_left();
            }
        });
    }

    fn check_left(&self) {
        if !self.is_unlocking() {
            return;
        }
        let has_every_surface_left = self
            .surfaces
            .borrow()
            .iter()
            .all(|surface| surface.has_left.get());
        if !has_every_surface_left {
            return;
        }
        if let Some(unlock_timer) = self.unlock_timer.take() {
            unlock_timer.remove();
        }
        self.release_instance();
    }

    fn release_instance(&self) {
        let instance = self.instance.borrow().clone();
        if let Some(instance) = instance {
            instance.unlock();
        }
    }

    fn create_surface(self: &Rc<Self>, monitor: &gdk::Monitor) -> Rc<Surface> {
        let user_name = glib::user_name().to_string_lossy().into_owned();
        self.context
            .display_name
            .replace(passwd::read_display_name(&user_name));
        let sources = SurfaceSources {
            theme: &self.palette.theme,
            context: &self.context,
            wallpaper: &self.wallpaper,
            battery: &self.services.battery,
            xkb: &self.services.xkb,
            tray_bus: self.services.session_bus.as_ref(),
        };
        let callbacks = SurfaceCallbacks {
            on_submit: Rc::new({
                let lock = Rc::downgrade(self);
                move |should_also_inhibit| {
                    if let Some(lock) = lock.upgrade() {
                        lock.try_unlock(should_also_inhibit);
                    }
                }
            }),
            on_suspend: Rc::new({
                let context = Rc::downgrade(&self.context);
                let updates = self.services.updates.clone();
                move || {
                    let (context, updates) = (context.clone(), updates.clone());
                    session::suspend_then(move |has_suspended| {
                        if let Some(context) = context.upgrade()
                            && let Some(message) = session::describe_suspend_failure(
                                has_suspended,
                                updates.is_running_job(),
                            )
                        {
                            context.show_refused_suspend(message);
                        }
                    });
                }
            }),
            on_power: Rc::new({
                let lock = Rc::downgrade(self);
                move |target| {
                    if let Some(lock) = lock.upgrade() {
                        lock.press_power(target);
                    }
                }
            }),
            on_cancel: None,
            on_switch_layout: None,
            on_switch_user: None,
        };
        Surface::new(monitor, &sources, callbacks, !self.is_granted.get())
    }

    fn cover(self: &Rc<Self>, monitor: &gdk::Monitor) {
        let Some(instance) = self.instance.borrow().clone() else {
            return;
        };
        let is_covered = self
            .surfaces
            .borrow()
            .iter()
            .any(|surface| surface.monitor == *monitor);
        if is_covered || !monitor.is_valid() {
            return;
        }
        let surface = self.create_surface(monitor);
        self.surfaces.borrow_mut().push(surface.clone());
        let was_granted = self.is_granted.get();
        instance.assign(&surface.window, monitor);
        if !monitor.is_valid() {
            self.release_surface(&surface);
            return;
        }
        if !self.is_tracked(&surface) {
            return;
        }
        let invalidate_handler = monitor.connect_local("invalidate", true, {
            let lock = Rc::downgrade(self);
            let weak_surface = Rc::downgrade(&surface);
            move |_| {
                if let (Some(lock), Some(surface)) = (lock.upgrade(), weak_surface.upgrade()) {
                    lock.release_surface(&surface);
                }
                None
            }
        });
        surface.scope.defer({
            let monitor = monitor.clone();
            move || monitor.disconnect(invalidate_handler)
        });
        surface.window.present();
        surface.field.grab_focus();
        self.watch_settled(&surface);
        if was_granted {
            self.watch_frames(&surface);
        }
        if self.is_unlocking() {
            self.leave(&surface, true);
        }
    }

    fn watch_settled(self: &Rc<Self>, surface: &Rc<Surface>) {
        let lock = Rc::downgrade(self);
        let weak = Rc::downgrade(surface);
        let is_final_draw_queued = Cell::new(false);
        surface.islands.add_tick_callback(move |islands, clock| {
            let Some(surface) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if surface.is_animating(clock.frame_time()) {
                return glib::ControlFlow::Continue;
            }
            if !is_final_draw_queued.replace(true) {
                islands.queue_draw();
                return glib::ControlFlow::Continue;
            }
            surface.is_settled.set(true);
            if let Some(lock) = lock.upgrade() {
                lock.check_sleep();
            }
            glib::ControlFlow::Break
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_field_is_submitted_only_as_the_answer_to_a_question() {
        let cases = [
            ("", false, false, false),
            ("", true, false, true),
            ("password", false, false, true),
            ("password", false, true, false),
        ];
        for (text, has_question, is_in_progress, can_submit) in cases {
            let context = Context::default();
            context.replace_text(text.to_owned());
            context.is_in_progress.set(is_in_progress);
            context.question.replace(has_question.then(|| Question {
                text: "Verification code:".to_owned(),
                is_secret: false,
            }));
            assert_eq!(
                context.can_submit(),
                can_submit,
                "{text:?} {has_question} {is_in_progress}"
            );
        }
    }

    #[test]
    fn sleep_waits_until_the_lock_is_granted_and_every_surface_has_settled() {
        let cases: [(bool, &[bool], bool); 5] = [
            (false, &[true, true], false),
            (true, &[], false),
            (true, &[true, false], false),
            (true, &[true], true),
            (true, &[true, true], true),
        ];
        for (is_granted, settled_flags, is_ready) in cases {
            assert_eq!(
                is_ready_for_sleep(is_granted, settled_flags),
                is_ready,
                "{is_granted} {settled_flags:?}"
            );
        }
    }

    #[test]
    fn the_shell_locks_at_start_when_the_session_was_left_locked() {
        let cases = [
            (false, Some(false), false, false, false),
            (false, Some(false), false, true, false),
            (false, Some(false), true, false, false),
            (false, Some(false), true, true, true),
            (false, Some(true), false, false, true),
            (false, Some(true), true, false, true),
            (true, Some(true), false, false, true),
            (true, Some(false), false, false, false),
            (true, Some(false), false, true, false),
            (true, Some(false), true, false, true),
            (true, None, false, false, true),
            (true, None, true, false, true),
            (false, None, false, false, false),
            (false, None, true, false, false),
            (false, None, true, true, true),
        ];
        for (
            is_locked_hint_set,
            is_compositor_locked,
            is_new_instance,
            should_launch_on_startup,
            should_lock,
        ) in cases
        {
            assert_eq!(
                should_lock_at_start(
                    is_locked_hint_set,
                    is_compositor_locked,
                    is_new_instance,
                    should_launch_on_startup
                ),
                should_lock,
                "{is_locked_hint_set} {is_compositor_locked:?} {is_new_instance} {should_launch_on_startup}"
            );
        }
    }

    #[test]
    fn a_stalled_surface_is_replaced_at_most_twice() {
        let from_millis = Duration::from_millis;
        let cases = [
            (from_millis(16), 0, StallAction::Keep),
            (from_millis(999), 0, StallAction::Keep),
            (from_millis(1000), 0, StallAction::Replace),
            (from_millis(2000), 1, StallAction::Replace),
            (from_millis(2000), 2, StallAction::GiveUp),
            (from_millis(16), 2, StallAction::Keep),
        ];
        for (stall, replacement_count, stall_action) in cases {
            assert_eq!(
                choose_stall_action(stall, replacement_count),
                stall_action,
                "{stall:?} {replacement_count}"
            );
        }
    }

    #[test]
    fn a_second_click_on_a_power_button_disarms_it() {
        let context = Context::default();
        let focus_count = Rc::new(Cell::new(0));
        let _subscription = context.focus_requested.add({
            let focus_count = focus_count.clone();
            move || focus_count.set(focus_count.get() + 1)
        });
        context.toggle_target(Target::Reboot);
        assert!(context.target() == Target::Reboot);
        context.toggle_target(Target::Poweroff);
        assert!(context.target() == Target::Poweroff);
        assert_eq!(focus_count.get(), 2);
        context.toggle_target(Target::Poweroff);
        assert!(context.target() == Target::Unlock);
        assert_eq!(focus_count.get(), 2);
    }

    #[test]
    fn the_field_does_not_clear_itself_while_the_password_is_checked() {
        let context = Rc::new(Context::default());
        context.text.replace("secret".to_owned());
        context.target.set(Some(Target::Reboot));
        context.is_in_progress.set(true);
        assert!(!context.try_expire());
        assert!(context.is_in_progress.get());
        assert_eq!(*context.text.borrow(), "secret");
        assert!(context.target() == Target::Reboot);

        context.is_in_progress.set(false);
        assert!(context.try_expire());
        assert_eq!(*context.text.borrow(), "");
        assert!(context.target() == Target::Unlock);
    }

    #[test]
    fn the_offer_to_close_apps_anyway_expires_with_the_field() {
        let context = Rc::new(Context::default());
        context.blocked_exit.set(Some(BlockedExit {
            exit: Exit::Poweroff,
            has_inhibitors: false,
        }));
        context
            .pam_message
            .replace(Some("Programs are still open".to_owned()));
        assert!(context.try_expire());
        assert!(context.blocked_exit.get().is_none());
        assert_eq!(*context.pam_message.borrow(), None);

        context
            .pam_message
            .replace(Some("Wrong password".to_owned()));
        assert!(context.try_expire());
        assert_eq!(
            context.pam_message.borrow().as_deref(),
            Some("Wrong password")
        );
    }

    #[test]
    fn a_block_by_inhibitors_offers_no_second_press_and_a_block_by_programs_does() {
        crate::core::i18n::use_language("en_US");
        let context = Rc::new(Context::default());
        for (has_inhibitors, is_offer_expected) in [(true, false), (false, true)] {
            context.show_blocked_exit(BlockedExit {
                exit: Exit::Poweroff,
                has_inhibitors,
            });
            let is_offered = context
                .blocked_exit
                .get()
                .is_some_and(|blocked_exit| !blocked_exit.has_inhibitors);
            assert_eq!(is_offered, is_offer_expected);
            assert!(context.pam_message.borrow().is_some());
            assert!(context.try_expire());
            assert_eq!(*context.pam_message.borrow(), None);
        }
    }

    #[test]
    fn a_refused_suspend_withdraws_the_offer_to_close_apps_and_expires_with_the_field() {
        let context = Rc::new(Context::default());
        context.blocked_exit.set(Some(BlockedExit {
            exit: Exit::Poweroff,
            has_inhibitors: false,
        }));
        context.show_refused_suspend("Sleep is off".to_owned());
        assert!(context.blocked_exit.get().is_none());
        assert!(context.try_expire());
        assert_eq!(*context.pam_message.borrow(), None);
    }
}
