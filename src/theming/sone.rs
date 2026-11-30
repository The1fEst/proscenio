use gtk4::glib;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::theming::colors;
use crate::theming::material::Scheme;
use crate::theming::material::roles::Role;
use material_colors::color::Argb;
use material_colors::hct::Hct;

const THEME_FILE: &str = "theme.json";
const THEME_VERSION: u32 = 1;
static WRITE_LOCK: Mutex<()> = Mutex::new(());

pub fn config_dir() -> PathBuf {
    glib::user_config_dir().join("sone")
}

pub fn is_installed() -> bool {
    config_dir().is_dir()
}

pub fn apply(source: Argb, scheme_name: &str, is_dark: bool) -> std::io::Result<()> {
    write(&config_dir(), &build_theme(source, scheme_name, is_dark))
}

fn build_theme(source: Argb, scheme_name: &str, is_dark: bool) -> Value {
    let scheme = Scheme::new(scheme_name, Hct::new(source), is_dark);
    json!({
        "version": THEME_VERSION,
        "preset": "custom",
        "custom": {
            "accent": colors::hex(scheme.argb(Role::Primary)),
            "background": colors::hex(scheme.argb(Role::Surface)),
        },
    })
}

fn write(dir: &Path, theme: &Value) -> std::io::Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let mut text = serde_json::to_string_pretty(theme)?;
    text.push('\n');
    let temporary_path = dir.join(format!("{THEME_FILE}.tmp"));
    std::fs::write(&temporary_path, text)?;
    std::fs::rename(&temporary_path, dir.join(THEME_FILE)).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary_path);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: u32 = 0xff4c3d50;

    #[test]
    fn the_theme_takes_primary_as_accent_and_surface_as_background() {
        let source = Argb::from_u32(SOURCE);
        assert_eq!(
            build_theme(source, "scheme-tonal-spot", true),
            json!({
                "version": 1,
                "preset": "custom",
                "custom": { "accent": "#E5B6F2", "background": "#161217" },
            })
        );
        assert_eq!(
            build_theme(source, "scheme-tonal-spot", false),
            json!({
                "version": 1,
                "preset": "custom",
                "custom": { "accent": "#765084", "background": "#FFF7FB" },
            })
        );
    }

    #[test]
    fn writing_replaces_the_file_and_leaves_no_temporary() {
        let dir = make_temp_dir("replace");
        std::fs::write(dir.join(THEME_FILE), "stale").unwrap();
        let theme = build_theme(Argb::from_u32(SOURCE), "scheme-tonal-spot", true);
        write(&dir, &theme).unwrap();
        let contents: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join(THEME_FILE)).unwrap()).unwrap();
        assert_eq!(contents, theme);
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, [THEME_FILE]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writing_creates_nothing_when_the_app_is_not_installed() {
        let dir = make_temp_dir("missing");
        let config = dir.join("sone");
        let theme = build_theme(Argb::from_u32(SOURCE), "scheme-tonal-spot", true);
        write(&config, &theme).unwrap();
        assert!(!config.exists());
        std::fs::create_dir(&config).unwrap();
        write(&config, &theme).unwrap();
        assert!(config.join(THEME_FILE).is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn make_temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("proscenio-sone-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
