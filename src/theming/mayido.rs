use gtk4::glib;
use serde_json::{Map, Value};
use std::path::PathBuf;

use crate::theming::colors;
use crate::theming::material::Scheme;
use crate::theming::material::roles::Role;
use crate::theming::themefile;
use material_colors::color::Rgb;
use material_colors::hct::Hct;

const ROLES: [(&str, Role); 18] = [
    ("primary", Role::Primary),
    ("on_primary", Role::OnPrimary),
    ("primary_container", Role::PrimaryContainer),
    ("on_primary_container", Role::OnPrimaryContainer),
    ("secondary_container", Role::SecondaryContainer),
    ("on_secondary_container", Role::OnSecondaryContainer),
    ("tertiary_container", Role::TertiaryContainer),
    ("on_tertiary_container", Role::OnTertiaryContainer),
    ("error", Role::Error),
    ("on_error", Role::OnError),
    ("error_container", Role::ErrorContainer),
    ("surface_container", Role::SurfaceContainer),
    ("surface_container_high", Role::SurfaceContainerHigh),
    ("surface_container_highest", Role::SurfaceContainerHighest),
    ("on_surface", Role::OnSurface),
    ("on_surface_variant", Role::OnSurfaceVariant),
    ("outline", Role::Outline),
    ("outline_variant", Role::OutlineVariant),
];

pub fn config_dir() -> PathBuf {
    glib::user_config_dir().join("mayido")
}

pub fn apply(source: Rgb, scheme_name: &str, is_dark: bool) -> std::io::Result<()> {
    let dir = config_dir();
    std::fs::create_dir_all(&dir)?;
    themefile::write(&dir, &build_theme(source, scheme_name, is_dark))
}

fn build_theme(source: Rgb, scheme_name: &str, is_dark: bool) -> Value {
    let scheme = Scheme::new(scheme_name, Hct::new(source), is_dark);
    let entries: Map<String, Value> = ROLES
        .iter()
        .map(|(key, role)| {
            let color = colors::hex(scheme.rgb(*role)).to_lowercase();
            ((*key).to_owned(), Value::String(color))
        })
        .collect();
    Value::Object(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writing_creates_a_theme_with_every_color_as_lowercase_hex() {
        let dir = std::env::temp_dir().join(format!("proscenio-mayido-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let theme = build_theme(Rgb::from_u32(0x4c3d50), "scheme-tonal-spot", true);
        themefile::write(&dir, &theme).unwrap();
        let stored_theme: Map<String, Value> = serde_json::from_str(
            &std::fs::read_to_string(dir.join(themefile::THEME_FILE)).unwrap(),
        )
        .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        let keys: Vec<&str> = ROLES.iter().map(|(key, _)| *key).collect();
        assert_eq!(keys.len(), 18);
        assert_eq!(stored_theme.keys().count(), 18);
        for key in keys {
            let color = stored_theme[key].as_str().unwrap();
            assert_eq!(color.len(), 7, "{key}: {color}");
            assert!(color.starts_with('#'), "{key}: {color}");
            assert!(
                color[1..]
                    .chars()
                    .all(|digit| matches!(digit, '0'..='9' | 'a'..='f')),
                "{key}: {color}"
            );
        }
        assert_eq!(stored_theme["primary"], "#e5b6f2");
    }
}
