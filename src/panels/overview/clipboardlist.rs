use gtk4::gio;
use gtk4::glib;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::core::fuzzy::{self, SearchTarget};
use crate::core::levenshtein;
use crate::core::listeners::{Listeners, Subscription};
use crate::core::process;
use crate::services::files::clipboard::{ClipboardHistory, Entry, EntryId};

const SLOPPY_ENTRY_COUNT: usize = 100;
const PASTE_DELAY: Duration = Duration::from_millis(50);
const PASTE_COMMAND: [&str; 8] = [
    "mayido", "key", "--delay", "1", "29:1", "47:1", "47:0", "29:0",
];

pub struct ListedEntry {
    pub entry: Entry,
    pub label: String,
    pub position: usize,
}

struct LoadedList {
    entries: Vec<Arc<ListedEntry>>,
    search_targets: Vec<SearchTarget>,
}

impl LoadedList {
    fn new(entries: Vec<Entry>) -> Self {
        let entries: Vec<_> = entries
            .into_iter()
            .zip(1..)
            .map(|(entry, position)| {
                Arc::new(ListedEntry {
                    label: entry.label(),
                    entry,
                    position,
                })
            })
            .collect();
        let search_targets = entries
            .iter()
            .map(|entry| fuzzy::prepare(&entry.label))
            .collect();
        LoadedList {
            entries,
            search_targets,
        }
    }

    fn search(&self, query: &str, is_sloppy: bool) -> Vec<Arc<ListedEntry>> {
        if query.trim().is_empty() {
            return self.entries.clone();
        }
        let indices = if is_sloppy {
            let labels = self
                .entries
                .iter()
                .take(SLOPPY_ENTRY_COUNT)
                .map(|entry| entry.label.as_str());
            levenshtein::rank(labels, query, levenshtein::text_match_score)
        } else {
            fuzzy::go(query, &self.search_targets.iter().collect::<Vec<_>>())
        };
        indices
            .into_iter()
            .filter_map(|index| self.entries.get(index).cloned())
            .collect()
    }
}

pub struct ClipboardList {
    history: Option<Rc<ClipboardHistory>>,
    loaded_list: RefCell<Option<LoadedList>>,
    is_loading: Cell<bool>,
    needs_reload: Cell<bool>,
    unload_count: Cell<u64>,
    listeners: Listeners,
    history_subscription: RefCell<Option<Subscription>>,
}

impl ClipboardList {
    pub fn new(history: Option<Rc<ClipboardHistory>>) -> Rc<Self> {
        let list = Rc::new(ClipboardList {
            history,
            loaded_list: RefCell::new(None),
            is_loading: Cell::new(false),
            needs_reload: Cell::new(false),
            unload_count: Cell::new(0),
            listeners: Listeners::default(),
            history_subscription: RefCell::new(None),
        });
        let weak = Rc::downgrade(&list);
        let subscription = list.history.as_ref().map(|history| {
            history.subscribe(move || {
                if let Some(list) = weak.upgrade()
                    && (list.is_loading.get() || list.loaded_list.borrow().is_some())
                {
                    list.load();
                }
            })
        });
        list.history_subscription.replace(subscription);
        list
    }

    pub fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.listeners.add(listener)
    }

    pub fn unload(&self) {
        self.unload_count.set(self.unload_count.get() + 1);
        self.is_loading.set(false);
        self.loaded_list.replace(None);
    }

    pub fn search(self: &Rc<Self>, query: &str, is_sloppy: bool) -> Vec<Arc<ListedEntry>> {
        if let Some(loaded_list) = self.loaded_list.borrow().as_ref() {
            return loaded_list.search(query, is_sloppy);
        }
        if !self.is_loading.get() {
            self.load();
        }
        Vec::new()
    }

    fn load(self: &Rc<Self>) {
        let Some(history) = self.history.clone() else {
            return;
        };
        if self.is_loading.replace(true) {
            self.needs_reload.set(true);
            return;
        }
        let unload_count = self.unload_count.get();
        let list = self.clone();
        glib::spawn_future_local(async move {
            loop {
                list.needs_reload.set(false);
                let entries = history.list().await;
                let result = gio::spawn_blocking(move || LoadedList::new(entries)).await;
                if list.unload_count.get() != unload_count {
                    return;
                }
                let needs_reload = list.needs_reload.get();
                list.is_loading.set(needs_reload);
                let loaded_list = result.unwrap_or_else(|_| LoadedList::new(Vec::new()));
                list.loaded_list.replace(Some(loaded_list));
                list.listeners.notify();
                if !needs_reload || list.unload_count.get() != unload_count {
                    return;
                }
            }
        });
    }

    pub fn find_selected(&self) -> Option<EntryId> {
        self.history.as_ref()?.find_selected()
    }

    pub async fn read_thumbnail(&self, id: &EntryId) -> Option<Vec<u8>> {
        self.history.as_ref()?.read_thumbnail(id).await
    }

    pub fn copy(&self, id: &EntryId) {
        if let Some(history) = self.history.clone() {
            let id = id.clone();
            glib::spawn_future_local(async move { history.copy(&id).await });
        }
    }

    pub fn delete(&self, id: &EntryId) {
        if let Some(history) = self.history.clone() {
            let id = id.clone();
            glib::spawn_future_local(async move { history.delete(&id).await });
        }
    }

    pub fn clear(&self) {
        if let Some(history) = self.history.clone() {
            glib::spawn_future_local(async move { history.clear().await });
        }
    }

    pub fn superpaste(&self, count: usize, is_image_only: bool) {
        let Some(history) = self.history.clone() else {
            return;
        };
        glib::spawn_future_local(async move {
            for id in choose_entry_ids(history.list().await, count, is_image_only) {
                if !history.copy(&id).await {
                    return;
                }
                glib::timeout_future(PASTE_DELAY).await;
                if process::finish(process::quiet(&PASTE_COMMAND)).await != Some(true) {
                    return;
                }
                glib::timeout_future(PASTE_DELAY).await;
            }
        });
    }
}

