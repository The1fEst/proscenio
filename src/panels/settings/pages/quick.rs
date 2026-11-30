use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene;
use gtk4::gsk;
use gtk4::prelude::*;
use serde_json::Value;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use crate::core::i18n::tr;
use crate::core::{assets, config, tools};
use crate::panels::settings::content::{Choice, Context, Page};
use crate::panels::settings::pages::administration::privacy::lock;
use crate::services::session;
use crate::theming::switchwallqueue;
use crate::ui::anim::{self, Fader};
use crate::ui::image;
use crate::ui::theme::{pixel_size, rounding, transparentize};
use crate::ui::widgets::display::paint::Paint;
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::ripple::{Look, RippleButton};
use crate::ui::widgets::layout::centered::Centered;
use crate::ui::widgets::layout::row::Row;

const LAYOUT_SPACING: i32 = 5;
const PREVIEW_WIDTH: i32 = 340;
const PREVIEW_HEIGHT: i32 = 200;
const TILE_TEXTURE_SIZE: (i32, i32) = (320, 188);
const TILE_PICK_PARTS: i32 = 3;
const TILE_PARTS: i32 = 4;
const MODE_HEIGHT: i32 = 132;
const RESET_ICON_SIZE: f64 = 17.0;
const RESET_ICON: &str = "restart_alt";
const DESKTOP_WALLPAPER: &str = "/background/wallpaperPath";
const PREVIEW_MASK_WIDTH: f32 = 360.0;
const PREVIEW_FADE: f64 = 400.0;
const BUTTON_HEIGHT: i32 = 35;
const BUTTON_PADDING: i32 = 10;
const BUTTON_CONTENT_SPACING: i32 = 10;
const KEY_SPACING: i32 = 3;
const KEY_TEXT_SIZE: f64 = 12.0;
const SUPER_FALLBACK: &str = "󰖳";
const MODE_PADDING: i32 = 5;
const MODE_ICON_SIZE: f64 = 30.0;
const DARK_MODE_AUTOMATIC: &str = "/appearance/darkMode/automatic";
const BOTTOM_BIT: i64 = 1;
const VERTICAL_BIT: i64 = 2;

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);

    let colors_section = page.section("format_paint", &tr("Wallpaper & Colors"));
    colors_section.append(&build_wallpaper_grid(&page));
    add_automatic_dark_mode(&page, &colors_section);
    super::desktop::appearance::colors::add_palette(&page, &colors_section);
    super::desktop::appearance::colors::add_shell_surfaces(&page, &colors_section);

    let screen_section = page.section("screenshot_monitor", &tr("Bar & screen"));
    let bar_row = page.row(&screen_section);
    let position_section = page.subsection(&bar_row, &tr("Bar position"), "");
    bar_position(&page, &position_section);
    let style_section = page.subsection(&bar_row, &tr("Bar style"), "");
    corner_style(&page, &style_section);

    let corners_row = page.row(&screen_section);
    let rounding_section = page.subsection(&corners_row, &tr("Screen round corner"), "");
    add_screen_rounding(&page, &rounding_section);
    page
}

fn add_automatic_dark_mode(page: &Page, parent: &gtk4::Box) {
    page.config_switch(
        parent,
        "brightness_auto",
        &tr("Automatic dark mode"),
        DARK_MODE_AUTOMATIC,
        false,
    );
    page.add_schedule_selection(parent, "/appearance/darkMode/schedule");
    let times_row = page.uniform_row(parent);
    let dark_field = page.add_clock_field(
        &times_row,
        &tr("Dark from (HH:mm)"),
        "/appearance/darkMode/darkFrom",
        config::DARK_MODE_DARK_FROM,
    );
    let light_field = page.add_clock_field(
        &times_row,
        &tr("Light from (HH:mm)"),
        "/appearance/darkMode/lightFrom",
        config::DARK_MODE_LIGHT_FROM,
    );
    let update_time_fields = move || {
        let is_automatic = config::value_bool(DARK_MODE_AUTOMATIC, false);
        dark_field.set_enabled(is_automatic);
        light_field.set_enabled(is_automatic);
    };
    update_time_fields();
    page.watch(DARK_MODE_AUTOMATIC, update_time_fields);
}

