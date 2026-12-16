use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

use super::clipboardlist::ClipboardList;
use crate::services::files::clipboard::EntryId;

const OVERSCAN_HEIGHT: f64 = 140.0;

pub struct EntryThumbnail {
    pub picture: gtk4::Picture,
    id: EntryId,
    clipboard_list: Rc<ClipboardList>,
    is_wanted: Cell<bool>,
    load_count: Cell<u64>,
}

impl EntryThumbnail {
    pub fn new(clipboard_list: &Rc<ClipboardList>, id: &EntryId) -> Rc<Self> {
        let picture = gtk4::Picture::new();
        picture.set_content_fit(gtk4::ContentFit::Contain);
        picture.set_can_shrink(true);
        Rc::new(EntryThumbnail {
            picture,
            id: id.clone(),
            clipboard_list: clipboard_list.clone(),
            is_wanted: Cell::new(false),
            load_count: Cell::new(0),
        })
    }

    pub fn follow_viewport(self: &Rc<Self>, viewport: &impl IsA<gtk4::Widget>) {
        let is_wanted = self.picture.is_mapped()
            && self.picture.compute_bounds(viewport).is_some_and(|bounds| {
                let top = f64::from(bounds.y());
                let bottom = top + f64::from(bounds.height());
                is_near_viewport(top, bottom, f64::from(viewport.height()))
            });
        if self.is_wanted.replace(is_wanted) == is_wanted {
            return;
        }
        if is_wanted {
            self.load();
        } else {
            self.picture.set_paintable(gdk::Paintable::NONE);
        }
    }

    fn load(self: &Rc<Self>) {
        let load_number = self.load_count.get() + 1;
        self.load_count.set(load_number);
        let thumbnail = Rc::downgrade(self);
        let (clipboard_list, id) = (self.clipboard_list.clone(), self.id.clone());
        glib::spawn_future_local(async move {
            let Some(png) = clipboard_list.read_thumbnail(&id).await else {
                return;
            };
            let result = gio::spawn_blocking(move || {
                gdk::Texture::from_bytes(&glib::Bytes::from_owned(png)).ok()
            })
            .await;
            if let (Some(thumbnail), Ok(Some(texture))) = (thumbnail.upgrade(), result)
                && thumbnail.is_wanted.get()
                && thumbnail.load_count.get() == load_number
            {
                thumbnail.picture.set_paintable(Some(&texture));
            }
        });
    }
}

fn is_near_viewport(top: f64, bottom: f64, viewport_height: f64) -> bool {
    bottom > top && bottom > -OVERSCAN_HEIGHT && top < viewport_height + OVERSCAN_HEIGHT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_rows_on_the_screen_or_just_beyond_it_want_their_thumbnail() {
        assert!(is_near_viewport(0.0, 140.0, 600.0));
        assert!(is_near_viewport(-200.0, -60.0, 600.0));
        assert!(is_near_viewport(700.0, 840.0, 600.0));
        assert!(!is_near_viewport(-400.0, -260.0, 600.0));
        assert!(!is_near_viewport(900.0, 1040.0, 600.0));
        assert!(
            !is_near_viewport(0.0, 0.0, 600.0),
            "a row without a layout waits"
        );
    }
}
