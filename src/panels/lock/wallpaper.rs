use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

use crate::core::config;
use crate::core::listeners::{Listeners, Subscription};
use crate::core::watch;
use crate::panels::background;
use crate::services::network::net::Net;
use crate::theming::colors;
use material_colors::color::Rgb;

const WALLPAPER_PATH: &str = "/lock/wallpaperPath";
const SOURCE_COLOR_SIDE_PIXELS: u32 = 128;

#[derive(Clone, PartialEq)]
struct Source {
    path: String,
    modified_time: Option<SystemTime>,
    screens: Vec<(i32, i32)>,
    sigma: Option<f64>,
}

#[derive(Clone)]
pub(super) struct Picture {
    pub(super) texture: gdk::Texture,
    pub(super) path: String,
    pub(super) size: (f64, f64),
    pub(super) is_blurred: bool,
    pub(super) source_color: Option<Rgb>,
}

pub(super) struct LockWallpaper {
    source: RefCell<Option<Source>>,
    picture_source: RefCell<Option<Source>>,
    picture: RefCell<Option<Picture>>,
    is_loading: Cell<bool>,
    is_reload_queued: Cell<bool>,
    has_failed: Cell<bool>,
    is_safety_enforced: Cell<bool>,
    net: Option<Net>,
    listeners: Listeners,
    watches: RefCell<Vec<watch::Watch>>,
    net_subscription: RefCell<Option<Subscription>>,
}

impl LockWallpaper {
    pub(super) fn new(net: Option<&Net>) -> Rc<Self> {
        let wallpaper = Rc::new(LockWallpaper {
            source: RefCell::new(None),
            picture_source: RefCell::new(None),
            picture: RefCell::new(None),
            is_loading: Cell::new(false),
            is_reload_queued: Cell::new(false),
            has_failed: Cell::new(false),
            is_safety_enforced: Cell::new(false),
            net: net.cloned(),
            listeners: Listeners::default(),
            watches: RefCell::new(Vec::new()),
            net_subscription: RefCell::new(None),
        });
        for pointer in [WALLPAPER_PATH, "/lock/blur", "/workSafety"] {
            let weak = Rc::downgrade(&wallpaper);
            wallpaper
                .watches
                .borrow_mut()
                .push(watch::config(pointer, move || {
                    if let Some(wallpaper) = weak.upgrade() {
                        wallpaper.reload();
                    }
                }));
        }
        let net_subscription = net.map(|net| {
            net.subscribe({
                let wallpaper = Rc::downgrade(&wallpaper);
                move || {
                    if let Some(wallpaper) = wallpaper.upgrade() {
                        wallpaper.check_safety();
                    }
                }
            })
        });
        wallpaper.net_subscription.replace(net_subscription);
        if let Some(display) = gdk::Display::default() {
            let monitors = display.monitors();
            for monitor in monitors.iter::<gdk::Monitor>().flatten() {
                wallpaper.watch_geometry(&monitor);
            }
            let weak = Rc::downgrade(&wallpaper);
            monitors.connect_items_changed(move |monitors, position, _, added_count| {
                let Some(wallpaper) = weak.upgrade() else {
                    return;
                };
                for index in position..position + added_count {
                    if let Some(monitor) = monitors.item(index).and_downcast::<gdk::Monitor>() {
                        wallpaper.watch_geometry(&monitor);
                    }
                }
                wallpaper.queue_reload();
            });
        }
        wallpaper.reload();
        wallpaper
    }