pub fn add_screen_rounding(page: &Page, parent: &gtk4::Box) {
    page.selection(
        parent,
        vec![
            icon_choice(&tr("No"), "close", 0),
            icon_choice(&tr("Yes"), "check", 1),
            icon_choice(&tr("When not fullscreen"), "fullscreen_exit", 2),
        ],
        "/appearance/fakeScreenRounding",
        Value::from(2),
        |value| config::store_value("/appearance/fakeScreenRounding", value),
    );
}

pub fn bar_position(page: &Page, parent: &gtk4::Box) {
    page.selection_of(
        parent,
        vec![
            icon_choice(&tr("Top"), "arrow_upward", 0),
            icon_choice(&tr("Left"), "arrow_back", VERTICAL_BIT),
            icon_choice(&tr("Bottom"), "arrow_downward", BOTTOM_BIT),
            icon_choice(&tr("Right"), "arrow_forward", BOTTOM_BIT | VERTICAL_BIT),
        ],
        &["/bar/bottom", "/bar/vertical"],
        || {
            let is_bottom = config::value_bool("/bar/bottom", false);
            let is_vertical = config::value_bool("/bar/vertical", false);
            Value::from(
                if is_bottom { BOTTOM_BIT } else { 0 } | if is_vertical { VERTICAL_BIT } else { 0 },
            )
        },
        |value| {
            let bits = value.as_i64().unwrap_or(0);
            config::store_value("/bar/bottom", Value::Bool(bits & BOTTOM_BIT != 0));
            config::store_value("/bar/vertical", Value::Bool(bits & VERTICAL_BIT != 0));
        },
    );
}

pub fn corner_style(page: &Page, parent: &gtk4::Box) {
    page.selection(
        parent,
        vec![
            icon_choice(&tr("Hug"), "line_curve", 0),
            icon_choice(&tr("Float"), "page_header", 1),
            icon_choice(&tr("Rect"), "toolbar", 2),
        ],
        "/bar/cornerStyle",
        Value::from(0),
        |value| config::store_value("/bar/cornerStyle", value),
    );
}

fn icon_choice(label: &str, icon: &'static str, value: i64) -> Choice {
    Choice {
        label: label.to_owned(),
        icon,
        value: Value::from(value),
    }
}

pub(super) fn preview(page: &Page) -> Paint {
    let paint = build_wallpaper_paint(
        page,
        (PREVIEW_WIDTH, PREVIEW_HEIGHT),
        true,
        &[DESKTOP_WALLPAPER],
        || config::value_str(DESKTOP_WALLPAPER).unwrap_or_default(),
    );
    paint.set_size_request(PREVIEW_WIDTH, PREVIEW_HEIGHT);
    paint.set_valign(gtk4::Align::Center);
    paint
}

fn resolve_lock_preview_path(lock: &str, desktop: &str) -> String {
    if lock.is_empty() { desktop } else { lock }.to_owned()
}

fn can_reset_desktop(current: &str, default: Option<&str>) -> bool {
    default.is_some_and(|default| default != current)
}

fn build_wallpaper_paint(
    page: &Page,
    size: (i32, i32),
    is_rounded: bool,
    pointers: &[&str],
    path: impl Fn() -> String + 'static,
) -> Paint {
    let texture: Rc<RefCell<Option<gdk::Texture>>> = Rc::new(RefCell::new(None));
    let paint = Paint::new({
        let texture = texture.clone();
        move |snapshot, width, height| {
            let Some(texture) = texture.borrow().clone() else {
                return;
            };
            let bounds = graphene::Rect::new(0.0, 0.0, width, height);
            if !is_rounded {
                let scale = (width / texture.width() as f32).max(height / texture.height() as f32);
                let (covered_width, covered_height) = (
                    texture.width() as f32 * scale,
                    texture.height() as f32 * scale,
                );
                snapshot.push_clip(&bounds);
                snapshot.append_texture(
                    &texture,
                    &graphene::Rect::new(
                        (width - covered_width) / 2.0,
                        (height - covered_height) / 2.0,
                        covered_width,
                        covered_height,
                    ),
                );
                snapshot.pop();
                return;
            }
            let radius = rounding::NORMAL as f32;
            let corner = graphene::Size::new(radius * width / PREVIEW_MASK_WIDTH, radius);
            snapshot.push_rounded_clip(&gsk::RoundedRect::new(
                bounds, corner, corner, corner, corner,
            ));
            snapshot.append_texture(&texture, &bounds);
            snapshot.pop();
        }
    });
    let fader = Fader::new(&paint, false, PREVIEW_FADE, anim::EMPHASIZED_DECEL);
    paint.set_visible(true);
    page.keep(fader.clone());

    let load_preview = Rc::new({
        let paint = paint.downgrade();
        move || {
            let path = path();
            let (paint, texture, fader) = (paint.clone(), texture.clone(), fader.clone());
            glib::spawn_future_local(async move {
                let new_texture = image::cover_texture(PathBuf::from(path), size).await;
                let Some(paint) = paint.upgrade() else {
                    return;
                };
                fader.show(new_texture.is_some());
                texture.replace(new_texture);
                paint.queue_draw();
            });
        }
    });
    load_preview();
    for pointer in pointers {
        let load_preview = load_preview.clone();
        page.watch(pointer, move || load_preview());
    }
    paint
}

