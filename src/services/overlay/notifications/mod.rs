pub mod appnames;
#[cfg(test)]
mod fixture;
mod history;
pub mod images;
pub mod rules;
pub mod server;
mod sound;

use gtk4::glib::{self, Variant};
use gtk4::prelude::*;
use gtk4::{gdk, gio};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::poll_fn;
use std::rc::Rc;
use std::task::{Poll, Waker};
use std::time::Duration;

use self::history::HistoryKey;
use self::images::named_icon;
use self::sound::BurstLimiter;
use crate::core::listeners::{Listeners, Subscription};
use crate::core::{config, watch};
use crate::services::files::encryption::{Document, EncryptedStore, FileGroup};
use crate::services::hyprland::games::Games;
use crate::services::media::deviceusage::DeviceUsage;
use crate::services::session::deadline::{Deadline, Hold};

const SILENT_UNTIL: [&str; 2] = ["notifications", "silentUntil"];
pub const QUIET_APPS: &str = "/notifications/quietApps";
pub const FORGOTTEN_APPS: &str = "/notifications/forgottenApps";
pub const SILENT_APPS: &str = "/notifications/silentApps";
pub const APP_URGENCY: &str = "/notifications/appUrgency";
pub const HIDE_WHILE_SHARING: &str = "/notifications/hideWhileSharing";
const URGENCY_CRITICAL: u8 = 2;
const HISTORY_LIMIT: usize = 50;
pub const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

pub const FILE_GROUPS: [FileGroup; 3] = [
    history::FILE_GROUP,
    images::FILE_GROUP,
    appnames::FILE_GROUP,
];

#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub label: String,
    pub placeholder: String,
}

#[derive(Clone)]
pub struct Notification {
    pub id: u32,
    pub actions: Vec<(String, String)>,
    pub reply: Option<Reply>,
    pub app_icon: String,
    pub app_name: String,
    pub body: String,
    pub image: String,
    pub summary: String,
    pub time_millis: i64,
    pub urgency: u8,
    pub is_transient: bool,
    pub is_popup: bool,
    pub timeout_millis: i32,
}

#[derive(Clone)]
pub struct Group {
    pub app_name: String,
    pub app_icon: String,
    pub time_millis: i64,
    pub notifications: Vec<Notification>,
}

impl Group {
    pub fn is_urgent(&self) -> bool {
        self.notifications.iter().any(|entry| entry.urgency == 2)
    }

    pub fn ids(&self) -> Vec<u32> {
        self.notifications.iter().map(|entry| entry.id).collect()
    }

    pub fn is_shown_like(&self, notifications: &[Notification]) -> bool {
        self.notifications.len() == notifications.len()
            && self
                .notifications
                .iter()
                .zip(notifications)
                .all(|(entry, other)| entry.is_shown_like(other))
    }
}

impl Notification {
    fn is_shown_like(&self, other: &Notification) -> bool {
        let Notification {
            id,
            actions,
            reply,
            app_icon,
            app_name,
            body,
            image,
            summary,
            time_millis,
            urgency,
            is_transient: _,
            is_popup: _,
            timeout_millis: _,
        } = self;
        (
            *id,
            actions,
            reply,
            app_icon,
            app_name,
            body,
            image,
            summary,
            *time_millis,
            *urgency,
        ) == (
            other.id,
            &other.actions,
            &other.reply,
            &other.app_icon,
            &other.app_name,
            &other.body,
            &other.image,
            &other.summary,
            other.time_millis,
            other.urgency,
        )
    }
}

#[derive(Clone)]
pub struct Notifications {
    pub list: Rc<RefCell<Vec<Notification>>>,
    pub unread_count: Rc<Cell<u32>>,
    pub is_silent: Rc<Cell<bool>>,
    silent_deadline: Rc<Deadline>,
    unread_ids: Rc<RefCell<HashSet<u32>>>,
    next_id: Rc<Cell<u32>>,
    is_inhibited: Rc<Cell<bool>>,
    is_sharing: Rc<Cell<bool>>,
    games: Games,
    games_watch: Rc<RefCell<Option<watch::Watch>>>,
    connection: Option<gio::DBusConnection>,
    listeners: Rc<Listeners>,
    timers: Rc<RefCell<HashMap<u32, glib::SourceId>>>,
    drafts: Rc<RefCell<HashMap<u32, String>>>,
    applied_image_requests: Rc<RefCell<HashMap<u32, u64>>>,
    next_image_request: Rc<Cell<u64>>,
    recent_arrival_millis: Rc<RefCell<HashMap<String, VecDeque<i64>>>>,
    sound_limiter: Rc<BurstLimiter>,
    store: Rc<EncryptedStore>,
    history: Rc<Document>,
    removed_keys: Rc<RefCell<HashSet<HistoryKey>>>,
    unknown_removed_ids: Rc<RefCell<HashSet<u32>>>,
    app_names: Rc<RefCell<Vec<String>>>,
    app_names_document: Rc<Document>,
}

