use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io;

use crate::services::overlay::notifications::images::is_stored_image;
use crate::services::overlay::notifications::{Group, Notifications};
use crate::ui::image::{cover_texture_from_bytes, find_largest_monitor_scale};
use crate::ui::shapes::Shape;
use crate::ui::theme::SharedTheme;
use crate::ui::widgets::display::materialshape::MaterialShape;
use crate::ui::widgets::display::text;
use crate::ui::widgets::layout::centered::Centered;

const SIZE: i32 = 38;
const SYMBOL_SCALE: f64 = 0.57;
const APP_SCALE: f64 = 0.8;
const BADGE_SCALE: f64 = 0.49;
const URGENT_SHAPES: [Shape; 2] = [Shape::VerySunny, Shape::SoftBurst];

thread_local! {
    static SHOWN_TEXTURES: RefCell<HashMap<String, glib::WeakRef<gdk::Texture>>> = RefCell::default();
}

pub fn build(group: &Group, notifications: &Notifications, theme: &SharedTheme) -> gtk4::Widget {
    let is_urgent = group.is_urgent();
    let image = if group.notifications.len() > 1 {
        String::new()
    } else {
        group
            .notifications
            .first()
            .map(|entry| entry.image.clone())
            .unwrap_or_default()
    };

    let shape = if is_urgent {
        URGENT_SHAPES[glib::random_int_range(0, URGENT_SHAPES.len() as i32) as usize]
    } else {
        Shape::Circle
    };
    let shape = MaterialShape::new(
        theme,
        shape,
        SIZE,
        if is_urgent {
            |theme| theme.colors.col_primary_container
        } else {
            |theme| theme.colors.col_secondary_container
        },
    );

    let overlay = gtk4::Overlay::new();
    overlay.set_valign(gtk4::Align::Start);
    overlay.set_halign(gtk4::Align::Start);
    overlay.set_child(Some(&shape.area));

    if is_stored_image(&image) {
        show_stored_image(
            &overlay,
            build_fallback(group, is_urgent),
            image,
            group.app_icon.clone(),
            notifications,
        );
    } else if !image.is_empty() {
        overlay.add_overlay(&picture(&image));
        append_badge(&overlay, &group.app_icon);
    } else {
        overlay.add_overlay(&build_fallback(group, is_urgent));
    }

    overlay.upcast()
}

fn show_stored_image(
    overlay: &gtk4::Overlay,
    fallback: gtk4::Widget,
    image: String,
    app_icon: String,
    notifications: &Notifications,
) {
    let current_texture = find_shown_texture(|name| name == image);
    let is_current = current_texture.is_some();
    let id_prefix = image.split_inclusive('-').next().unwrap_or_default();
    let initial_texture =
        current_texture.or_else(|| find_shown_texture(|name| name.starts_with(id_prefix)));

    let picture = gtk4::Picture::new();
    picture.set_paintable(initial_texture.as_ref());
    let badged_picture = gtk4::Overlay::new();
    badged_picture.set_child(Some(&frame_picture(&picture)));
    append_badge(&badged_picture, &app_icon);
    badged_picture.set_visible(initial_texture.is_some());
    fallback.set_visible(initial_texture.is_none());
    overlay.add_overlay(&badged_picture);
    overlay.add_overlay(&fallback);
    if is_current {
        return;
    }

    let side = SIZE * find_largest_monitor_scale();
    let overlay = overlay.downgrade();
    let notifications = notifications.clone();
    glib::spawn_future_local(async move {
        let bytes = loop {
            match notifications.read_image(&image).await {
                Ok(bytes) => break bytes,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => {
                    eprintln!("{image}: {error}");
                    break None;
                }
            }
            notifications.wait_for_change().await;
            if overlay.upgrade().is_none() {
                return;
            }
        };
        let texture = match bytes {
            Some(bytes) => cover_texture_from_bytes(bytes, (side, side)).await,
            None => None,
        };
        badged_picture.set_visible(texture.is_some());
        fallback.set_visible(texture.is_none());
        picture.set_paintable(texture.as_ref());
        if let Some(texture) = texture {
            SHOWN_TEXTURES.with_borrow_mut(|textures| {
                textures.retain(|_, texture| texture.upgrade().is_some());
                textures.insert(image, texture.downgrade());
            });
        }
    });
}

