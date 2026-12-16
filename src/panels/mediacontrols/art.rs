use gtk4::gdk_pixbuf::Pixbuf;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::rc::Rc;

use super::card::Card;
use super::{ART_SIDE, ELEVATION, HEIGHT, WIDTH};
use crate::ui::image;
use crate::ui::theme::{self, SharedTheme, mix};

const DOMINANT_PART: f32 = 0.8;
const COVER_LIMIT_BYTES: u64 = 16 * 1024 * 1024;
const ART_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(60);

type ArtWaiter = Box<dyn FnOnce(Option<glib::Bytes>)>;

thread_local! {
    static FETCH_WAITERS: RefCell<HashMap<String, Vec<ArtWaiter>>> = RefCell::default();
}

impl Card {
    pub(super) fn follow_art(self: &Rc<Self>, theme: &SharedTheme, url: &str) {
        let is_known_url = self.art_url.borrow().as_deref() == Some(url);
        if !is_known_url {
            self.art_url.replace(Some(url.to_owned()));
            self.art_retry_time_micros.set(None);
            self.dominant_color.set(None);
            self.look.texture.replace(None);
            self.look.thumbnail.replace(None);
            self.look.blur_cache.replace(None);
            self.fade_art(false);
            if !url.is_empty() {
                self.load_art(theme, url);
            }
        } else if is_retry_due(self.art_retry_time_micros.get(), glib::monotonic_time()) {
            self.art_retry_time_micros.set(None);
            self.load_art(theme, url);
        }
        let theme_ref = theme.borrow();
        let color = match (url.is_empty(), self.dominant_color.get()) {
            (true, _) => theme_ref.m3.secondary_container,
            (false, Some(average)) => mix(
                average,
                theme_ref.colors.col_primary_container,
                DOMINANT_PART,
            ),
            (false, None) => mix(
                theme_ref.colors.col_primary,
                theme_ref.colors.col_primary_container,
                DOMINANT_PART,
            ),
        };
        self.look
            .adapted_colors
            .set(theme_ref.adapt_colors_to(color));
    }

    fn load_art(self: &Rc<Self>, theme: &SharedTheme, url: &str) {
        let card = Rc::downgrade(self);
        let theme = theme.clone();
        let requested_url = url.to_owned();
        let finish = move |bytes: Option<glib::Bytes>| {
            glib::spawn_future_local(async move {
                let is_current = |card: &Rc<Card>| {
                    card.art_url.borrow().as_deref() == Some(requested_url.as_str())
                };
                let current_card = card.upgrade().filter(is_current);
                let Some(scale) = current_card.map(|card| card.art.scale_factor()) else {
                    return;
                };
                let sizes = vec![
                    (
                        (WIDTH - 2 * ELEVATION) * scale,
                        (HEIGHT - 2 * ELEVATION) * scale,
                    ),
                    (ART_SIDE * scale, ART_SIDE * scale),
                ];
                let measure = |pixbuf: &Pixbuf| theme::average(pixbuf.clone());
                let cover = match bytes {
                    Some(bytes) => image::cover_textures(bytes, sizes, measure).await,
                    None => None,
                };
                let Some(card) = card.upgrade().filter(is_current) else {
                    return;
                };
                let Some((textures, dominant_color)) = cover else {
                    card.art_retry_time_micros.set(Some(
                        glib::monotonic_time() + ART_RETRY_DELAY.as_micros() as i64,
                    ));
                    return;
                };
                let mut textures = textures.into_iter();
                card.dominant_color.set(dominant_color);
                card.look.texture.replace(textures.next());
                card.look.thumbnail.replace(textures.next());
                card.follow_art(&theme, &requested_url);
                card.recolor(card.root.is_mapped());
                card.fade_art(true);
            });
        };
        request_cover(url, finish);
    }

    fn fade_art(self: &Rc<Self>, should_show: bool) {
        let target = if should_show { 1.0 } else { 0.0 };
        let mut opacity = self.look.opacity.get();
        if self.root.is_mapped() {
            opacity.retarget(target, glib::monotonic_time());
        } else {
            opacity.jump(target);
        }
        self.look.opacity.set(opacity);
        self.backdrop.queue_draw();
        self.art.queue_draw();
        if self.is_ticking.replace(true) {
            return;
        }
        let card = Rc::downgrade(self);
        self.root.add_tick_callback(move |_, _| {
            let Some(card) = card.upgrade() else {
                return glib::ControlFlow::Break;
            };
            card.backdrop.queue_draw();
            card.art.queue_draw();
            if card.look.opacity.get().is_running(glib::monotonic_time()) {
                return glib::ControlFlow::Continue;
            }
            card.is_ticking.set(false);
            glib::ControlFlow::Break
        });
    }
}