impl Notifications {
    pub fn new(
        store: &Rc<EncryptedStore>,
        config: &crate::core::config::Config,
        session: Option<gio::DBusConnection>,
        system: Option<&gio::DBusConnection>,
        device_usage: &DeviceUsage,
        games: &Games,
    ) -> Self {
        let is_silent = Rc::new(Cell::new(false));
        let listeners: Rc<Listeners> = Rc::default();
        let silent_deadline = Deadline::new(SILENT_UNTIL, system, {
            let is_silent = is_silent.clone();
            let listeners = listeners.clone();
            move || {
                store_silent(&is_silent, false);
                listeners.notify();
            }
        });
        match silent_deadline.restore(config.notifications_silent) {
            Some(hold) => {
                is_silent.set(true);
                if let Hold::Until(end_secs) = hold {
                    silent_deadline.start(end_secs);
                }
            }
            None if config.notifications_silent => {
                silent_deadline.clear();
                store_silent(&is_silent, false);
            }
            None => {}
        }
        let notifications = Notifications {
            list: Rc::default(),
            unread_count: Rc::new(Cell::new(0)),
            is_silent,
            silent_deadline,
            unread_ids: Rc::default(),
            // Ids of the last session are unknown until its history loads, and an app may still close
            // or replace one of them: counting from the clock keeps clear of them.
            next_id: Rc::new(Cell::new((glib::real_time() / 1_000_000) as u32)),
            is_inhibited: Rc::new(Cell::new(false)),
            is_sharing: Rc::new(Cell::new(!device_usage.usage().screens.is_empty())),
            games: games.clone(),
            games_watch: Rc::default(),
            connection: session,
            listeners,
            timers: Rc::new(RefCell::new(HashMap::new())),
            drafts: Rc::new(RefCell::new(HashMap::new())),
            applied_image_requests: Rc::default(),
            next_image_request: Rc::new(Cell::new(glib::real_time().unsigned_abs())),
            recent_arrival_millis: Rc::default(),
            sound_limiter: Rc::default(),
            store: store.clone(),
            history: Document::new(store, history::FILE_NAME),
            removed_keys: Rc::default(),
            unknown_removed_ids: Rc::default(),
            app_names: Rc::default(),
            app_names_document: Document::new(store, appnames::FILE_NAME),
        };
        notifications.follow_store();
        notifications.serve();
        let watcher = notifications.clone();
        let usage = device_usage.clone();
        device_usage
            .subscribe(move || watcher.set_sharing(!usage.usage().screens.is_empty()))
            .detach();
        games
            .subscribe({
                let notifications = notifications.clone();
                move || notifications.end_popups_over_game()
            })
            .detach();
        notifications
            .games_watch
            .replace(Some(watch::config(config::GAMES_HIDE_NOTIFICATIONS, {
                let notifications = notifications.clone();
                move || notifications.end_popups_over_game()
            })));
        notifications
    }

    fn is_over_game(&self) -> bool {
        config::value_bool(config::GAMES_HIDE_NOTIFICATIONS, false)
            && find_popup_monitor().is_some_and(|monitor| self.games.is_on_screen(&monitor))
    }

    pub fn end_popups_over_game(&self) {
        let has_popup = self.list.borrow().iter().any(|entry| entry.is_popup);
        if has_popup && self.is_over_game() {
            self.timeout_where(|entry| entry.urgency != URGENCY_CRITICAL);
        }
    }

    fn follow_store(&self) {
        self.history.follow({
            let notifications = self.clone();
            move |contents| notifications.load_history(&contents.unwrap_or_default())
        });
        self.app_names_document.follow({
            let notifications = self.clone();
            move |contents| notifications.load_app_names(&contents.unwrap_or_default())
        });
    }