fn build_tile_look(is_strip: bool) -> Look {
    if is_strip {
        return Look {
            background: |theme| transparentize(theme.colors.col_layer2, 0.15),
            hover: |theme| theme.colors.col_layer2_hover,
            ripple: |theme| theme.colors.col_layer2_active,
            ..Look::default()
        };
    }
    Look {
        background: |theme| transparentize(theme.colors.col_scrim, 1.0),
        hover: |theme| transparentize(theme.colors.col_scrim, 0.6),
        ripple: |theme| transparentize(theme.colors.col_scrim, 0.3),
        ..Look::default()
    }
}

fn build_wallpaper_tile(
    page: &Page,
    paint: &Paint,
    pick_tip: &str,
    reset_tip: &str,
    on_choose: impl Fn() + 'static,
    on_reset: impl Fn() + 'static,
) -> (gtk4::Overlay, RippleButton, gtk4::Label) {
    let pick_button = RippleButton::new(&page.theme);
    pick_button.set_look(build_tile_look(false));
    pick_button.set_radius(0.0);
    pick_button.set_hexpand(true);
    pick_button.set_vexpand(true);
    pick_button.connect_clicked(move |_| on_choose());
    let missing_tools = tools::find_missing(&[&tools::KDIALOG]);
    if missing_tools.is_empty() {
        page.tip(&pick_button, pick_tip);
    } else {
        pick_button.set_sensitive(false);
        page.tip(
            &pick_button,
            &tools::missing_message(&missing_tools, &tr("there is no file picker")),
        );
    }

    let reset_button = RippleButton::new(&page.theme);
    reset_button.set_look(build_tile_look(true));
    reset_button.set_radius(0.0);
    reset_button.set_hexpand(true);
    reset_button.set_vexpand(true);
    let content = Row::new(LAYOUT_SPACING);
    content.set_halign(gtk4::Align::Center);
    let symbol = text::symbol(RESET_ICON, RESET_ICON_SIZE);
    text::set_color(&symbol, "colOnLayer2");
    content.append(&Centered::integral(&symbol));
    let label = text::styled_sized(&tr("Reset"), pixel_size::SMALLER);
    text::set_color(&label, "colOnLayer2");
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    content.append(&Centered::new(&label));
    reset_button.set_content(&content, BUTTON_PADDING, 0);
    reset_button.connect_clicked(move |_| on_reset());
    reset_button.update_property(&[gtk4::accessible::Property::Label(reset_tip)]);
    page.tip(&reset_button, reset_tip);

    let zones = gtk4::Grid::new();
    zones.set_row_homogeneous(true);
    zones.attach(&pick_button, 0, 0, 1, TILE_PICK_PARTS);
    zones.attach(
        &reset_button,
        0,
        TILE_PICK_PARTS,
        1,
        TILE_PARTS - TILE_PICK_PARTS,
    );
    let tile = gtk4::Overlay::new();
    tile.add_css_class("settings-wallpaper-tile");
    tile.set_overflow(gtk4::Overflow::Hidden);
    tile.set_hexpand(true);
    tile.set_vexpand(true);
    tile.set_child(Some(paint));
    tile.add_overlay(&zones);
    (tile, reset_button, label)
}

