use gtk4::gio;
use gtk4::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
#[cfg(test)]
use std::sync::Arc;
use std::time::Duration;

use super::schedule::Span;
use crate::core::config::{self, ScheduleMode};
use crate::core::listeners::{Listeners, Subscription};
use crate::core::sun::{self, Date, Daylight, Position};
use crate::core::{persistent, watch};
use crate::platform::dbus::geoclue;
#[cfg(test)]
use crate::services::files::encryption::fakes::{FakeKeySource, ScratchFolder};
use crate::services::files::encryption::{Document, EncryptedStore, FileGroup, Importer};

const LEGACY_STATE_KEY: &str = "location";
const FILE_NAME: &str = "state/location.json";
const CACHE_LOAD_TIMEOUT: Duration = Duration::from_secs(5);

pub const FILE_GROUP: FileGroup = FileGroup {
    folder: "state",
    contains: |file_name| file_name == "location.json",
    merge: Some(|stored_bytes, recent_bytes| pick_valid(recent_bytes, stored_bytes)),
};

pub const IMPORTER: Importer = Importer {
    name: FILE_NAME,
    merge: |stored_bytes, legacy_bytes| pick_valid(stored_bytes, legacy_bytes),
    read: || {
        persistent::read(&[LEGACY_STATE_KEY]).map(|position| position.to_string().into_bytes())
    },
    remove: || persistent::remove(LEGACY_STATE_KEY),
};

pub enum LocationUpdate {
    CacheSettled,
    Found,
    Failed { had_position: bool },
}

pub struct Location {
    live_position: Cell<Option<Position>>,
    cached_position: Cell<Option<Position>>,
    document: Rc<Document>,
    has_load_timed_out: Cell<bool>,
    system: Option<gio::DBusConnection>,
    client: RefCell<Option<geoclue::LocationClientSlot>>,
    listeners: Listeners<LocationUpdate>,
    watches: RefCell<Vec<watch::Watch>>,
}

impl Location {
    pub fn new(store: &Rc<EncryptedStore>, system: Option<gio::DBusConnection>) -> Rc<Self> {
        let location = Rc::new(Location {
            live_position: Cell::new(None),
            cached_position: Cell::new(None),
            document: Document::new(store, FILE_NAME),
            has_load_timed_out: Cell::new(false),
            system,
            client: RefCell::new(None),
            listeners: Listeners::default(),
            watches: RefCell::default(),
        });
        location.document.follow({
            let location = Rc::downgrade(&location);
            move |contents| {
                if let Some(location) = location.upgrade() {
                    location.load(&contents.unwrap_or_default());
                }
            }
        });
        location.follow_demand();
        let watches = [
            "/light/night",
            "/appearance/darkMode",
            "/bar/weather/enable",
            "/bar/weather/enableGPS",
        ]
        .map(|pointer| {
            let location = Rc::downgrade(&location);
            watch::config(pointer, move || {
                if let Some(location) = location.upgrade() {
                    location.follow_demand();
                }
            })
        });
        location.watches.replace(watches.into());
        location
    }

    pub fn live_position(&self) -> Option<Position> {
        self.live_position.get()
    }

    fn is_position_pending(&self) -> bool {
        self.cached_position.get().is_none()
            && !self.document.is_loaded()
            && !self.has_load_timed_out.get()
    }