    fn set_sharing(&self, is_sharing: bool) {
        if self.is_sharing.replace(is_sharing) != is_sharing
            && is_sharing
            && self.is_hidden_by_sharing()
        {
            self.timeout_all();
        }
    }

    fn is_hidden_by_sharing(&self) -> bool {
        self.is_sharing.get() && config::value_bool(HIDE_WHILE_SHARING, true)
    }

    pub fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.listeners.add(listener)
    }

    pub async fn wait_for_change(&self) {
        let has_changed = Rc::new(Cell::new(false));
        let waker: Rc<RefCell<Option<Waker>>> = Rc::default();
        let _subscription = self.subscribe({
            let (has_changed, waker) = (has_changed.clone(), waker.clone());
            move || {
                has_changed.set(true);
                if let Some(waker) = waker.take() {
                    waker.wake();
                }
            }
        });
        poll_fn(|context| {
            if has_changed.get() {
                return Poll::Ready(());
            }
            waker.replace(Some(context.waker().clone()));
            Poll::Pending
        })
        .await;
    }

    pub fn set_inhibited(&self, is_inhibited: bool) {
        self.is_inhibited.set(is_inhibited);
        if is_inhibited {
            self.timeout_all();
            self.mark_all_read();
        }
    }

    pub fn mark_all_read(&self) {
        self.unread_ids.borrow_mut().clear();
        if self.unread_count.replace(0) != 0 {
            self.announce();
        }
    }

    fn mark_unread(&self, id: u32) {
        if self.unread_ids.borrow_mut().insert(id) {
            self.unread_count.set(self.unread_count.get() + 1);
        }
    }

    fn forget_unread(&self, id: u32) {
        if self.unread_ids.borrow_mut().remove(&id) {
            self.unread_count
                .set(self.unread_count.get().saturating_sub(1));
        }
    }

    pub fn set_silent(&self, is_silent: bool) {
        self.silent_deadline.clear();
        store_silent(&self.is_silent, is_silent);
        self.announce();
    }

    pub fn silence(&self, hold: Hold) {
        store_silent(&self.is_silent, true);
        match hold {
            Hold::Indefinite => self.silent_deadline.clear(),
            Hold::Until(end_secs) => self.silent_deadline.start(end_secs),
        }
        self.announce();
    }

    pub fn silent_end_secs(&self) -> Option<i64> {
        self.silent_deadline.end_secs()
    }

    pub fn groups(&self, is_popup_only: bool) -> Vec<Group> {
        let mut groups: Vec<Group> = Vec::new();
        for notification in self.list.borrow().iter() {
            if is_popup_only && !notification.is_popup {
                continue;
            }
            match groups
                .iter_mut()
                .find(|group| group.app_name == notification.app_name)
            {
                Some(group) => {
                    group.time_millis = group.time_millis.max(notification.time_millis);
                    if group.app_icon.is_empty() {
                        group.app_icon = notification.app_icon.clone();
                    }
                    group.notifications.push(notification.clone());
                }
                None => groups.push(Group {
                    app_name: notification.app_name.clone(),
                    app_icon: notification.app_icon.clone(),
                    time_millis: notification.time_millis,
                    notifications: vec![notification.clone()],
                }),
            }
        }
        groups.sort_by_key(|group| std::cmp::Reverse(group.time_millis));
        groups
    }

    pub fn latest_popup_id(&self) -> Option<u32> {
        self.list
            .borrow()
            .iter()
            .filter(|entry| entry.is_popup)
            .max_by_key(|entry| (entry.time_millis, entry.id))
            .map(|entry| entry.id)
    }

    pub fn hold(&self, ids: &[u32]) {
        for id in ids {
            self.stop_timer(*id);
        }
    }

    pub fn release(&self, ids: &[u32]) {
        for id in ids {
            if self.drafts.borrow().contains_key(id) {
                continue;
            }
            let timeout_millis = self
                .list
                .borrow()
                .iter()
                .find(|entry| entry.id == *id && entry.is_popup)
                .map(|entry| entry.timeout_millis)
                .unwrap_or(0);
            if timeout_millis != 0 {
                self.arm_timer(*id, timeout_millis);
            }
        }
    }

    pub fn dismiss(&self, id: u32) {
        self.discard(id, 2);
    }

    pub fn discard_all(&self) {
        let ids: Vec<u32> = self.list.borrow().iter().map(|entry| entry.id).collect();
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            self.forget_state(*id);
        }
        let removed: Vec<Notification> = self.list.borrow_mut().drain(..).collect();
        self.save_history();
        for notification in &removed {
            self.record_removal(notification);
            self.remove_stored_image(&notification.image);
        }
        for id in &ids {
            self.emit_closed(*id, 2);
        }
        self.announce();
    }

    pub fn invoke(&self, id: u32, key: &str) {
        if let Some(connection) = &self.connection {
            let _ = connection.emit_signal(
                None,
                PATH,
                NAME,
                "ActionInvoked",
                Some(&(id, key).to_variant()),
            );
        }
        self.discard(id, 2);
    }

    pub fn draft(&self, id: u32) -> Option<String> {
        self.drafts.borrow().get(&id).cloned()
    }

    pub fn set_draft(&self, id: u32, text: &str) {
        self.stop_timer(id);
        self.drafts.borrow_mut().insert(id, text.to_owned());
    }

    pub fn drop_draft(&self, id: u32) {
        if self.drafts.borrow_mut().remove(&id).is_some() {
            self.release(&[id]);
        }
    }

    pub fn reply(&self, id: u32, text: &str) {
        if let Some(connection) = &self.connection {
            let _ = connection.emit_signal(
                None,
                PATH,
                NAME,
                "NotificationReplied",
                Some(&(id, text).to_variant()),
            );
        }
        self.discard(id, 2);
    }

    pub fn timeout_all(&self) {
        self.timeout_where(|_| true);
    }

    fn timeout_where(&self, should_end: impl Fn(&Notification) -> bool) {
        let popups: Vec<(u32, bool)> = self
            .list
            .borrow()
            .iter()
            .filter(|entry| entry.is_popup && should_end(entry))
            .map(|entry| (entry.id, entry.is_transient))
            .collect();
        if popups.is_empty() {
            return;
        }
        for (id, _) in &popups {
            self.stop_timer(*id);
        }
        for notification in self.list.borrow_mut().iter_mut() {
            if popups.iter().any(|(id, _)| *id == notification.id) {
                notification.is_popup = false;
            }
        }
        for (id, is_transient) in popups {
            if is_transient {
                self.discard(id, 1);
            }
        }
        self.announce();
    }

    fn expire(&self, id: u32) {
        self.stop_timer(id);
        let is_transient = self
            .list
            .borrow()
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.is_transient);
        match is_transient {
            Some(true) => self.discard(id, 1),
            Some(false) => {
                let mut has_changed = false;
                for notification in self.list.borrow_mut().iter_mut() {
                    if notification.id == id && notification.is_popup {
                        notification.is_popup = false;
                        has_changed = true;
                    }
                }
                if has_changed {
                    self.announce();
                }
            }
            None => {}
        }
    }

    fn stop_timer(&self, id: u32) {
        if let Some(source) = self.timers.borrow_mut().remove(&id) {
            source.remove();
        }
    }

    fn arm_timer(&self, id: u32, timeout_millis: i32) {
        self.stop_timer(id);
        let notifications = self.clone();
        let source =
            glib::timeout_add_local_once(Duration::from_millis(timeout_millis as u64), move || {
                notifications.timers.borrow_mut().remove(&id);
                notifications.expire(id);
            });
        self.timers.borrow_mut().insert(id, source);
    }

    fn forget_state(&self, id: u32) {
        self.stop_timer(id);
        self.drafts.borrow_mut().remove(&id);
        self.forget_unread(id);
        self.applied_image_requests.borrow_mut().remove(&id);
    }

    fn discard(&self, id: u32, reason: u32) {
        self.forget_state(id);
        let removed = {
            let mut list = self.list.borrow_mut();
            list.iter()
                .position(|notification| notification.id == id)
                .map(|index| list.remove(index))
        };
        let Some(removed) = removed else {
            self.record_unknown_removal(id);
            return;
        };
        self.save_history();
        self.record_removal(&removed);
        self.remove_stored_image(&removed.image);
        self.emit_closed(id, reason);
        self.announce();
    }

    fn emit_closed(&self, id: u32, reason: u32) {
        let Some(connection) = &self.connection else {
            return;
        };
        let _ = connection.emit_signal(
            None,
            PATH,
            NAME,
            "NotificationClosed",
            Some(&(id, reason).to_variant()),
        );
    }

    fn emit_closed_after_reply(&self, id: u32, reason: u32) {
        if self.connection.is_none() {
            return;
        }
        let notifications = self.clone();
        glib::idle_add_local_once(move || notifications.emit_closed(id, reason));
    }

    fn trim_history(&self) {
        let evicted_entries = evict_oldest(&mut self.list.borrow_mut(), HISTORY_LIMIT);
        for notification in &evicted_entries {
            self.forget_state(notification.id);
            self.record_removal(notification);
            self.remove_stored_image(&notification.image);
            self.emit_closed(notification.id, 4);
        }
    }

    fn announce(&self) {
        self.listeners.notify();
    }

    fn contains(&self, id: u32) -> bool {
        id != 0 && self.list.borrow().iter().any(|entry| entry.id == id)
    }

    fn take_id(&self, replaces_id: u32) -> u32 {
        if self.contains(replaces_id) {
            return replaces_id;
        }
        let id = self.next_id.get();
        self.next_id.set(id.wrapping_add(1).max(1));
        id
    }
}

