use gtk4::glib;
use material_colors::color::Rgb;
use material_colors::hct::Hct;
use std::path::PathBuf;

use crate::core::{assets, paths};
use crate::platform::hyprland::hypr;
use crate::theming::material::Scheme;
use crate::theming::material::roles::{ROLES, to_snake_case};

const SOURCE_COLOR_TEMPLATE: &str = "{{colors.source_color.default.hex}}";
const IMAGE_TEMPLATE: &str = "{{image}}";

pub struct RenderContext<'a> {
    source: Rgb,
    dark_scheme: Scheme,
    light_scheme: Scheme,
    is_dark: bool,
    image: &'a str,
}

impl<'a> RenderContext<'a> {
    pub fn new(source: Rgb, scheme_name: &str, is_dark: bool, image: &'a str) -> Self {
        RenderContext {
            source,
            dark_scheme: Scheme::new(scheme_name, Hct::new(source), true),
            light_scheme: Scheme::new(scheme_name, Hct::new(source), false),
            is_dark,
            image,
        }
    }

    fn resolve(&self, placeholder: &str) -> Option<String> {
        if placeholder == "image" {
            return Some(self.image.to_owned());
        }
        let [role_name, mode, format] = placeholder
            .strip_prefix("colors.")?
            .split('.')
            .collect::<Vec<_>>()[..]
        else {
            return None;
        };
        let scheme = match mode {
            "default" if self.is_dark => &self.dark_scheme,
            "default" | "light" => &self.light_scheme,
            "dark" => &self.dark_scheme,
            _ => return None,
        };
        let rgb = if role_name == "source_color" {
            self.source
        } else {
            let &(_, role) = ROLES
                .iter()
                .find(|(name, _)| to_snake_case(name) == role_name)?;
            scheme.rgb(role)
        };
        let digits = format!("{:02x}{:02x}{:02x}", rgb.red, rgb.green, rgb.blue);
        match format {
            "hex" => Some(format!("#{digits}")),
            "hex_stripped" => Some(digits),
            _ => None,
        }
    }

    fn render(&self, template: &str) -> String {
        let mut text = String::with_capacity(template.len());
        let mut rest = template;
        while let Some(start) = rest.find("{{")
            && let Some(length) = rest[start..].find("}}")
        {
            let end = start + length + 2;
            text.push_str(&rest[..start]);
            match self.resolve(rest[start + 2..end - 2].trim()) {
                Some(value) => text.push_str(&value),
                None => text.push_str(&rest[start..end]),
            }
            rest = &rest[end..];
        }
        text.push_str(rest);
        text
    }
}

fn list_outputs() -> [(&'static str, PathBuf); 9] {
    let config = glib::user_config_dir();
    let generated = paths::generated_dir();
    [
        (assets::PALETTE_TEMPLATE, generated.join("colors.json")),
        (SOURCE_COLOR_TEMPLATE, generated.join("color.txt")),
        (IMAGE_TEMPLATE, generated.join("wallpaper/path.txt")),
        (
            assets::HYPRLAND_TEMPLATE,
            config.join("hypr/hyprland/colors.lua"),
        ),
        (
            assets::HYPRLOCK_TEMPLATE,
            config.join("hypr/hyprlock/colors.conf"),
        ),
        (
            assets::HYPRTOOLKIT_TEMPLATE,
            config.join("hypr/hyprtoolkit.conf"),
        ),
        (assets::GTK3_TEMPLATE, config.join("gtk-3.0/gtk.css")),
        (assets::GTK4_TEMPLATE, config.join("gtk-4.0/gtk.css")),
        (
            assets::FUZZEL_TEMPLATE,
            config.join("fuzzel/fuzzel_theme.ini"),
        ),
    ]
}

pub fn render_palette(context: &RenderContext) -> String {
    context.render(assets::PALETTE_TEMPLATE)
}

pub fn write(context: &RenderContext) {
    for (template, path) in list_outputs() {
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let is_new_hyprland_file = template == assets::HYPRLAND_TEMPLATE && !path.exists();
        match std::fs::write(&path, context.render(template)) {
            Ok(()) if is_new_hyprland_file => {
                hypr::request("reload");
            }
            Ok(()) => {}
            Err(error) => eprintln!("{}: {error}", path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_output_renders_the_reference_for_a_fixed_source() {
        let context = RenderContext::new(
            Rgb::from_u32(0x4285f4),
            "scheme-tonal-spot",
            true,
            "/wallpapers/a.jpg",
        );
        let cases = [
            (
                assets::PALETTE_TEMPLATE,
                include_str!("expected/colors.json"),
            ),
            (SOURCE_COLOR_TEMPLATE, "#4285f4"),
            (IMAGE_TEMPLATE, "/wallpapers/a.jpg"),
            (
                assets::HYPRLAND_TEMPLATE,
                include_str!("expected/colors.lua"),
            ),
            (
                assets::HYPRLOCK_TEMPLATE,
                include_str!("expected/hyprlock-colors.conf"),
            ),
            (
                assets::HYPRTOOLKIT_TEMPLATE,
                include_str!("expected/hyprtoolkit.conf"),
            ),
            (assets::GTK3_TEMPLATE, include_str!("expected/gtk-3.css")),
            (assets::GTK4_TEMPLATE, include_str!("expected/gtk-4.css")),
            (
                assets::FUZZEL_TEMPLATE,
                include_str!("expected/fuzzel_theme.ini"),
            ),
        ];
        for (template, expected) in cases {
            assert_eq!(context.render(template), expected);
        }
    }

    #[test]
    fn default_follows_the_mode_and_unknown_placeholders_stay() {
        let template = "{{colors.primary.default.hex}} {{colors.primary.dark.hex}} {{colors.primary.light.hex_stripped}} {{colors.nothing.dark.hex}} {{ image }}";
        let render = |is_dark| {
            RenderContext::new(Rgb::from_u32(0x4285f4), "scheme-tonal-spot", is_dark, "")
                .render(template)
        };
        assert_eq!(
            render(true),
            "#adc6ff #adc6ff 445e91 {{colors.nothing.dark.hex}} "
        );
        assert_eq!(
            render(false),
            "#445e91 #adc6ff 445e91 {{colors.nothing.dark.hex}} "
        );
    }
}
