use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use super::palette::LockPalette;
use super::wallpaper::LockWallpaper;
use crate::core::listeners::Subscription;
use crate::core::{config, i18n, watch};
use crate::panels::background;
use crate::panels::regionselector::ppm;
use crate::panels::regionselector::stitch::Frame;
use crate::platform::greeter::appearance::{
    self, Appearance, CLOCK_ENABLE, KEYBOARD_OPTIONS, Keyboard, MonitorLayout, QUOTE_ENABLE,
    QUOTE_TEXT, Wallpaper, select_settings, set_setting,
};
use crate::platform::greeter::storage::{self, ExportWriter};
use crate::platform::hyprland::hypr::Events;
use crate::platform::hyprland::hyprconfig;
use crate::services::hardware::monitors;
use crate::theming::colors;
use crate::ui::theme::{Theme, find_content_transparency};
use material_colors::color::Rgb;

const EXPORT_DELAY: Duration = Duration::from_secs(3);
const MONITOR_EVENTS: [&str; 3] = ["configreloaded", "monitoradded", "monitorremoved"];
const RGB_BYTES: usize = 3;
const PPM_HEADER_LIMIT_BYTES: usize = 32;

type WeakTexture = glib::WeakRef<gdk::Texture>;

struct BackdropState {
    texture: WeakTexture,
    blur_texture: WeakTexture,
    is_pending: bool,
}

struct ShownWallpaper {
    monitor: String,
    texture: gdk::Texture,
    size: (f64, f64),
    zoom: f64,
    is_blurred: bool,
    exported_file: Option<String>,
}

struct Export {
    settings: Value,
    palette: BTreeMap<String, String>,
    wallpapers: Vec<ShownWallpaper>,
}

pub(super) struct GreeterExporter {
    palette: Rc<LockPalette>,
    wallpaper: Rc<LockWallpaper>,
    timer: RefCell<Option<glib::SourceId>>,
    is_exporting: Cell<bool>,
    backdrop_states: RefCell<HashMap<String, BackdropState>>,
    exported_files: RefCell<Vec<(WeakTexture, String)>>,
    watch: RefCell<Option<watch::Watch>>,
    subscriptions: RefCell<Vec<Subscription>>,
}

impl GreeterExporter {
    pub(super) fn start(
        palette: &Rc<LockPalette>,
        wallpaper: &Rc<LockWallpaper>,
        events: &Events,
    ) -> Option<Rc<Self>> {
        if !Path::new(storage::ROOT).is_dir() {
            return None;
        }
        let exporter = Rc::new(GreeterExporter {
            palette: palette.clone(),
            wallpaper: wallpaper.clone(),
            timer: RefCell::new(None),
            is_exporting: Cell::new(false),
            backdrop_states: RefCell::default(),
            exported_files: RefCell::default(),
            watch: RefCell::new(None),
            subscriptions: RefCell::default(),
        });
        let queue = {
            let exporter = Rc::downgrade(&exporter);
            move || {
                if let Some(exporter) = exporter.upgrade() {
                    exporter.queue();
                }
            }
        };
        exporter
            .watch
            .replace(Some(watch::config("", queue.clone())));
        exporter.subscriptions.replace(vec![
            palette.listeners.add(queue.clone()),
            wallpaper.subscribe(queue.clone()),
            background::subscribe_backdrops({
                let exporter = Rc::downgrade(&exporter);
                move |connector| {
                    if let Some(exporter) = exporter.upgrade()
                        && exporter.has_new_backdrop(connector)
                    {
                        exporter.queue();
                    }
                }
            }),
            events.subscribe(move |event, _| {
                if MONITOR_EVENTS.contains(&event) {
                    queue();
                }
            }),
        ]);
        exporter.queue();
        Some(exporter)
    }

    // Backdrops also report every workspace switch, which moves the wallpaper but keeps its textures.
    fn has_new_backdrop(&self, connector: &str) -> bool {
        let (texture, blur_texture, is_pending) = background::backdrop(connector)
            .map_or((None, None, false), |backdrop| {
                (backdrop.texture, backdrop.blur_texture, backdrop.is_pending)
            });
        let state = BackdropState {
            texture: downgrade_texture(texture.as_ref()),
            blur_texture: downgrade_texture(blur_texture.as_ref()),
            is_pending,
        };
        let previous_state = self
            .backdrop_states
            .borrow_mut()
            .insert(connector.to_owned(), state);
        previous_state.is_none_or(|previous_state| {
            previous_state.texture.upgrade() != texture
                || previous_state.blur_texture.upgrade() != blur_texture
                || previous_state.is_pending != is_pending
        })
    }