pub fn find_popup_monitor() -> Option<String> {
    let forced_name = config::value_bool("/notifications/forceMonitor/enable", false)
        .then(|| config::value_str("/notifications/forceMonitor/name"))
        .flatten()
        .filter(|name| !name.is_empty());
    let is_connected = |name: &str| {
        gdk::Display::default().is_some_and(|display| {
            display
                .monitors()
                .iter::<gdk::Monitor>()
                .flatten()
                .any(|monitor| monitor.connector().as_deref() == Some(name))
        })
    };
    match forced_name {
        Some(name) if is_connected(&name) => Some(name),
        _ => crate::platform::hyprland::hypr::focused_monitor(),
    }
}

fn evict_oldest(list: &mut Vec<Notification>, limit: usize) -> Vec<Notification> {
    let mut evicted_entries = Vec::new();
    while list.len() > limit {
        let index = list[..list.len() - 1]
            .iter()
            .position(|entry| entry.urgency != URGENCY_CRITICAL)
            .unwrap_or(0);
        evicted_entries.push(list.remove(index));
    }
    evicted_entries
}

pub fn is_app_listed(pointer: &str, app_name: &str) -> bool {
    config::value(pointer)
        .and_then(|value| value.as_array().cloned())
        .is_some_and(|names| names.iter().any(|name| name.as_str() == Some(app_name)))
}

