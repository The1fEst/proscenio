use gtk4::glib;
use std::cell::{Cell, RefCell};
use std::io;
use std::rc::Rc;

use super::{EncryptedStore, Protection};
use crate::core::listeners::Subscription;

const MAX_BYTES: u64 = 16 * 1024 * 1024;

pub struct Document {
    store: Rc<EncryptedStore>,
    name: &'static str,
    followed_opening_count: Cell<u64>,
    is_loaded: Cell<bool>,
    subscription: RefCell<Option<Subscription>>,
}

impl Document {
    pub fn new(store: &Rc<EncryptedStore>, name: &'static str) -> Rc<Self> {
        Rc::new(Document {
            store: store.clone(),
            name,
            followed_opening_count: Cell::new(0),
            is_loaded: Cell::new(false),
            subscription: RefCell::new(None),
        })
    }

    #[cfg(test)]
    pub fn is_loaded(&self) -> bool {
        self.is_loaded.get()
    }

    pub fn follow(self: &Rc<Self>, on_loaded: impl Fn(Option<Vec<u8>>) + 'static) {
        let on_loaded: Rc<dyn Fn(Option<Vec<u8>>)> = Rc::new(on_loaded);
        let document = Rc::downgrade(self);
        let update = move || {
            if let Some(document) = document.upgrade() {
                document.update(&on_loaded);
            }
        };
        update();
        self.subscription
            .replace(Some(self.store.subscribe(update)));
    }

    pub fn save(&self, bytes: Vec<u8>) {
        if self.is_loaded.get() {
            self.store.write(self.name, bytes);
        }
    }

    fn update(self: &Rc<Self>, on_loaded: &Rc<dyn Fn(Option<Vec<u8>>)>) {
        if self.store.protection() == Protection::Waiting {
            self.is_loaded.set(false);
            return;
        }
        let opening_count = self.store.opening_count();
        if self.followed_opening_count.replace(opening_count) == opening_count {
            return;
        }
        let (document, on_loaded) = (self.clone(), on_loaded.clone());
        glib::spawn_future_local(async move {
            let contents = document.store.read(document.name, MAX_BYTES).await;
            if document.followed_opening_count.get() != opening_count
                || document.store.protection() == Protection::Waiting
            {
                return;
            }
            let contents = match contents {
                Err(error) if error.kind() == io::ErrorKind::InvalidData => None,
                Err(error) => {
                    eprintln!("{}: {error}", document.name);
                    document.followed_opening_count.set(0);
                    document.store.has_failed_read.set(true);
                    return;
                }
                Ok(contents) => contents,
            };
            document.is_loaded.set(true);
            on_loaded(contents);
        });
    }
}