    fn queue(self: &Rc<Self>) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        let exporter = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(EXPORT_DELAY, move || {
            if let Some(exporter) = exporter.upgrade() {
                exporter.timer.take();
                exporter.export();
            }
        });
        self.timer.replace(Some(timer));
    }

    fn export(self: &Rc<Self>) {
        if self.is_exporting.get() {
            self.queue();
            return;
        }
        let (Some(root), Some(wallpapers)) = (config::root(), self.read_wallpapers()) else {
            return;
        };
        let export = Export {
            settings: read_settings(root, &self.palette.theme.borrow()),
            palette: read_palette(&self.palette.theme.borrow()),
            wallpapers,
        };
        let user_name = glib::user_name().to_string_lossy().into_owned();
        self.is_exporting.set(true);
        let exporter = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                let (Some(monitors), Some(keyboard)) = (read_layouts(), read_keyboard()) else {
                    return Ok(None);
                };
                write_export(
                    Path::new(storage::ROOT),
                    &user_name,
                    export,
                    monitors,
                    keyboard,
                )
                .map(Some)
            })
            .await;
            let Some(exporter) = exporter.upgrade() else {
                return;
            };
            exporter.is_exporting.set(false);
            match result {
                Ok(Ok(None)) => eprintln!("greeter export: Hyprland did not describe the hardware"),
                Ok(Ok(Some(exported_files))) => {
                    exporter.exported_files.replace(exported_files);
                }
                Ok(Err(error)) => eprintln!("greeter export: {error}"),
                Err(_) => eprintln!("greeter export: the writer panicked"),
            }
        });
    }

    fn read_wallpapers(&self) -> Option<Vec<ShownWallpaper>> {
        let monitors: Vec<gdk::Monitor> = gdk::Display::default()?
            .monitors()
            .iter::<gdk::Monitor>()
            .flatten()
            .collect();
        if self.wallpaper.is_pending()
            || monitors
                .iter()
                .any(|monitor| self.is_wallpaper_pending(&crate::connector(monitor)))
        {
            return None;
        }
        Some(
            monitors
                .iter()
                .filter_map(|monitor| self.read_wallpaper(monitor))
                .collect(),
        )
    }

    fn is_wallpaper_pending(&self, connector: &str) -> bool {
        match self.wallpaper.picture() {
            Some(picture) => picture.is_blurred != background::read_blur_sigma().is_some(),
            None => background::backdrop(connector).is_some_and(|backdrop| backdrop.is_pending),
        }
    }

    fn read_wallpaper(&self, monitor: &gdk::Monitor) -> Option<ShownWallpaper> {
        let connector = crate::connector(monitor);
        let is_blurred = background::read_blur_sigma().is_some();
        let (texture, path, size, zoom) = if let Some(picture) = self.wallpaper.picture() {
            (picture.texture, picture.path, picture.size, 1.0)
        } else {
            let backdrop = background::backdrop(&connector)?;
            let area = monitor.geometry();
            let cover =
                (area.width() as f64 / backdrop.size.0).max(area.height() as f64 / backdrop.size.1);
            let texture = if is_blurred {
                backdrop.blur_texture
            } else {
                backdrop.texture
            };
            (texture?, backdrop.path, backdrop.size, 1.0 / cover)
        };
        if background::has_safety_keyword(&config::current(), &path) {
            return None;
        }
        let exported_file = self
            .exported_files
            .borrow()
            .iter()
            .find(|(exported_texture, _)| exported_texture.upgrade().as_ref() == Some(&texture))
            .map(|(_, file)| file.clone());
        Some(ShownWallpaper {
            monitor: connector,
            texture,
            size,
            zoom,
            is_blurred,
            exported_file,
        })
    }
}

fn downgrade_texture(texture: Option<&gdk::Texture>) -> WeakTexture {
    texture.map_or_else(WeakTexture::new, ObjectExt::downgrade)
}

fn read_settings(root: Value, theme: &Theme) -> Value {
    let transparency = json!({
        "enable": true,
        "automatic": false,
        "backgroundTransparency": theme.background_transparency(),
        "contentTransparency": find_content_transparency(&config::current()),
    });
    compose_settings(root, transparency, &i18n::code())
}

fn compose_settings(mut root: Value, transparency: Value, language_code: &str) -> Value {
    set_setting(&mut root, "/appearance/transparency", transparency);
    set_setting(&mut root, i18n::LANGUAGE, Value::from(language_code));
    let is_quote_shown = root.pointer(QUOTE_ENABLE) == Some(&Value::Bool(true))
        && root.pointer(CLOCK_ENABLE) != Some(&Value::Bool(false));
    if !is_quote_shown {
        set_setting(&mut root, QUOTE_TEXT, Value::Null);
    }
    select_settings(&root)
}