pub fn app_icon_name(app_name: &str) -> String {
    named_icon(app_name)
}

fn hint(hints: &Variant, key: &str) -> Option<Variant> {
    hints
        .iter()
        .find(|pair| pair.child_value(0).str() == Some(key))
        .and_then(|pair| pair.child_value(1).as_variant())
}

fn hint_string(hints: &Variant, key: &str) -> Option<String> {
    hint(hints, key)?.str().map(str::to_owned)
}

#[cfg(test)]
pub fn sample_group(reply_flags: &[bool]) -> Group {
    let notifications = reply_flags
        .iter()
        .enumerate()
        .map(|(index, has_reply)| Notification {
            id: index as u32 + 1,
            actions: Vec::new(),
            reply: has_reply.then(|| Reply {
                label: String::new(),
                placeholder: String::new(),
            }),
            app_icon: String::new(),
            app_name: "Chat".to_owned(),
            body: String::new(),
            image: String::new(),
            summary: String::new(),
            time_millis: 0,
            urgency: 1,
            is_transient: false,
            is_popup: true,
            timeout_millis: 0,
        })
        .collect();
    Group {
        app_name: "Chat".to_owned(),
        app_icon: String::new(),
        time_millis: 0,
        notifications,
    }
}

fn store_silent(is_silent: &Cell<bool>, value: bool) {
    is_silent.set(value);
    config::store_flag("notifications", "silent", value);
}

#[cfg(test)]
mod tests {
    use super::fixture::new_detached;
    use super::*;

    #[test]
    fn a_wait_ends_with_the_next_change() {
        let notifications = new_detached();
        let context = glib::MainContext::new();
        let has_ended = Rc::new(Cell::new(false));
        context.spawn_local({
            let (notifications, has_ended) = (notifications.clone(), has_ended.clone());
            async move {
                notifications.wait_for_change().await;
                has_ended.set(true);
            }
        });
        while context.iteration(false) {}
        assert!(!has_ended.get());
        notifications.announce();
        while context.iteration(false) {}
        assert!(has_ended.get());
    }