fn is_retry_due(retry_time_micros: Option<i64>, now_micros: i64) -> bool {
    retry_time_micros.is_some_and(|time_micros| now_micros >= time_micros)
}

fn request_cover(url: &str, on_fetched: impl FnOnce(Option<glib::Bytes>) + 'static) {
    let is_first = FETCH_WAITERS.with_borrow_mut(|fetch_waiters| {
        let waiters = fetch_waiters.entry(url.to_owned()).or_default();
        waiters.push(Box::new(on_fetched));
        waiters.len() == 1
    });
    if !is_first {
        return;
    }
    let url = url.to_owned();
    glib::spawn_future_local(async move {
        let cover = fetch(&url, COVER_LIMIT_BYTES).await;
        let waiters = FETCH_WAITERS
            .with_borrow_mut(|fetch_waiters| fetch_waiters.remove(&url))
            .unwrap_or_default();
        for on_fetched in waiters {
            on_fetched(cover.clone());
        }
    });
}

async fn fetch(url: &str, limit_bytes: u64) -> Option<glib::Bytes> {
    if url.starts_with('@') {
        return None;
    }
    let limit_argument = limit_bytes.to_string();
    let arguments = [
        "curl",
        "-4",
        "-fsSL",
        "--max-time",
        "30",
        "--max-filesize",
        &limit_argument,
        "-o",
        "-",
        "--write-out",
        "",
        "--url",
        url,
    ];
    let download = gio::Subprocess::newv(
        &arguments.map(OsStr::new),
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    )
    .ok()?;
    let (output, _) = download.communicate_future(None).await.ok()?;
    output.filter(|_| download.is_successful())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::files::encryption::fakes::{ScratchFolder, run_until};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn a_failed_or_oversized_download_gives_no_cover() {
        let scratch = ScratchFolder::new("fetch");
        let url = format!("file://{}", scratch.path("cover").display());
        let context = glib::MainContext::new();
        assert_eq!(context.block_on(fetch(&url, 5)), None);
        scratch.write("cover", b"cover");
        assert_eq!(
            context.block_on(fetch(&url, 5)).as_deref(),
            Some(&b"cover"[..])
        );
        assert_eq!(context.block_on(fetch(&url, 4)), None);
        scratch.write("list", url.as_bytes());
        let list_url = format!("@{}", scratch.path("list").display());
        assert_eq!(context.block_on(fetch(&list_url, 5)), None);
    }

    #[test]
    fn a_download_of_unknown_length_stops_at_the_limit() {
        let context = glib::MainContext::new();
        for (limit_bytes, expected_length) in [(5, Some(5)), (4, None)] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut connection, _) = listener.accept().unwrap();
                let mut request = [0; 1024];
                assert!(connection.read(&mut request).unwrap() > 0);
                connection
                    .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\ncover")
                    .unwrap();
            });
            let cover = context.block_on(fetch(&url, limit_bytes));
            assert_eq!(cover.map(|bytes| bytes.len()), expected_length);
            server.join().unwrap();
        }
    }

    #[test]
    fn requests_for_the_same_cover_share_a_running_download() {
        let scratch = ScratchFolder::new("shared");
        scratch.write("cover", b"cover");
        let url = format!("file://{}", scratch.path("cover").display());
        let covers: Rc<RefCell<Vec<Option<glib::Bytes>>>> = Rc::default();
        let context = glib::MainContext::new();
        let request = || {
            let covers = covers.clone();
            context
                .with_thread_default(|| {
                    request_cover(&url, move |cover| covers.borrow_mut().push(cover));
                })
                .unwrap();
        };
        request();
        request();
        run_until(&context, || covers.borrow().len() == 2);
        request();
        run_until(&context, || covers.borrow().len() == 3);
        let covers = covers.take();
        let addresses: Vec<*const u8> = covers
            .iter()
            .map(|cover| cover.as_deref().unwrap().as_ptr())
            .collect();
        assert_eq!(addresses[0], addresses[1]);
        assert_ne!(addresses[0], addresses[2]);
        assert!(FETCH_WAITERS.with_borrow(HashMap::is_empty));
    }

    #[test]
    fn missing_art_is_fetched_again_only_once_its_wait_is_over() {
        assert!(!is_retry_due(None, 100));
        assert!(!is_retry_due(Some(200), 100));
        assert!(is_retry_due(Some(200), 200));
        assert!(is_retry_due(Some(200), 300));
    }
}
