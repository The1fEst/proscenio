use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use serde_json::Value;
use std::io;
use std::path::{Path, PathBuf};

use crate::core::{config, i18n};
use crate::panels::background::Backdrop;
use crate::panels::regionselector::ppm;
use crate::platform::greeter::appearance::{self, Appearance, Keyboard, set_setting};
use crate::platform::greeter::passwd::Account;
use crate::platform::greeter::storage::{self, ExportReader};
use crate::platform::hyprland::hypr;
use crate::ui::theme;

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
    for (variable, name) in [("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state")] {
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
        let palette_text = serde_json::to_string(&self.appearance.palette)?;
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

    pub(super) fn create_backdrop(&self, connector: &str, screen: (f64, f64)) -> Backdrop {
        let image = self
            .appearance
            .find_wallpaper(connector)
            .and_then(|wallpaper| Some((wallpaper, self.load_texture(&wallpaper.file)?)));
        let mut backdrop = Backdrop {
            texture: None,
            blur_texture: None,
            path: String::new(),
            size: (0.0, 0.0),
            origin: (0.0, 0.0),
            is_safety_enforced: false,
            is_pending: false,
            clock_random_position: None,
        };
        let Some((wallpaper, texture)) = image else {
            return backdrop;
        };
        let (screen_width, screen_height) = screen;
        let scale =
            (screen_width / wallpaper.width).max(screen_height / wallpaper.height) * wallpaper.zoom;
        let (width, height) = (wallpaper.width * scale, wallpaper.height * scale);
        backdrop.size = (width, height);
        backdrop.origin = (
            ((screen_width - width) / 2.0).round(),
            ((screen_height - height) / 2.0).round(),
        );
        if wallpaper.is_blurred {
            backdrop.blur_texture = Some(texture);
        } else {
            backdrop.texture = Some(texture);
        }
        backdrop
    }

    fn load_texture(&self, file: &str) -> Option<gdk::Texture> {
        let bytes = self
            .reader
            .as_ref()?
            .read(file, storage::IMAGE_LIMIT_BYTES as u64)
            .inspect_err(|error| eprintln!("greeter: no wallpaper: {error}"))
            .ok()?;
        let frame = ppm::parse(bytes)?;
        let sides = 1..=IMAGE_SIDE_LIMIT;
        if !sides.contains(&frame.width) || !sides.contains(&frame.height) {
            return None;
        }
        let texture = gdk::MemoryTexture::new(
            frame.width as i32,
            frame.height as i32,
            gdk::MemoryFormat::R8g8b8,
            &glib::Bytes::from_owned(frame.pixels),
            frame.width * RGB_BYTES,
        );
        Some(texture.upcast())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::greeter::appearance::Wallpaper;
    use crate::platform::greeter::passwd::parse_accounts;
    use crate::platform::greeter::storage::ExportWriter;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn an_exported_wallpaper_covers_the_screen_and_a_broken_one_leaves_it_empty() {
        let root =
            std::env::temp_dir().join(format!("proscenio-greeter-runtime-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let uid = std::fs::metadata("/proc/self").unwrap().uid();
        let account = parse_accounts(&format!("mia:x:{uid}:{uid}::/home/mia:/bin/sh"))
            .pop()
            .unwrap();
        let missing_backdrop =
            UserAppearance::read_from(&root, &account).create_backdrop("DP-1", (100.0, 100.0));
        assert!(missing_backdrop.blur_texture.is_none());

        let wallpaper = |monitor: &str, digit: &str| Wallpaper {
            monitor: monitor.to_owned(),
            file: format!("{}.ppm", digit.repeat(64)),
            width: 200.0,
            height: 100.0,
            zoom: 1.5,
            is_blurred: true,
        };
        let appearance = Appearance {
            wallpapers: vec![wallpaper("DP-1", "a"), wallpaper("DP-2", "b")],
            ..Appearance::default()
        };
        let writer = ExportWriter::open(&root, "mia").unwrap();
        let appearance_text = appearance.to_json();
        let files: [(&str, &[u8]); 3] = [
            (appearance::FILE, appearance_text.as_bytes()),
            (&appearance.wallpapers[0].file, b"P6\n2 1\n255\nabcdef"),
            (&appearance.wallpapers[1].file, b"P6\n20000 9\n255\nabcdef"),
        ];
        for (name, bytes) in files {
            writer.write(name, bytes).unwrap();
        }
        let user_appearance = UserAppearance::read_from(&root, &account);
        let backdrop = user_appearance.create_backdrop("DP-1", (100.0, 100.0));
        assert_eq!(backdrop.size, (300.0, 150.0));
        assert_eq!(backdrop.origin, (-100.0, -25.0));
        let texture = backdrop.blur_texture.unwrap();
        assert_eq!((texture.width(), texture.height()), (2, 1));
        assert!(backdrop.texture.is_none());
        let broken_backdrop = user_appearance.create_backdrop("DP-2", (100.0, 100.0));
        assert!(broken_backdrop.blur_texture.is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