    #[test]
    fn sharing_follows_the_screen_state_at_once() {
        let notifications = new_detached();
        notifications.set_sharing(true);
        assert!(notifications.is_sharing.get());
        notifications.set_sharing(false);
        assert!(!notifications.is_sharing.get());
    }

    #[test]
    fn the_latest_popup_is_the_newest_one_still_on_screen() {
        let notifications = new_detached();
        assert_eq!(notifications.latest_popup_id(), None);
        notifications
            .list
            .replace(sample_group(&[false, false, false]).notifications);
        let set_times = |times: [i64; 3], popups: [bool; 3]| {
            for (index, entry) in notifications.list.borrow_mut().iter_mut().enumerate() {
                entry.time_millis = times[index];
                entry.is_popup = popups[index];
            }
        };
        set_times([10, 30, 20], [true; 3]);
        assert_eq!(notifications.latest_popup_id(), Some(2));
        set_times([10, 30, 20], [true, false, true]);
        assert_eq!(notifications.latest_popup_id(), Some(3));
        set_times([10, 10, 10], [true; 3]);
        assert_eq!(notifications.latest_popup_id(), Some(3));
        set_times([10, 30, 20], [false; 3]);
        assert_eq!(notifications.latest_popup_id(), None);
    }

    #[test]
    fn ending_popups_by_a_filter_leaves_the_others_on_screen() {
        let notifications = new_detached();
        notifications
            .list
            .replace(sample_group(&[false, false, false]).notifications);
        for (entry, urgency) in notifications.list.borrow_mut().iter_mut().zip([1, 2, 0]) {
            entry.urgency = urgency;
        }
        notifications.timeout_where(|entry| entry.urgency != URGENCY_CRITICAL);
        let popups: Vec<bool> = notifications
            .list
            .borrow()
            .iter()
            .map(|entry| entry.is_popup)
            .collect();
        assert_eq!(popups, [false, true, false]);
        notifications.timeout_all();
        assert!(
            notifications
                .list
                .borrow()
                .iter()
                .all(|entry| !entry.is_popup)
        );
    }

    #[test]
    fn a_replaced_notification_counts_once_until_it_is_read() {
        let notifications = new_detached();
        for _ in 0..50 {
            notifications.mark_unread(42);
        }
        notifications.mark_unread(7);
        assert_eq!(notifications.unread_count.get(), 2);
        notifications.mark_all_read();
        assert_eq!(notifications.unread_count.get(), 0);
        notifications.mark_unread(42);
        assert_eq!(notifications.unread_count.get(), 1);
    }

    #[test]
    fn a_group_is_shown_alike_only_while_its_visible_content_is_the_same() {
        let group = sample_group(&[false, true]);
        let mut notifications = group.notifications.clone();
        notifications[0].is_popup = false;
        notifications[1].timeout_millis = 5000;
        notifications[1].is_transient = true;
        assert!(group.is_shown_like(&notifications));

        let changes: [fn(&mut Notification); 9] = [
            |entry| entry.summary = "Replaced".to_owned(),
            |entry| entry.image = "/cover.png".to_owned(),
            |entry| entry.body = "New text".to_owned(),
            |entry| entry.actions = vec![("open".to_owned(), "Open".to_owned())],
            |entry| entry.reply = None,
            |entry| entry.app_icon = "chat".to_owned(),
            |entry| entry.time_millis = 1,
            |entry| entry.urgency = 2,
            |entry| entry.id = 9,
        ];
        for change in changes {
            let mut changed = group.notifications.clone();
            change(&mut changed[1]);
            assert!(!group.is_shown_like(&changed));
        }
        assert!(!group.is_shown_like(&group.notifications[..1]));
    }