fn read_palette(theme: &Theme) -> BTreeMap<String, String> {
    let to_byte = |channel: f32| (channel * 255.0).round() as u8;
    theme
        .m3
        .roles()
        .into_iter()
        .map(|(role, color)| {
            let rgb = Rgb::new(
                to_byte(color.red()),
                to_byte(color.green()),
                to_byte(color.blue()),
            );
            (role.to_owned(), colors::hex(rgb))
        })
        .collect()
}

fn read_layouts() -> Option<Vec<MonitorLayout>> {
    let layouts: Vec<MonitorLayout> = monitors::read_monitors()?
        .into_iter()
        .filter(|monitor| !monitor.is_disabled && monitor.mirror_of == "none")
        .map(|monitor| MonitorLayout {
            name: monitor.name,
            width: monitor.width,
            height: monitor.height,
            refresh_rate: monitor.refresh_rate,
            x: monitor.x,
            y: monitor.y,
            scale: monitor.scale,
            transform: monitor.transform,
        })
        .collect();
    (!layouts.is_empty()).then_some(layouts)
}

fn read_keyboard() -> Option<Keyboard> {
    let names = KEYBOARD_OPTIONS.map(|(option, _)| format!("input:{option}"));
    let options = hyprconfig::read_options(&names.each_ref().map(String::as_str));
    (options.len() == names.len()).then(|| {
        Keyboard::from_options(|option| {
            let value = options.get(&format!("input:{option}"))?;
            Some(value.as_str()?.to_owned())
        })
    })
}

fn encode_texture(texture: &gdk::Texture) -> io::Result<Vec<u8>> {
    let mut downloader = gdk::TextureDownloader::new(texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8);
    let (bytes, stride) = downloader.download_bytes();
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    let pixels = bytes
        .chunks(stride)
        .take(height)
        .flat_map(|row| &row[..width * RGB_BYTES])
        .copied()
        .collect();
    let mut image = Vec::new();
    let frame = Frame {
        width,
        height,
        pixels,
    };
    ppm::encode(&mut image, &frame)?;
    Ok(image)
}

fn store_texture(writer: &ExportWriter, texture: &gdk::Texture) -> io::Result<Option<String>> {
    let image_bytes = texture.width() as usize * texture.height() as usize * RGB_BYTES;
    if image_bytes + PPM_HEADER_LIMIT_BYTES > storage::IMAGE_LIMIT_BYTES {
        eprintln!("greeter export: the wallpaper is too large");
        return Ok(None);
    }
    let image = encode_texture(texture)?;
    let digest: String = Sha256::digest(&image)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let file = format!("{digest}.ppm");
    if !writer.has(&file) {
        writer.write(&file, &image)?;
    }
    Ok(Some(file))
}

fn write_export(
    root: &Path,
    user_name: &str,
    export: Export,
    monitors: Vec<MonitorLayout>,
    keyboard: Keyboard,
) -> io::Result<Vec<(WeakTexture, String)>> {
    let writer = ExportWriter::open(root, user_name)?;
    let mut exported_files = Vec::new();
    let shown_files: Vec<String> = export
        .wallpapers
        .iter()
        .filter_map(|wallpaper| wallpaper.exported_file.clone())
        .collect();
    let write_result = write_files(&writer, export, monitors, keyboard, &mut exported_files);
    let mut kept_names = vec![appearance::FILE];
    kept_names.extend(shown_files.iter().map(String::as_str));
    kept_names.extend(exported_files.iter().map(|(_, file)| file.as_str()));
    let removal_result = writer.remove_except(&kept_names);
    write_result.and(removal_result)?;
    Ok(exported_files)
}

