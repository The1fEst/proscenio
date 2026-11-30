use gtk4::gdk;
use material_colors::color::Argb;
use material_colors::hct::Hct;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::wallpaper::LockWallpaper;
use crate::core::config;
use crate::core::listeners::{Listeners, Subscription};
use crate::core::watch;
use crate::theming::material::Scheme;
use crate::theming::material::roles::ROLES;
use crate::theming::switchwall;
use crate::ui::theme::{self, SharedTheme, Theme};

const ACCENT_COLOR: &str = "/appearance/palette/accentColor";
const SHELL_THEMING: &str = "/appearance/wallpaperTheming/enableAppsAndShell";

#[derive(Clone, PartialEq)]
struct SchemeInput {
    source: Argb,
    scheme_name: String,
    is_dark: bool,
}

pub(super) struct LockPalette {
    pub(super) theme: SharedTheme,
    global_theme: SharedTheme,
    wallpaper: Rc<LockWallpaper>,
    provider: gtk4::CssProvider,
    picture_source: Cell<Option<Argb>>,
    scheme_input: RefCell<Option<SchemeInput>>,
    m3_colors: RefCell<Vec<(String, gdk::RGBA)>>,
    variables: RefCell<String>,
    provider_css: RefCell<String>,
    pub(super) listeners: Listeners,
    subscriptions: RefCell<Vec<Subscription>>,
    watches: RefCell<Vec<watch::Watch>>,
}

impl LockPalette {
    pub(super) fn new(global_theme: &SharedTheme, wallpaper: &Rc<LockWallpaper>) -> Rc<Self> {
        let provider = gtk4::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_USER + 2,
            );
        }
        let palette = Rc::new(LockPalette {
            theme: Rc::new(RefCell::new(global_theme.borrow().clone())),
            global_theme: global_theme.clone(),
            wallpaper: wallpaper.clone(),
            provider,
            picture_source: Cell::new(None),
            scheme_input: RefCell::new(None),
            m3_colors: RefCell::new(Vec::new()),
            variables: RefCell::new(String::new()),
            provider_css: RefCell::new(String::new()),
            listeners: Listeners::default(),
            subscriptions: RefCell::new(Vec::new()),
            watches: RefCell::new(Vec::new()),
        });
        let refresh = {
            let palette = Rc::downgrade(&palette);
            move || {
                if let Some(palette) = palette.upgrade() {
                    palette.refresh();
                }
            }
        };
        palette.subscriptions.replace(vec![
            wallpaper.subscribe(refresh.clone()),
            theme::subscribe_reloads(refresh.clone()),
        ]);
        palette.watches.replace(
            [ACCENT_COLOR, SHELL_THEMING]
                .map(|pointer| watch::config(pointer, refresh.clone()))
                .into(),
        );
        palette.refresh();
        palette
    }

    fn refresh(&self) {
        let picture_source = if self.wallpaper.is_pending() {
            self.picture_source.get()
        } else {
            self.wallpaper
                .picture()
                .and_then(|picture| picture.source_color)
        };
        self.picture_source.set(picture_source);
        let picture_source = picture_source.filter(|_| !self.wallpaper.is_safety_enforced());
        let accent = config::value_str(ACCENT_COLOR);
        let source = choose_source(
            accent.as_deref(),
            switchwall::is_shell_themed(),
            picture_source,
        );
        let global_theme = self.global_theme.borrow().clone();
        let Some(source) = source else {
            self.scheme_input.replace(None);
            self.apply(global_theme, String::new());
            return;
        };
        let scheme_input = SchemeInput {
            source,
            scheme_name: switchwall::read_scheme_name(),
            is_dark: global_theme.m3.is_dark_mode,
        };
        if self.scheme_input.borrow().as_ref() != Some(&scheme_input) {
            self.m3_colors.replace(compute_m3_colors(
                scheme_input.source,
                &scheme_input.scheme_name,
                scheme_input.is_dark,
            ));
            self.scheme_input.replace(Some(scheme_input));
        }
        let mut m3 = global_theme.m3.clone();
        for (key, color) in self.m3_colors.borrow().iter() {
            m3.set(key, *color);
        }
        let lock_theme = global_theme.with_m3(m3, &config::current());
        let provider_css = format!(
            "window.lock-surface, window.lock-surface popover {{\n{}}}\n",
            lock_theme.css_variables()
        );
        self.apply(lock_theme, provider_css);
    }

    fn apply(&self, lock_theme: Theme, provider_css: String) {
        let variables = lock_theme.css_variables();
        self.theme.replace(lock_theme);
        let has_new_variables = *self.variables.borrow() != variables;
        let has_new_provider_css = *self.provider_css.borrow() != provider_css;
        if !has_new_variables && !has_new_provider_css {
            return;
        }
        if has_new_provider_css {
            self.provider.load_from_string(&provider_css);
            self.provider_css.replace(provider_css);
        }
        self.variables.replace(variables);
        self.listeners.notify();
    }
}