fn find_shown_texture(is_match: impl Fn(&str) -> bool) -> Option<gdk::Texture> {
    SHOWN_TEXTURES.with_borrow(|textures| {
        textures
            .iter()
            .filter(|(name, _)| is_match(name))
            .filter_map(|(name, texture)| Some((name, texture.upgrade()?)))
            .max_by_key(|(name, _)| *name)
            .map(|(_, texture)| texture)
    })
}

fn append_badge(overlay: &gtk4::Overlay, icon: &str) {
    if icon.is_empty() {
        return;
    }
    let badge = app_icon(icon);
    badge.set_pixel_size((SIZE as f64 * BADGE_SCALE).round() as i32);
    badge.set_halign(gtk4::Align::End);
    badge.set_valign(gtk4::Align::End);
    overlay.add_overlay(&badge);
}

fn build_fallback(group: &Group, is_urgent: bool) -> gtk4::Widget {
    if group.app_icon.starts_with('/') {
        return picture(&group.app_icon);
    }
    if !group.app_icon.is_empty() {
        let icon = app_icon(&group.app_icon);
        icon.set_pixel_size((SIZE as f64 * APP_SCALE).round() as i32);
        return Centered::new(&icon).upcast();
    }
    let summary = group
        .notifications
        .last()
        .map(|entry| entry.summary.as_str())
        .unwrap_or("");
    let symbol = text::symbol(glyph(summary, is_urgent), SIZE as f64 * SYMBOL_SCALE);
    text::set_color(
        &symbol,
        if is_urgent {
            "colOnPrimaryContainer"
        } else {
            "colOnSecondaryContainer"
        },
    );
    Centered::new(&symbol).upcast()
}

fn app_icon(icon: &str) -> gtk4::Image {
    if icon.starts_with('/') {
        gtk4::Image::from_file(icon)
    } else {
        gtk4::Image::from_icon_name(icon)
    }
}

fn picture(image: &str) -> gtk4::Widget {
    if image.starts_with('/') {
        return frame_picture(&gtk4::Picture::for_filename(image));
    }
    let icon = gtk4::Image::from_icon_name(image);
    icon.set_pixel_size(SIZE);
    frame(&icon)
}

fn frame_picture(picture: &gtk4::Picture) -> gtk4::Widget {
    picture.set_content_fit(gtk4::ContentFit::Cover);
    picture.set_hexpand(true);
    frame(picture)
}

fn frame(child: &impl IsA<gtk4::Widget>) -> gtk4::Widget {
    let frame = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    frame.add_css_class("notif-image");
    frame.set_overflow(gtk4::Overflow::Hidden);
    frame.set_size_request(SIZE, SIZE);
    frame.append(child);
    frame.upcast()
}

pub fn glyph(summary: &str, is_urgent: bool) -> &'static str {
    let symbol = guess_symbol(summary);
    if is_urgent && symbol == "chat" {
        return "priority_high";
    }
    symbol
}

fn guess_symbol(summary: &str) -> &'static str {
    let summary = summary.to_lowercase();
    if summary.is_empty() {
        return "chat";
    }
    if summary.starts_with("file") {
        return "folder_copy";
    }
    const KEYWORDS: &[(&str, &str)] = &[
        ("reboot", "restart_alt"),
        ("record", "screen_record"),
        ("battery", "power"),
        ("power", "power"),
        ("screenshot", "screenshot_monitor"),
        ("welcome", "waving_hand"),
        ("time", "scheduleb"),
        ("installed", "download"),
        ("configuration reloaded", "reset_wrench"),
        ("unable", "question_mark"),
        ("couldn't", "question_mark"),
        ("config", "reset_wrench"),
        ("update", "update"),
        ("ai response", "neurology"),
        ("control", "settings"),
        ("upsca", "compare"),
        ("music", "queue_music"),
        ("install", "deployed_code_update"),
        ("input", "keyboard_alt"),
        ("preedit", "keyboard_alt"),
    ];
    for (keyword, symbol) in KEYWORDS {
        if summary.contains(keyword) {
            return symbol;
        }
    }
    "chat"
}