    pub fn start_load_timeout(self: &Rc<Self>) {
        let location = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            glib::timeout_add_local_once(CACHE_LOAD_TIMEOUT, move || {
                if let Some(location) = location.upgrade() {
                    location.give_up_loading();
                }
            });
        });
    }

    fn give_up_loading(&self) {
        let was_pending = self.is_position_pending();
        self.has_load_timed_out.set(true);
        if was_pending {
            self.listeners.notify_with(&LocationUpdate::CacheSettled);
        }
    }

    pub fn subscribe(&self, listener: impl Fn(&LocationUpdate) + 'static) -> Subscription {
        self.listeners.add_with(listener)
    }

    pub fn resolve_dark_span(
        &self,
        mode: ScheduleMode,
        fixed_from_minutes: i32,
        fixed_to_minutes: i32,
    ) -> Option<Span> {
        if mode == ScheduleMode::Sun && self.is_position_pending() {
            return None;
        }
        let daylight = (mode == ScheduleMode::Sun)
            .then(|| self.compute_daylight_today())
            .flatten();
        Some(Span::resolve(
            mode,
            fixed_from_minutes,
            fixed_to_minutes,
            daylight,
        ))
    }

    fn compute_daylight_today(&self) -> Option<Daylight> {
        let position = self.live_position.get().or(self.cached_position.get())?;
        let now = glib::DateTime::now_local().ok()?;
        let date = Date {
            year: now.year(),
            month: now.month() as u32,
            day: now.day_of_month() as u32,
        };
        let utc_offset_minutes = now.utc_offset().as_minutes() as i32;
        Some(sun::compute_daylight(date, utc_offset_minutes, position))
    }

    fn load(&self, contents: &[u8]) {
        let stored_position = parse_position(contents);
        match self.cached_position.get() {
            Some(position) if stored_position != Some(position) => self.save(position),
            Some(_) => {}
            None => self.cached_position.set(stored_position),
        }
        self.listeners.notify_with(&LocationUpdate::CacheSettled);
    }

    fn save(&self, position: Position) {
        self.document.save(serialize_position(position));
    }

    fn follow_demand(self: &Rc<Self>) {
        let Some(system) = self
            .system
            .clone()
            .filter(|_| config::current().needs_position())
        else {
            self.release_client();
            return;
        };
        if self.client.borrow().is_some() {
            return;
        }
        let slot = geoclue::LocationClientSlot::default();
        self.client.replace(Some(slot.clone()));
        geoclue::follow(
            system,
            slot.clone(),
            {
                let location = Rc::downgrade(self);
                let slot = Rc::downgrade(&slot);
                move |latitude_degrees, longitude_degrees| {
                    let Some(location) = location.upgrade() else {
                        return;
                    };
                    if !location.is_current_client(&slot) {
                        return;
                    }
                    let position = Position {
                        latitude_degrees,
                        longitude_degrees,
                    };
                    location.live_position.set(Some(position));
                    if location.cached_position.replace(Some(position)) != Some(position) {
                        location.save(position);
                    }
                    location.listeners.notify_with(&LocationUpdate::Found);
                }
            },
            {
                let location = Rc::downgrade(self);
                let slot = Rc::downgrade(&slot);
                move || {
                    let Some(location) = location.upgrade() else {
                        return;
                    };
                    if !location.is_current_client(&slot) {
                        return;
                    }
                    location.client.take();
                    let had_position = location.live_position.replace(None).is_some();
                    location
                        .listeners
                        .notify_with(&LocationUpdate::Failed { had_position });
                }
            },
        );
    }

    fn is_current_client(&self, slot: &geoclue::WeakLocationClientSlot) -> bool {
        self.client
            .borrow()
            .as_ref()
            .is_some_and(|current| Rc::as_ptr(current) == slot.as_ptr())
    }

    fn release_client(&self) {
        self.live_position.set(None);
        let Some(slot) = self.client.take() else {
            return;
        };
        if let Some(client) = slot.take()
            && let Some(system) = self.system.clone()
        {
            geoclue::release(system, client.client_path);
        }
    }
}

impl Drop for Location {
    fn drop(&mut self) {
        self.release_client();
    }
}

fn pick_valid(preferred_bytes: &[u8], fallback_bytes: &[u8]) -> Vec<u8> {
    parse_position(preferred_bytes)
        .map_or(fallback_bytes, |_| preferred_bytes)
        .to_vec()
}

fn parse_position(bytes: &[u8]) -> Option<Position> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    Some(Position {
        latitude_degrees: value.get("latitude")?.as_f64()?,
        longitude_degrees: value.get("longitude")?.as_f64()?,
    })
}

fn serialize_position(position: Position) -> Vec<u8> {
    let value = json!({
        "latitude": position.latitude_degrees,
        "longitude": position.longitude_degrees,
    });
    value.to_string().into_bytes()
}