fn build_desktop_tile(page: &Page) -> gtk4::Overlay {
    let paint = build_wallpaper_paint(page, TILE_TEXTURE_SIZE, false, &[DESKTOP_WALLPAPER], || {
        config::value_str(DESKTOP_WALLPAPER).unwrap_or_default()
    });
    let (tile, reset_button, _) = build_wallpaper_tile(
        page,
        &paint,
        &tr("Choose desktop wallpaper"),
        &tr("Reset to the default wallpaper"),
        || switchwallqueue::request(&[]),
        || {
            if let Some(default) = assets::default_wallpaper() {
                switchwallqueue::request(&["--image", &default.to_string_lossy()]);
            }
        },
    );
    let update = move || {
        let current = config::value_str(DESKTOP_WALLPAPER).unwrap_or_default();
        let default = assets::default_wallpaper();
        let default = default.as_deref().and_then(|path| path.to_str());
        reset_button.set_sensitive(can_reset_desktop(&current, default));
    };
    update();
    page.watch(DESKTOP_WALLPAPER, update);
    tile
}

fn build_lock_tile(page: &Page) -> gtk4::Overlay {
    let paint = build_wallpaper_paint(
        page,
        TILE_TEXTURE_SIZE,
        false,
        &[lock::WALLPAPER_PATH, DESKTOP_WALLPAPER],
        || {
            resolve_lock_preview_path(
                &config::value_str(lock::WALLPAPER_PATH).unwrap_or_default(),
                &config::value_str(DESKTOP_WALLPAPER).unwrap_or_default(),
            )
        },
    );
    let (tile, reset_button, label) = build_wallpaper_tile(
        page,
        &paint,
        &tr("Choose lock screen wallpaper"),
        &tr("Use the desktop wallpaper"),
        lock::choose_wallpaper,
        || config::store_value(lock::WALLPAPER_PATH, Value::from("")),
    );
    let update = move || {
        let is_custom = !config::value_str(lock::WALLPAPER_PATH)
            .unwrap_or_default()
            .is_empty();
        reset_button.set_sensitive(is_custom);
        label.set_text(&if is_custom {
            tr("Reset")
        } else {
            tr("Same as desktop")
        });
    };
    update();
    page.watch(lock::WALLPAPER_PATH, update);
    tile
}

fn build_wallpaper_grid(page: &Page) -> gtk4::Grid {
    let grid = gtk4::Grid::new();
    grid.set_column_homogeneous(true);
    grid.set_column_spacing(LAYOUT_SPACING as u32);
    grid.set_row_spacing(LAYOUT_SPACING as u32);
    grid.set_hexpand(true);
    grid.attach(&build_desktop_tile(page), 0, 0, 1, 1);
    grid.attach(&build_lock_tile(page), 1, 0, 1, 1);
    let light_mode = mode_button(page, false);
    let dark_mode = mode_button(page, true);
    for (column, mode) in [(2, &light_mode), (3, &dark_mode)] {
        mode.0.set_hexpand(true);
        mode.0.set_size_request(-1, MODE_HEIGHT);
        grid.attach(&mode.0, column, 0, 1, 1);
    }

    let show_mode = move |is_dark_now: bool| {
        for ((button, parts), is_dark) in [(&light_mode, false), (&dark_mode, true)] {
            let is_toggled = is_dark_now == is_dark;
            button.set_toggled(is_toggled);
            for part in parts {
                text::set_color(
                    part,
                    if is_toggled {
                        "colOnPrimary"
                    } else {
                        "colOnLayer2"
                    },
                );
            }
        }
    };
    show_mode(session::read_dark_mode());
    if let Some(monitor) = session::watch_dark_mode(show_mode) {
        page.keep(monitor);
    }
    grid
}

pub fn choose_wallpaper(page: &Page) -> RippleButton {
    let choose_button = shortcut_button(
        page,
        "wallpaper",
        &tr("Choose file"),
        &["Ctrl", &super_key()],
        "T",
    );
    choose_button.connect_clicked(|_| switchwallqueue::request(&[]));
    let missing_tools = tools::find_missing(&[&tools::KDIALOG]);
    if missing_tools.is_empty() {
        page.tip(&choose_button, &tr("Pick wallpaper image on your system"));
    } else {
        choose_button.set_sensitive(false);
        page.tip(
            &choose_button,
            &tools::missing_message(&missing_tools, &tr("there is no file picker")),
        );
    }
    choose_button
}