    #[test]
    fn an_image_request_applies_only_when_newer_than_the_last_applied_one() {
        let notifications = new_detached();
        notifications
            .list
            .replace(sample_group(&[false]).notifications);
        let id = notifications.list.borrow()[0].id;
        notifications.list.borrow_mut()[0].image = "/old.png".to_owned();
        let image = || notifications.list.borrow()[0].image.clone();

        let older_request = notifications.take_image_request();
        let newer_request = notifications.take_image_request();
        assert_eq!(
            notifications.apply_image(id, newer_request, "/new.png".to_owned()),
            (true, Some("/old.png".to_owned()))
        );
        assert_eq!(image(), "/new.png");
        assert_eq!(
            notifications.apply_image(id, older_request, "/older.png".to_owned()),
            (false, Some("/older.png".to_owned()))
        );
        assert_eq!(image(), "/new.png");

        let same_request = notifications.take_image_request();
        assert_eq!(
            notifications.apply_image(id, same_request, "/new.png".to_owned()),
            (false, None)
        );
        let gone_request = notifications.take_image_request();
        assert_eq!(
            notifications.apply_image(99, gone_request, "/gone.png".to_owned()),
            (false, Some("/gone.png".to_owned()))
        );
    }

    #[test]
    fn only_a_held_notification_can_be_replaced() {
        let notifications = new_detached();
        notifications
            .list
            .replace(sample_group(&[false, false]).notifications);
        notifications.next_id.set(3);
        assert_eq!(notifications.take_id(2), 2);
        assert_eq!(notifications.take_id(0), 3);
        assert_eq!(notifications.take_id(7), 4);
        assert_eq!(notifications.take_id(4), 5);
    }

    #[test]
    fn a_removed_unread_notification_leaves_the_count() {
        let notifications = new_detached();
        notifications.mark_unread(42);
        notifications.mark_unread(7);
        notifications.dismiss(42);
        assert_eq!(notifications.unread_count.get(), 1);
        notifications.dismiss(42);
        assert_eq!(notifications.unread_count.get(), 1);
        notifications.mark_unread(42);
        assert_eq!(notifications.unread_count.get(), 2);
    }

    #[test]
    fn a_forgotten_notification_leaves_no_draft_unread_mark_or_image_request() {
        let notifications = new_detached();
        notifications.set_draft(42, "half a reply");
        notifications.mark_unread(42);
        notifications
            .applied_image_requests
            .borrow_mut()
            .insert(42, 3);
        notifications.forget_state(42);
        assert_eq!(notifications.draft(42), None);
        assert_eq!(notifications.unread_count.get(), 0);
        assert!(notifications.applied_image_requests.borrow().is_empty());
    }

    fn build_history(urgencies: &[u8]) -> Vec<Notification> {
        let mut list = sample_group(&vec![false; urgencies.len()]).notifications;
        for (entry, urgency) in list.iter_mut().zip(urgencies) {
            entry.urgency = *urgency;
        }
        list
    }

    type EvictionCase<'a> = (&'a [u8], usize, &'a [u32], &'a [u32]);

    fn collect_ids(list: &[Notification]) -> Vec<u32> {
        list.iter().map(|entry| entry.id).collect()
    }

    #[test]
    fn the_oldest_non_critical_notifications_are_evicted_first() {
        let cases: [EvictionCase; 6] = [
            (&[1, 1, 1, 1], 3, &[2, 3, 4], &[1]),
            (&[2, 1, 1, 1], 3, &[1, 3, 4], &[2]),
            (&[2, 1, 2, 1, 1], 2, &[3, 5], &[2, 4, 1]),
            (&[2, 2, 2, 1], 3, &[2, 3, 4], &[1]),
            (&[2, 2, 2, 2], 2, &[3, 4], &[1, 2]),
            (&[1, 1], 5, &[1, 2], &[]),
        ];
        for (urgencies, limit, kept_ids, evicted_ids) in cases {
            let mut list = build_history(urgencies);
            let evicted_entries = evict_oldest(&mut list, limit);
            assert_eq!(collect_ids(&list), kept_ids, "{urgencies:?} {limit}");
            assert_eq!(
                collect_ids(&evicted_entries),
                evicted_ids,
                "{urgencies:?} {limit}"
            );
        }
    }

    #[test]
    fn trimming_the_history_forgets_what_the_evicted_ones_held() {
        let notifications = new_detached();
        let mut list = build_history(&[1; HISTORY_LIMIT + 2]);
        for (index, entry) in list.iter_mut().enumerate() {
            entry.id = 900_000 + index as u32;
        }
        notifications.list.replace(list);
        notifications.mark_unread(900_000);
        notifications.mark_unread(900_050);
        notifications.trim_history();
        assert_eq!(notifications.list.borrow().len(), HISTORY_LIMIT);
        assert_eq!(notifications.list.borrow()[0].id, 900_002);
        assert_eq!(notifications.unread_count.get(), 1);
    }
}