fn write_files(
    writer: &ExportWriter,
    export: Export,
    monitors: Vec<MonitorLayout>,
    keyboard: Keyboard,
    exported_files: &mut Vec<(WeakTexture, String)>,
) -> io::Result<()> {
    let mut wallpapers = Vec::new();
    for wallpaper in export.wallpapers {
        let stored_file = wallpaper.exported_file.filter(|file| writer.has(file));
        let file = match stored_file {
            Some(file) => Some(file),
            None => store_texture(writer, &wallpaper.texture)?,
        };
        let Some(file) = file else {
            continue;
        };
        exported_files.push((wallpaper.texture.downgrade(), file.clone()));
        wallpapers.push(Wallpaper {
            monitor: wallpaper.monitor,
            file,
            width: wallpaper.size.0,
            height: wallpaper.size.1,
            zoom: wallpaper.zoom,
            is_blurred: wallpaper.is_blurred,
        });
    }
    let appearance = Appearance {
        settings: export.settings,
        palette: export.palette,
        monitors,
        keyboard,
        wallpapers: Some(wallpapers),
    };
    let text = appearance.to_json();
    if writer.read(appearance::FILE).as_deref() != Some(text.as_bytes()) {
        writer.write(appearance::FILE, text.as_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::greeter::storage::ExportReader;
    use std::os::unix::fs::MetadataExt;

    const USER_NAME: &str = "mia";

    fn create_texture(pixels: [u8; 12]) -> gdk::Texture {
        gdk::MemoryTexture::new(
            1,
            3,
            gdk::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from_owned(pixels),
            4,
        )
        .upcast()
    }

    fn create_export(textures: &[(&str, &gdk::Texture)]) -> Export {
        Export {
            settings: json!({ "time": { "format": "hh:mm" } }),
            palette: BTreeMap::from([("primary".to_owned(), "#CBC4CB".to_owned())]),
            wallpapers: textures
                .iter()
                .map(|&(monitor, texture)| ShownWallpaper {
                    monitor: monitor.to_owned(),
                    texture: texture.clone(),
                    size: (1.0, 3.0),
                    zoom: 1.0,
                    is_blurred: true,
                    exported_file: None,
                })
                .collect(),
        }
    }

    #[test]
    fn an_export_is_written_once_and_old_images_go_even_when_it_fails() {
        let root = std::env::temp_dir().join(format!("proscenio-exporter-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let write = |export| {
            write_export(&root, USER_NAME, export, Vec::new(), Keyboard::default()).unwrap()
        };
        let uid = std::fs::metadata(&root).unwrap().uid();
        let opaque_texture = create_texture([1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255]);
        let other_texture = create_texture([9, 9, 9, 255, 9, 9, 9, 255, 9, 9, 9, 255]);

        let textures = [("DP-1", &opaque_texture), ("DP-2", &opaque_texture)];
        let exported_files = write(create_export(&textures));
        let file = exported_files[0].1.clone();
        assert_eq!(exported_files[1].1, file);
        let reader = ExportReader::open(&root, USER_NAME, uid).unwrap();
        let appearance =
            Appearance::parse(&reader.read(appearance::FILE, u64::MAX - 1).unwrap()).unwrap();
        let wallpapers = appearance.wallpapers.unwrap();
        assert_eq!(wallpapers.len(), 2);
        assert_eq!(wallpapers[0].file, file);
        assert_eq!(
            reader.read(&file, 64).unwrap(),
            b"P6\n1 3\n255\n\x01\x02\x03\x04\x05\x06\x07\x08\x09"
        );

        let directory = root.join(USER_NAME);
        let read_inode = |name: &str| std::fs::metadata(directory.join(name)).unwrap().ino();
        let inodes = [read_inode(appearance::FILE), read_inode(&file)];
        write(create_export(&textures));
        assert_eq!([read_inode(appearance::FILE), read_inode(&file)], inodes);

        let exported_files = write(create_export(&[("DP-1", &other_texture)]));
        assert_ne!(exported_files[0].1, file);
        assert!(!directory.join(&file).exists());
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 2);

        std::fs::remove_file(directory.join(appearance::FILE)).unwrap();
        std::fs::create_dir(directory.join(appearance::FILE)).unwrap();
        let withdrawal = create_export(&[]);
        let result = write_export(
            &root,
            USER_NAME,
            withdrawal,
            Vec::new(),
            Keyboard::default(),
        );
        assert!(result.is_err());
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_quote_leaves_the_home_only_while_it_shows() {
        let transparency = json!({ "enable": true, "backgroundTransparency": 0.25 });
        for (is_clock_enabled, is_quote_enabled, text) in [
            (true, true, Some(json!("Be kind"))),
            (true, false, None),
            (false, true, None),
        ] {
            let root = json!({
                "background": { "widgets": { "clock": {
                    "enable": is_clock_enabled,
                    "quote": { "enable": is_quote_enabled, "text": "Be kind" },
                } } },
                "lock": { "wallpaperPath": "/home/mia/private.png" },
            });
            let settings = compose_settings(root, transparency.clone(), "de_DE");
            assert_eq!(settings.pointer("/language/ui"), Some(&json!("de_DE")));
            assert_eq!(
                settings.pointer("/appearance/transparency"),
                Some(&transparency)
            );
            assert_eq!(settings.pointer("/lock"), None);
            assert_eq!(settings.pointer(QUOTE_TEXT).cloned(), text);
        }
    }
}
