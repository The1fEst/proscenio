use gtk4::gdk;
use gtk4::glib;
use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;
use std::task::{Poll, Waker};

use super::runtime::{create_centered_backdrop, set_texture};
use crate::core::{assets, config};
use crate::panels::background::{self, Backdrop};
use crate::ui::image;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct TextureKey {
    size: (i32, i32),
    blur_sigma: Option<f64>,
}

#[derive(Default)]
pub(super) struct DefaultWallpaper {
    textures: RefCell<Vec<(TextureKey, gdk::Texture)>>,
    pending_keys: RefCell<Vec<TextureKey>>,
    wakers: RefCell<Vec<Waker>>,
}

impl DefaultWallpaper {
    pub(super) fn create_backdrop(&self, screen: (f64, f64)) -> Backdrop {
        let key = create_key(screen);
        let mut backdrop = create_centered_backdrop((key.size.0 as f64, key.size.1 as f64), screen);
        if let Some(texture) = self.find_texture(key) {
            set_texture(&mut backdrop, texture, key.blur_sigma.is_some());
        }
        backdrop
    }

    pub(super) fn load(self: &Rc<Self>, screen: (f64, f64)) -> TextureKey {
        let key = create_key(screen);
        self.start_load(key, load_texture(key));
        key
    }

    pub(super) async fn wait_for_loads(&self, keys: &[TextureKey]) {
        std::future::poll_fn(|context| {
            let is_pending = self
                .pending_keys
                .borrow()
                .iter()
                .any(|key| keys.contains(key));
            if !is_pending {
                return Poll::Ready(());
            }
            self.wakers.borrow_mut().push(context.waker().clone());
            Poll::Pending
        })
        .await;
    }

    fn find_texture(&self, key: TextureKey) -> Option<gdk::Texture> {
        self.textures
            .borrow()
            .iter()
            .find(|(texture_key, _)| *texture_key == key)
            .map(|(_, texture)| texture.clone())
    }

    fn start_load(
        self: &Rc<Self>,
        key: TextureKey,
        load: impl Future<Output = Option<gdk::Texture>> + 'static,
    ) {
        if self.find_texture(key).is_some() || self.pending_keys.borrow().contains(&key) {
            return;
        }
        self.pending_keys.borrow_mut().push(key);
        let wallpaper = self.clone();
        glib::spawn_future_local(async move {
            match load.await {
                Some(texture) => wallpaper.textures.borrow_mut().push((key, texture)),
                None => eprintln!("greeter: the default wallpaper did not load"),
            }
            wallpaper
                .pending_keys
                .borrow_mut()
                .retain(|pending_key| *pending_key != key);
            for waker in wallpaper.wakers.take() {
                waker.wake();
            }
        });
    }
}

fn create_key(screen: (f64, f64)) -> TextureKey {
    TextureKey {
        size: background::compute_image_size(
            assets::DEFAULT_WALLPAPER_SIZE,
            screen,
            config::current().workspace_zoom,
        ),
        blur_sigma: background::read_blur_sigma(),
    }
}

async fn load_texture(key: TextureKey) -> Option<gdk::Texture> {
    let path = assets::default_wallpaper()?;
    match key.blur_sigma {
        Some(sigma) => image::blurred_texture(path, key.size, sigma).await,
        None => image::texture(path, key.size).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4::prelude::*;
    use std::time::Duration;

    fn create_texture() -> gdk::Texture {
        let pixel = glib::Bytes::from_static(&[1, 2, 3]);
        gdk::MemoryTexture::new(1, 1, gdk::MemoryFormat::R8g8b8, &pixel, 3).upcast()
    }

    #[test]
    fn a_load_serves_every_waiter_once_and_a_failed_one_can_be_repeated() {
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let wallpaper = Rc::new(DefaultWallpaper::default());
                let key = TextureKey {
                    size: (2, 1),
                    blur_sigma: Some(3.0),
                };
                let other_key = TextureKey {
                    blur_sigma: None,
                    ..key
                };
                wallpaper.start_load(other_key, std::future::pending());

                wallpaper.start_load(key, async { None });
                context.block_on(wallpaper.wait_for_loads(&[key]));
                assert!(wallpaper.find_texture(key).is_none());

                let texture = create_texture();
                let loaded_texture = texture.clone();
                wallpaper.start_load(key, async {
                    glib::timeout_future_with_priority(glib::Priority::LOW, Duration::ZERO).await;
                    Some(loaded_texture)
                });
                wallpaper.start_load(key, async { panic!("the load is already running") });
                let waiters = [(); 2].map(|()| {
                    let wallpaper = wallpaper.clone();
                    context.spawn_local(async move { wallpaper.wait_for_loads(&[key]).await })
                });
                for waiter in waiters {
                    context.block_on(waiter).unwrap();
                }
                assert_eq!(wallpaper.find_texture(key), Some(texture));
                assert!(wallpaper.find_texture(other_key).is_none());
            })
            .unwrap();
    }
}