fn choose_entry_ids(entries: Vec<Entry>, count: usize, is_image_only: bool) -> Vec<EntryId> {
    let mut ids: Vec<EntryId> = entries
        .into_iter()
        .filter(|entry| !is_image_only || entry.is_image())
        .take(count)
        .map(|entry| entry.id)
        .collect();
    ids.reverse();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::files::clipboard::fakes::Fixture;
    use crate::services::files::encryption::fakes::FakeKeySource;

    fn build_entry(preview: &str, image_size: Option<(u32, u32)>) -> Entry {
        let mime_type = if image_size.is_some() {
            "image/png"
        } else {
            "text/plain"
        };
        Entry {
            id: EntryId::generate().unwrap(),
            time_ms: 0,
            mime_types: vec![mime_type.to_owned()],
            size_bytes: 1,
            preview: preview.to_owned(),
            image_size,
            has_thumbnail: image_size.is_some(),
            digest: [0; 32],
        }
    }

    fn search(fixture: &Fixture, list: &Rc<ClipboardList>, query: &str) -> Vec<String> {
        fixture.run(async {
            let entries = list.search(query, false);
            entries.iter().map(|entry| entry.label.clone()).collect()
        })
    }

    #[test]
    fn the_history_is_loaded_for_a_search_and_released_with_it() {
        let fixture = Fixture::new(FakeKeySource::new_unlocked());
        fixture.wait_until_open();
        fixture.copy_text("first");
        let list = ClipboardList::new(Some(fixture.history.clone()));
        let is_loaded = || list.loaded_list.borrow().is_some();

        fixture.copy_text("second");
        assert!(!is_loaded() && !list.is_loading.get());

        assert!(search(&fixture, &list, "").is_empty());
        fixture.run_until(is_loaded);
        assert_eq!(search(&fixture, &list, ""), ["second", "first"]);
        assert_eq!(search(&fixture, &list, "fir"), ["first"]);

        fixture.copy_text("third");
        let count_entries = || {
            let loaded_list = list.loaded_list.borrow();
            loaded_list.as_ref().map_or(0, |list| list.entries.len())
        };
        fixture.run_until(|| count_entries() == 3 && !list.is_loading.get());
        assert_eq!(search(&fixture, &list, ""), ["third", "second", "first"]);

        list.unload();
        assert!(!is_loaded());
        fixture
            .context
            .with_thread_default(|| {
                list.search("", false);
                assert!(list.is_loading.get());
                list.unload();
            })
            .unwrap();
        fixture.run_until(|| Rc::strong_count(&list) == 1);
        assert!(!is_loaded(), "a list that arrives late is dropped");
    }

    #[test]
    fn images_are_found_by_format_and_size_and_keep_their_position() {
        let entries = vec![
            build_entry("640 apples", None),
            build_entry("", Some((640, 480))),
            build_entry("", Some((1920, 1080))),
        ];
        let list = LoadedList::new(entries);
        for is_sloppy in [false, true] {
            let found_entries = list.search("png 1920x1080", is_sloppy);
            assert_eq!(found_entries[0].label, "png 1920x1080");
            assert_eq!(found_entries[0].position, 3);
        }
        assert_eq!(list.search(" ", false).len(), 3);
    }

    #[test]
    fn superpaste_takes_the_newest_entries_and_pastes_the_oldest_first() {
        let entries = vec![
            build_entry("newest", None),
            build_entry("", Some((1, 1))),
            build_entry("older", None),
            build_entry("", Some((2, 2))),
        ];
        let ids: Vec<EntryId> = entries.iter().map(|entry| entry.id.clone()).collect();
        let choose = |count, is_image_only| choose_entry_ids(entries.clone(), count, is_image_only);
        assert_eq!(choose(2, false), [ids[1].clone(), ids[0].clone()]);
        assert_eq!(choose(2, true), [ids[3].clone(), ids[1].clone()]);
        assert_eq!(choose(9, false).len(), 4);
    }
}