pub fn super_key() -> String {
    config::value_str("/cheatsheet/superKey")
        .filter(|key| !key.is_empty())
        .unwrap_or_else(|| SUPER_FALLBACK.to_owned())
}

pub fn shortcut_button(
    page: &Page,
    icon: &str,
    label: &str,
    modifiers: &[&str],
    last_key: &str,
) -> RippleButton {
    let button = RippleButton::new(&page.theme);
    button.set_radius(rounding::SMALL as f64);
    button.set_look(Look {
        background: |theme| theme.colors.col_layer2,
        ..Look::default()
    });
    button.set_size_request(-1, BUTTON_HEIGHT);
    let content = Row::new(LAYOUT_SPACING);
    let symbol = text::symbol_filled(icon, pixel_size::LARGER as f64, 1.0);
    text::set_color(&symbol, "colOnSecondaryContainer");
    content.append(&Centered::integral(&symbol));
    let main_row = Row::new(BUTTON_CONTENT_SPACING);
    main_row.set_hexpand(true);
    let name_label = text::styled(label);
    text::set_color(&name_label, "colOnSecondaryContainer");
    main_row.append(&Centered::new(&name_label));
    let keys = Row::new(KEY_SPACING);
    for modifier in modifiers {
        keys.append(&key(modifier));
    }
    keys.append(&Centered::new(&text::styled("+")));
    keys.append(&key(last_key));
    main_row.append(&keys);
    content.append(&main_row);
    button.set_content(&content, BUTTON_PADDING, 0);
    button
}

fn mode_button(page: &Page, is_dark: bool) -> (RippleButton, [gtk4::Label; 2]) {
    let button = RippleButton::new(&page.theme);
    button.set_radius(rounding::SMALL as f64);
    button.set_look(Look {
        background: |theme| theme.colors.col_layer2,
        ..Look::default()
    });
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    column.set_halign(gtk4::Align::Center);
    column.set_valign(gtk4::Align::Center);
    column.set_hexpand(true);
    let icon = text::symbol(
        if is_dark { "dark_mode" } else { "light_mode" },
        MODE_ICON_SIZE,
    );
    let icon_box = Centered::integral(&icon);
    icon_box.set_halign(gtk4::Align::Center);
    column.append(&icon_box);
    let name_label = text::styled_sized(
        &if is_dark { tr("Dark") } else { tr("Light") },
        pixel_size::SMALLER,
    );
    let name_box = Centered::new(&name_label);
    name_box.set_halign(gtk4::Align::Center);
    column.append(&name_box);
    button.set_content(&column, MODE_PADDING, MODE_PADDING);
    let mode = if is_dark { "dark" } else { "light" };
    button.connect_clicked(move |_| switchwallqueue::request(&["--mode", mode, "--noswitch"]));
    (button, [icon, name_label])
}

pub fn key(name: &str) -> gtk4::Widget {
    let label = text::styled(name);
    text::set_font(&label, text::Family::Monospace, KEY_TEXT_SIZE, "wght=450");
    let face = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    face.add_css_class("settings-key-face");
    face.append(&Centered::new(&label));
    let cap = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    cap.add_css_class("settings-key");
    cap.set_valign(gtk4::Align::Center);
    cap.append(&face);
    cap.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_tile_falls_back_to_the_desktop_wallpaper() {
        assert_eq!(
            resolve_lock_preview_path("", "/desktop.png"),
            "/desktop.png"
        );
        assert_eq!(
            resolve_lock_preview_path("/lock.png", "/desktop.png"),
            "/lock.png"
        );
    }

    #[test]
    fn the_desktop_resets_unless_it_already_is_the_default() {
        assert!(can_reset_desktop("/other.png", Some("/default.png")));
        assert!(can_reset_desktop("", Some("/default.png")));
        assert!(!can_reset_desktop("/default.png", Some("/default.png")));
        assert!(!can_reset_desktop("/other.png", None));
    }
}
