use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use serde_json::Value;
use std::io;
use std::path::{Path, PathBuf};

use crate::core::{assets, config, gsettings, i18n};
use crate::panels::background::Backdrop;
use crate::panels::regionselector::ppm;
use crate::platform::greeter::appearance::{self, Appearance, Keyboard, set_setting};
use crate::platform::greeter::passwd::Account;
use crate::platform::greeter::storage::{self, ExportReader};
use crate::platform::hyprland::hypr;
use crate::theming::switchwall;
use crate::theming::templates::{self, RenderContext};
use crate::ui::theme;
use material_colors::color::Rgb;

const DIRECTORY: &str = "proscenio-greeter";
const HYPRLAND_FILE: &str = "hyprland.lua";
const CONSOLE_PATH: &str = "/etc/vconsole.conf";
const IMAGE_SIDE_LIMIT: usize = 16384;
const RGB_BYTES: usize = 3;

fn find_runtime_directory() -> io::Result<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(|runtime| Path::new(&runtime).join(DIRECTORY))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "XDG_RUNTIME_DIR is not set"))
}

pub(super) fn isolate_settings() -> io::Result<()> {
    let root = find_runtime_directory()?;
    for (variable, name) in [
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_STATE_HOME", "state"),
    ] {
        let path = root.join(name);
        std::fs::create_dir_all(&path)?;
        unsafe { std::env::set_var(variable, path) };
    }
    crate::core::paths::prepare();
    Ok(())
}

pub(super) struct UserAppearance {
    reader: Option<ExportReader>,
    appearance: Appearance,
}

impl UserAppearance {
    pub(super) fn read(account: &Account) -> Self {
        Self::read_from(Path::new(storage::ROOT), account)
    }

    fn read_from(root: &Path, account: &Account) -> Self {
        let export = ExportReader::open(root, &account.name, account.uid).and_then(|reader| {
            let bytes = reader.read(appearance::FILE, appearance::SIZE_LIMIT_BYTES)?;
            let appearance = Appearance::parse(&bytes).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "the appearance is not JSON")
            })?;
            Ok((reader, appearance))
        });
        match export {
            Ok((reader, appearance)) => UserAppearance {
                reader: Some(reader),
                appearance,
            },
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    eprintln!("greeter: default appearance for {}: {error}", account.name);
                }
                UserAppearance {
                    reader: None,
                    appearance: Appearance::default(),
                }
            }
        }
    }

    pub(super) fn apply(&self) -> io::Result<()> {
        let mut settings = self.appearance.settings.clone();
        set_setting(&mut settings, "/lock/showLockedText", Value::Bool(false));
        config::replace_root(&settings);
        i18n::reload();
        let palette_text = if self.appearance.palette.is_empty() {
            render_default_palette(gsettings::prefers_dark())
        } else {
            serde_json::to_string(&self.appearance.palette)?
        };
        std::fs::write(theme::palette_path(), palette_text)?;

        let mut hyprland_lua = self.appearance.to_hyprland_lua();
        if !self.appearance.keyboard.has_layout() {
            let console_text = std::fs::read_to_string(CONSOLE_PATH).unwrap_or_default();
            hyprland_lua += &Keyboard::parse_console(&console_text).to_lua();
        }
        let hyprland_path = Path::new(storage::STATE_ROOT).join(HYPRLAND_FILE);
        let previous_lua = std::fs::read_to_string(&hyprland_path).unwrap_or_default();
        if hyprland_lua != previous_lua {
            std::fs::write(hyprland_path, hyprland_lua)?;
            hypr::request("reload");
        }
        Ok(())
    }

    pub(super) fn create_backdrop(&self, connector: &str, screen: (f64, f64)) -> Option<Backdrop> {
        let wallpapers = self.appearance.wallpapers.as_ref()?;
        let Some(wallpaper) = appearance::find_wallpaper(wallpapers, connector) else {
            return Some(create_centered_backdrop(screen, screen));
        };
        let texture = load_texture(self.reader.as_ref()?, &wallpaper.file)?;
        let (screen_width, screen_height) = screen;
        let scale =
            (screen_width / wallpaper.width).max(screen_height / wallpaper.height) * wallpaper.zoom;
        let (width, height) = (wallpaper.width * scale, wallpaper.height * scale);
        let mut backdrop = create_centered_backdrop((width, height), screen);
        set_texture(&mut backdrop, texture, wallpaper.is_blurred);
        Some(backdrop)
    }
}

fn render_default_palette(is_dark: bool) -> String {
    templates::render_palette(&RenderContext::new(
        Rgb::from_u32(assets::DEFAULT_WALLPAPER_SOURCE_COLOR),
        switchwall::DEFAULT_SCHEME,
        is_dark,
        "",
    ))
}

