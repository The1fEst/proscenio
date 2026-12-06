use gtk4::prelude::*;

use crate::core::i18n::tr;
use crate::core::scope::Scope;
use crate::services::media::scrollcapture::ScrollCapture;
use crate::ui::theme::{SharedTheme, pixel_size, rounding};
use crate::ui::widgets::input::ripple::{Look, RippleButton};
use crate::ui::widgets::layout::centered::Centered;
use crate::ui::widgets::layout::row::Row;
use crate::ui::widgets::{display::text, overlay::tooltip};

const HEIGHT: i32 = 26;
const HORIZONTAL_PADDING: i32 = 8;
const BUTTON_SPACING: i32 = 4;

pub fn build(
    capture: &ScrollCapture,
    theme: &SharedTheme,
    bar_theme: &SharedTheme,
    is_vertical: bool,
    scope: &Scope,
) -> gtk4::Widget {
    let symbol = text::symbol_filled("swap_vert", pixel_size::LARGE as f64, 1.0);
    text::set_color(&symbol, "colOnPrimary");
    let status_label = text::styled_sized("", pixel_size::SMALLER);
    text::set_color(&status_label, "colOnPrimary");

    let row = Row::new(4);
    row.append(&symbol);
    if !is_vertical {
        row.append(&text::shifted(&status_label, -0.5));
    }

    let done_button = RippleButton::new(bar_theme);
    done_button.add_css_class("bar-pill");
    done_button.set_radius(rounding::FULL as f64);
    done_button.set_size_request(if is_vertical { HEIGHT } else { -1 }, HEIGHT);
    done_button.set_look(Look {
        background: |theme| theme.colors.col_primary,
        hover: |theme| theme.colors.col_primary_hover,
        ripple: |theme| theme.colors.col_primary_active,
        ..Look::default()
    });
    done_button.set_content(
        &Centered::filling_width(&row),
        if is_vertical { 0 } else { HORIZONTAL_PADDING },
        0,
    );
    done_button.connect_clicked({
        let capture = capture.clone();
        move |_| capture.finish()
    });
    add_tooltip(&done_button, theme, &tr("Done"));

    let holder = gtk4::Box::new(gtk4::Orientation::Horizontal, BUTTON_SPACING);
    holder.append(&done_button);
    if is_vertical {
        done_button.connect_alt({
            let capture = capture.clone();
            move |_| capture.cancel()
        });
    } else {
        holder.append(&build_cancel_button(capture, theme, bar_theme));
    }

    let centered = Centered::new(&holder);
    let show = {
        let capture = capture.clone();
        let centered = centered.clone();
        move || {
            centered.set_visible(capture.is_active());
            status_label.set_text(&capture.status());
        }
    };
    show();
    scope.keep(capture.subscribe(show));

    centered.upcast()
}

fn build_cancel_button(
    capture: &ScrollCapture,
    theme: &SharedTheme,
    bar_theme: &SharedTheme,
) -> RippleButton {
    let symbol = text::symbol_filled("close", pixel_size::LARGE as f64, 1.0);
    text::set_color(&symbol, "colOnSecondaryContainer");
    let button = RippleButton::new(bar_theme);
    button.add_css_class("bar-pill");
    button.set_radius(rounding::FULL as f64);
    button.set_size_request(HEIGHT, HEIGHT);
    button.set_look(Look {
        background: |theme| theme.colors.col_secondary_container,
        hover: |theme| theme.colors.col_secondary_container_hover,
        ripple: |theme| theme.colors.col_secondary_container_active,
        ..Look::default()
    });
    button.set_content(&Centered::filling_width(&symbol), 0, 0);
    button.connect_clicked({
        let capture = capture.clone();
        move |_| capture.cancel()
    });
    add_tooltip(&button, theme, &tr("Cancel"));
    button
}

fn add_tooltip(button: &RippleButton, theme: &SharedTheme, text: &str) {
    let tip = tooltip::Tooltip::new(button, theme, tooltip::Kind::Popup);
    tip.below();
    tip.set_text(text);
    tooltip::hover_delay(button, &tip, 0);
}
