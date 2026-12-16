use gtk4::prelude::*;

use crate::ui::theme::{SharedTheme, pixel_size, rounding};
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::ripple::{Look, RippleButton};
use crate::ui::widgets::layout::centered::Centered;

pub const GROUP_CLASS: &str = "settings-group";
pub const LINK_HEIGHT: i32 = 56;
const GROUP_SPACING: i32 = 4;
const LINK_PADDING: i32 = 12;
const LINK_SPACING: i32 = 12;

/// The QML symbol loader gives its item a width and no height, so a row sizes to its
/// text and the symbol hangs across the middle of it.
pub fn strip_height(child: &impl IsA<gtk4::Widget>) -> gtk4::Widget {
    let width = child.measure(gtk4::Orientation::Horizontal, -1).1;
    let slot = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    slot.set_size_request(width, 0);
    let overlay = gtk4::Overlay::new();
    overlay.set_child(Some(&slot));
    child.set_valign(gtk4::Align::Center);
    overlay.add_overlay(child);
    overlay.set_valign(gtk4::Align::Center);
    overlay.upcast()
}

pub fn build_group() -> gtk4::Box {
    let group = gtk4::Box::new(gtk4::Orientation::Vertical, GROUP_SPACING);
    group.add_css_class(GROUP_CLASS);
    group
}

pub fn build_link_row(
    theme: &SharedTheme,
    icon: Option<&impl IsA<gtk4::Widget>>,
    title: &str,
    subtitle: &str,
    has_chevron: bool,
) -> (RippleButton, gtk4::Label) {
    let button = RippleButton::new(theme);
    button.set_radius(rounding::SMALL as f64);
    button.set_look(Look {
        background: |theme| theme.colors.col_layer2,
        ..Look::default()
    });
    button.set_size_request(-1, LINK_HEIGHT);
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, LINK_SPACING);
    if let Some(icon) = icon {
        row.append(&strip_height(&Centered::integral(icon)));
    }
    let lines = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    lines.set_hexpand(true);
    lines.set_valign(gtk4::Align::Center);
    let title_label = text::styled(title);
    text::set_color(&title_label, "colOnLayer2");
    title_label.set_xalign(0.0);
    title_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    lines.append(&Centered::filling_width(&title_label));
    let detail = text::styled_sized(subtitle, pixel_size::SMALLER);
    text::set_color(&detail, "colSubtext");
    detail.set_xalign(0.0);
    detail.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    detail.set_visible(!subtitle.is_empty());
    lines.append(&Centered::filling_width(&detail));
    row.append(&lines);
    if has_chevron {
        let chevron = text::symbol("chevron_right", pixel_size::LARGER as f64);
        text::set_color(&chevron, "colSubtext");
        row.append(&strip_height(&Centered::integral(&chevron)));
    }
    button.set_content(&row, LINK_PADDING, 0);
    (button, detail)
}