#[cfg(test)]
pub fn new_detached() -> Rc<Location> {
    let store = EncryptedStore::new(
        Arc::new(FakeKeySource::new_locked()),
        ScratchFolder::new("location").folders(),
        vec![FILE_GROUP],
        Vec::new(),
    );
    Location::new(&store, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::files::encryption::fakes::run_until;

    const STORED_POSITION: Position = Position {
        latitude_degrees: 52.5,
        longitude_degrees: 13.25,
    };
    const NEW_POSITION: Position = Position {
        latitude_degrees: -33.0,
        longitude_degrees: 151.0,
    };

    #[test]
    fn the_stored_position_returns_after_an_unlock_unless_a_newer_one_is_known() {
        for (newer_position, expected_position) in
            [(None, STORED_POSITION), (Some(NEW_POSITION), NEW_POSITION)]
        {
            let scratch = ScratchFolder::new("position");
            scratch.write(FILE_NAME, &serialize_position(STORED_POSITION));
            let source = Arc::new(FakeKeySource::new_locked());
            let store = EncryptedStore::new(
                source.clone(),
                scratch.folders(),
                vec![FILE_GROUP],
                Vec::new(),
            );
            let context = glib::MainContext::new();
            let location = context
                .with_thread_default(|| {
                    store.start();
                    Location::new(&store, None)
                })
                .unwrap();
            run_until(&context, || store.is_idle());
            assert!(location.is_position_pending());
            assert_eq!(location.compute_daylight_today(), None);
            location.cached_position.set(newer_position);

            source.unlock();
            context.with_thread_default(|| store.refresh()).unwrap();
            run_until(&context, || {
                store.is_idle() && location.document.is_loaded()
            });
            run_until(&context, || store.is_idle());
            assert!(!location.is_position_pending());
            assert_eq!(location.cached_position.get(), Some(expected_position));
            let contents = context
                .with_thread_default(|| context.block_on(store.read(FILE_NAME, u64::MAX)))
                .unwrap();
            assert_eq!(
                parse_position(&contents.unwrap().unwrap()),
                Some(expected_position)
            );
            assert_eq!(scratch.list_files(), ["state/location.json.enc"]);
        }
    }

    #[test]
    fn sun_schedules_wait_for_the_stored_position_until_the_timeout() {
        let location = new_detached();
        let resolve = |mode| location.resolve_dark_span(mode, 1200, 420);
        let fixed_span = Some(Span::Between {
            from_minutes: 1200,
            to_minutes: 420,
        });
        assert_eq!(resolve(ScheduleMode::Sun), None);
        assert_eq!(resolve(ScheduleMode::Times), fixed_span);
        let update_count = Rc::new(Cell::new(0));
        let _subscription = location.subscribe({
            let update_count = update_count.clone();
            move |_| update_count.set(update_count.get() + 1)
        });
        location.give_up_loading();
        assert_eq!(resolve(ScheduleMode::Sun), fixed_span);
        location.give_up_loading();
        assert_eq!(update_count.get(), 1);
    }

    #[test]
    fn a_position_from_the_states_file_replaces_only_a_broken_one() {
        let (stored_bytes, legacy_bytes) = (
            serialize_position(NEW_POSITION),
            serialize_position(STORED_POSITION),
        );
        assert_eq!((IMPORTER.merge)(&stored_bytes, &legacy_bytes), stored_bytes);
        assert_eq!((IMPORTER.merge)(b"{ broken", &legacy_bytes), legacy_bytes);
        assert_eq!(
            (FILE_GROUP.merge.unwrap())(&stored_bytes, b""),
            stored_bytes
        );
        assert_eq!(
            (FILE_GROUP.merge.unwrap())(&legacy_bytes, &stored_bytes),
            stored_bytes
        );
    }

    #[test]
    fn only_the_newest_location_request_counts() {
        let location = new_detached();
        let older_slot = geoclue::LocationClientSlot::default();
        let newer_slot = geoclue::LocationClientSlot::default();
        location.client.replace(Some(newer_slot.clone()));
        assert!(location.is_current_client(&Rc::downgrade(&newer_slot)));
        assert!(!location.is_current_client(&Rc::downgrade(&older_slot)));
        location.release_client();
        assert!(!location.is_current_client(&Rc::downgrade(&newer_slot)));
    }
}