pub(super) fn create_centered_backdrop(
    (width, height): (f64, f64),
    (screen_width, screen_height): (f64, f64),
) -> Backdrop {
    Backdrop {
        texture: None,
        blur_texture: None,
        path: String::new(),
        size: (width, height),
        origin: (
            ((screen_width - width) / 2.0).round(),
            ((screen_height - height) / 2.0).round(),
        ),
        is_safety_enforced: false,
        is_pending: false,
        clock_random_position: None,
    }
}

pub(super) fn set_texture(backdrop: &mut Backdrop, texture: gdk::Texture, is_blurred: bool) {
    if is_blurred {
        backdrop.blur_texture = Some(texture);
    } else {
        backdrop.texture = Some(texture);
    }
}

fn load_texture(reader: &ExportReader, file: &str) -> Option<gdk::Texture> {
    let bytes = reader
        .read(file, storage::IMAGE_LIMIT_BYTES as u64)
        .inspect_err(|error| eprintln!("greeter: no wallpaper: {error}"))
        .ok()?;
    let sides = 1..=IMAGE_SIDE_LIMIT;
    let Some(frame) = ppm::parse(bytes)
        .filter(|frame| sides.contains(&frame.width) && sides.contains(&frame.height))
    else {
        eprintln!("greeter: no wallpaper: {file} is broken");
        return None;
    };
    let texture = gdk::MemoryTexture::new(
        frame.width as i32,
        frame.height as i32,
        gdk::MemoryFormat::R8g8b8,
        &glib::Bytes::from_owned(frame.pixels),
        frame.width * RGB_BYTES,
    );
    Some(texture.upcast())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::greeter::appearance::Wallpaper;
    use crate::platform::greeter::passwd::parse_accounts;
    use crate::platform::greeter::storage::ExportWriter;
    use crate::theming::colors;
    use std::collections::BTreeMap;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn the_default_palette_has_every_color_of_the_shell_in_the_wanted_mode() {
        for is_dark in [true, false] {
            let palette: BTreeMap<String, String> =
                serde_json::from_str(&render_default_palette(is_dark)).unwrap();
            assert!(
                palette
                    .values()
                    .all(|color| colors::parse_hex(color).is_some())
            );
            let background = colors::parse_hex(&palette["background"]).unwrap();
            assert_eq!(background.green < 128, is_dark);
        }
    }

    #[test]
    fn only_a_missing_or_broken_export_gives_no_backdrop() {
        let root =
            std::env::temp_dir().join(format!("proscenio-greeter-runtime-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let uid = std::fs::metadata("/proc/self").unwrap().uid();
        let account = parse_accounts(&format!("mia:x:{uid}:{uid}::/home/mia:/bin/sh"))
            .pop()
            .unwrap();
        let create_backdrop = |connector: &str| {
            UserAppearance::read_from(&root, &account).create_backdrop(connector, (100.0, 100.0))
        };
        assert!(create_backdrop("DP-1").is_none());

        let wallpaper = |monitor: &str, digit: &str| Wallpaper {
            monitor: monitor.to_owned(),
            file: format!("{}.ppm", digit.repeat(64)),
            width: 200.0,
            height: 100.0,
            zoom: 1.5,
            is_blurred: true,
        };
        let wallpapers = [wallpaper("DP-1", "a"), wallpaper("DP-2", "b")];
        let appearance = Appearance {
            wallpapers: Some(wallpapers.to_vec()),
            ..Appearance::default()
        };
        let writer = ExportWriter::open(&root, "mia").unwrap();
        writer.write(appearance::FILE, b"{").unwrap();
        assert!(create_backdrop("DP-1").is_none());
        let appearance_text = appearance.to_json();
        let files: [(&str, &[u8]); 3] = [
            (appearance::FILE, appearance_text.as_bytes()),
            (&wallpapers[0].file, b"P6\n2 1\n255\nabcdef"),
            (&wallpapers[1].file, b"P6\n20000 9\n255\nabcdef"),
        ];
        for (name, bytes) in files {
            writer.write(name, bytes).unwrap();
        }
        let backdrop = create_backdrop("DP-1").unwrap();
        assert_eq!(backdrop.size, (300.0, 150.0));
        assert_eq!(backdrop.origin, (-100.0, -25.0));
        let texture = backdrop.blur_texture.unwrap();
        assert_eq!((texture.width(), texture.height()), (2, 1));
        assert!(backdrop.texture.is_none());
        assert!(create_backdrop("DP-2").is_none());

        let plain_appearance = Appearance {
            wallpapers: Some(Vec::new()),
            ..Appearance::default()
        };
        let plain_text = plain_appearance.to_json();
        writer
            .write(appearance::FILE, plain_text.as_bytes())
            .unwrap();
        let plain_backdrop = create_backdrop("DP-1").unwrap();
        assert!(plain_backdrop.texture.is_none() && plain_backdrop.blur_texture.is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