fn choose_source(
    accent: Option<&str>,
    is_shell_themed: bool,
    picture_source: Option<Argb>,
) -> Option<Argb> {
    let has_accent = accent.is_some_and(switchwall::is_hex);
    if has_accent || !is_shell_themed {
        return None;
    }
    picture_source
}

fn compute_m3_colors(source: Argb, scheme_name: &str, is_dark: bool) -> Vec<(String, gdk::RGBA)> {
    let scheme = Scheme::new(scheme_name, Hct::new(source), is_dark);
    ROLES
        .iter()
        .map(|&(name, role)| {
            let argb = scheme.argb(role);
            let channel = |value: u8| value as f32 / 255.0;
            let color = gdk::RGBA::new(
                channel(argb.red),
                channel(argb.green),
                channel(argb.blue),
                channel(argb.alpha),
            );
            (to_snake_case(name), color)
        })
        .collect()
}

fn to_snake_case(name: &str) -> String {
    let mut snake_name = String::with_capacity(name.len() + 4);
    for character in name.chars() {
        if character.is_ascii_uppercase() {
            snake_name.push('_');
            snake_name.push(character.to_ascii_lowercase());
        } else {
            snake_name.push(character);
        }
    }
    snake_name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explicit_accent_or_unthemed_shell_keeps_the_desktop_palette() {
        let source = Some(Argb::new(255, 120, 40, 160));
        let cases = [
            (None, true, source, source),
            (Some(""), true, source, source),
            (Some("not a color"), true, source, source),
            (Some("#3366ff"), true, source, None),
            (Some("3366FF"), true, source, None),
            (None, false, source, None),
            (None, true, None, None),
        ];
        for (accent, is_shell_themed, picture_source, chosen_source) in cases {
            assert_eq!(
                choose_source(accent, is_shell_themed, picture_source),
                chosen_source,
                "{accent:?} {is_shell_themed}"
            );
        }
    }

    #[test]
    fn the_lock_palette_follows_the_source_hue_and_the_dark_preference() {
        let purple = Argb::new(255, 120, 40, 160);
        let find_color = |colors: &[(String, gdk::RGBA)], key: &str| {
            colors
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, color)| *color)
                .unwrap()
        };
        let dark = compute_m3_colors(purple, "scheme-tonal-spot", true);
        let light = compute_m3_colors(purple, "scheme-tonal-spot", false);
        let measure_lightness =
            |color: gdk::RGBA| (color.red() + color.green() + color.blue()) / 3.0;
        assert!(measure_lightness(find_color(&dark, "background")) < 0.3);
        assert!(measure_lightness(find_color(&light, "background")) > 0.7);
        let primary = find_color(&dark, "primary");
        assert!(primary.blue() > primary.green() && primary.red() > primary.green());
        assert_eq!(dark.len(), ROLES.len());
        assert!(
            dark.iter()
                .any(|(name, _)| name == "on_secondary_container")
        );
    }

    #[test]
    fn role_names_become_palette_keys() {
        for (role_name, key) in [
            ("background", "background"),
            ("onSurfaceVariant", "on_surface_variant"),
            ("primaryFixedDim", "primary_fixed_dim"),
        ] {
            assert_eq!(to_snake_case(role_name), key);
        }
    }
}