    pub(super) fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.listeners.add(listener)
    }

    pub(super) fn picture(&self) -> Option<Picture> {
        self.picture.borrow().clone()
    }

    pub(super) fn is_pending(&self) -> bool {
        let has_screens = self
            .source
            .borrow()
            .as_ref()
            .is_some_and(|source| !source.screens.is_empty());
        has_screens && self.picture.borrow().is_none() && !self.has_failed.get()
    }

    fn drop_picture(&self) -> bool {
        self.picture_source.replace(None);
        self.picture.replace(None).is_some()
    }

    pub(super) fn is_safety_enforced(&self) -> bool {
        self.is_safety_enforced.get()
    }

    pub(super) fn reload(self: &Rc<Self>) {
        let Some(source) = read_source() else {
            let had_source = self.source.replace(None).is_some();
            self.drop_picture();
            self.has_failed.set(false);
            self.check_safety();
            if had_source {
                self.listeners.notify();
            }
            return;
        };
        if self.source.borrow().as_ref() != Some(&source) {
            let has_new_path = self
                .picture_source
                .borrow()
                .as_ref()
                .is_some_and(|picture_source| picture_source.path != source.path);
            if has_new_path {
                self.drop_picture();
            }
            self.source.replace(Some(source));
            self.has_failed.set(false);
            self.listeners.notify();
        }
        self.check_safety();
        self.load();
    }

    fn load(self: &Rc<Self>) {
        if self.is_loading.get() || *self.picture_source.borrow() == *self.source.borrow() {
            return;
        }
        let Some(source) = self
            .source
            .borrow()
            .clone()
            .filter(|source| !source.screens.is_empty())
        else {
            return;
        };
        self.is_loading.set(true);
        let wallpaper = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let path = PathBuf::from(&source.path);
            let cover = crate::ui::image::decode_shared_cover(
                path,
                source.screens.clone(),
                source.sigma,
                |pixbuf| colors::find_pixbuf_source_color(pixbuf, SOURCE_COLOR_SIDE_PIXELS),
            )
            .await;
            let Some(wallpaper) = wallpaper.upgrade() else {
                return;
            };
            wallpaper.is_loading.set(false);
            if wallpaper.source.borrow().as_ref() != Some(&source) {
                wallpaper.load();
                return;
            }
            let Some((texture, (width, height), source_color)) = cover else {
                wallpaper.drop_picture();
                wallpaper.has_failed.set(true);
                wallpaper.listeners.notify();
                return;
            };
            wallpaper.has_failed.set(false);
            wallpaper.picture.replace(Some(Picture {
                texture,
                path: source.path.clone(),
                size: (width as f64, height as f64),
                is_blurred: source.sigma.is_some(),
                source_color,
            }));
            wallpaper.picture_source.replace(Some(source));
            wallpaper.listeners.notify();
        });
    }

    fn watch_geometry(self: &Rc<Self>, monitor: &gdk::Monitor) {
        let weak = Rc::downgrade(self);
        monitor.connect_geometry_notify(move |_| {
            if let Some(wallpaper) = weak.upgrade() {
                wallpaper.queue_reload();
            }
        });
    }

    fn queue_reload(self: &Rc<Self>) {
        if self.is_reload_queued.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(wallpaper) = weak.upgrade() {
                wallpaper.is_reload_queued.set(false);
                wallpaper.reload();
            }
        });
    }

    fn check_safety(&self) {
        let is_safety_enforced = self.net.as_ref().is_some_and(|net| {
            self.source.borrow().as_ref().is_some_and(|source| {
                background::is_safety_required(&config::current(), &source.path, &net.name.borrow())
            })
        });
        if self.is_safety_enforced.replace(is_safety_enforced) != is_safety_enforced {
            self.listeners.notify();
        }
    }
}

fn read_source() -> Option<Source> {
    let path = config::value_str(WALLPAPER_PATH)
        .filter(|path| !path.is_empty() && !background::is_video(&path.to_lowercase()))?;
    let modified_time = std::fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .ok();
    let mut screens: Vec<(i32, i32)> = gdk::Display::default()
        .map(|display| {
            display
                .monitors()
                .iter::<gdk::Monitor>()
                .flatten()
                .map(|monitor| {
                    let area = monitor.geometry();
                    (area.width(), area.height())
                })
                .filter(|&(width, height)| width > 0 && height > 0)
                .collect()
        })
        .unwrap_or_default();
    screens.sort_unstable();
    screens.dedup();
    Some(Source {
        path,
        modified_time,
        screens,
        sigma: background::read_blur_sigma(),
    })
}

pub(super) fn compute_cover_bounds(
    (width, height): (f64, f64),
    (screen_width, screen_height): (f64, f64),
) -> (f64, f64, f64, f64) {
    let scale = (screen_width / width).max(screen_height / height);
    let (cover_width, cover_height) = (width * scale, height * scale);
    (
        (screen_width - cover_width) / 2.0,
        (screen_height - cover_height) / 2.0,
        cover_width,
        cover_height,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_wallpaper_covers_each_screen_centered() {
        let cases = [
            (
                (2560.0, 1440.0),
                (2560.0, 1440.0),
                (0.0, 0.0, 2560.0, 1440.0),
            ),
            (
                (2880.0, 1440.0),
                (1920.0, 1080.0),
                (-120.0, 0.0, 2160.0, 1080.0),
            ),
            (
                (1000.0, 2000.0),
                (1000.0, 1000.0),
                (0.0, -500.0, 1000.0, 2000.0),
            ),
        ];
        for (image_size, screen, bounds) in cases {
            assert_eq!(
                compute_cover_bounds(image_size, screen),
                bounds,
                "{image_size:?} {screen:?}"
            );
        }
    }
}
