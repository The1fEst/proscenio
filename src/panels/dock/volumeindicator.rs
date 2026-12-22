use gtk4::gdk::RGBA;
use gtk4::glib;
use gtk4::graphene::{Point, Rect};
use gtk4::gsk;
use gtk4::pango;
use gtk4::prelude::*;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use crate::core::config;
use crate::services::media::appvolume::AppLevel;
use crate::ui::anim::{EXPRESSIVE_EFFECTS, Fader};
use crate::ui::theme::{SharedTheme, transparentize};
use crate::ui::widgets::display::paint::Paint;
use crate::ui::widgets::display::text::{self, Family};

const FADE_MILLIS: f64 = 200.0;
const PLATE_TRANSPARENCY: f32 = 0.06;
const TRACK_TRANSPARENCY: f32 = 0.72;
const RADIUS_RATIO: f32 = 0.24;
const SYMBOL_RATIO: f32 = 0.34;
const NUMBER_RATIO: f32 = 0.25;
const BAR_WIDTH_RATIO: f32 = 0.56;
const BAR_HEIGHT_RATIO: f32 = 0.05;
const BAR_GAP_RATIO: f32 = 0.03;
const NUMBER_GAP_RATIO: f32 = 0.2;
const SYMBOL_INK_RATIO: f32 = 0.75;
const MIN_SYMBOL_SIZE: f32 = 8.0;
const MIN_NUMBER_SIZE: f32 = 9.0;
const MIN_BAR_HEIGHT: f32 = 2.0;
const MIN_BAR_GAP: f32 = 1.0;

#[derive(Debug, PartialEq)]
struct Reading {
    symbol: &'static str,
    number: String,
    progress: f32,
}

fn build_reading(level: Option<AppLevel>) -> Reading {
    let Some(AppLevel { volume, is_muted }) = level else {
        return Reading {
            symbol: "volume_off",
            number: "–".to_owned(),
            progress: 0.0,
        };
    };
    let percent = (volume * 100.0).round();
    let symbol = if is_muted {
        "volume_off"
    } else if percent == 0.0 {
        "volume_mute"
    } else if percent < 50.0 {
        "volume_down"
    } else {
        "volume_up"
    };
    Reading {
        symbol,
        number: percent.to_string(),
        progress: if is_muted {
            0.0
        } else {
            volume.clamp(0.0, 1.0) as f32
        },
    }
}

pub(super) struct VolumeIndicator {
    plate: Paint,
    theme: SharedTheme,
    fader: Rc<Fader>,
    hide_timer: Rc<Cell<Option<glib::SourceId>>>,
}

impl VolumeIndicator {
    pub(super) fn new(theme: &SharedTheme) -> Self {
        let plate = Paint::new(|_, _, _| {});
        plate.set_can_target(false);
        let fader = Fader::new(&plate, false, FADE_MILLIS, EXPRESSIVE_EFFECTS);
        VolumeIndicator {
            plate,
            theme: theme.clone(),
            fader,
            hide_timer: Rc::default(),
        }
    }

    pub(super) fn widget(&self) -> &Paint {
        &self.plate
    }

    pub(super) fn show(&self, level: Option<AppLevel>) {
        let reading = build_reading(level);
        let theme = self.theme.clone();
        let plate = self.plate.downgrade();
        self.plate.set_draw(move |snapshot, width, height| {
            if let Some(plate) = plate.upgrade() {
                draw_plate(&plate, snapshot, width, height, &theme, &reading);
            }
        });
        self.fader.show(true);
        self.remove_hide_timer();
        let timeout_millis = config::value_i64("/osd/timeout", config::OSD_TIMEOUT_MILLIS).max(1);
        let source = glib::timeout_add_local_once(Duration::from_millis(timeout_millis as u64), {
            let (fader, hide_timer) = (self.fader.clone(), self.hide_timer.clone());
            move || {
                hide_timer.take();
                fader.show(false);
            }
        });
        self.hide_timer.set(Some(source));
    }

    fn remove_hide_timer(&self) {
        if let Some(source) = self.hide_timer.take() {
            source.remove();
        }
    }
}

impl Drop for VolumeIndicator {
    fn drop(&mut self) {
        self.remove_hide_timer();
    }
}

fn draw_plate(
    plate: &Paint,
    snapshot: &gtk4::Snapshot,
    width: f32,
    height: f32,
    theme: &SharedTheme,
    reading: &Reading,
) {
    let colors = &theme.borrow().colors;
    fill_rounded(
        snapshot,
        Rect::new(0.0, 0.0, width, height),
        height * RADIUS_RATIO,
        transparentize(colors.col_secondary_container, PLATE_TRANSPARENCY),
    );

    let symbol_size = (height * SYMBOL_RATIO).max(MIN_SYMBOL_SIZE);
    let number_size = (height * NUMBER_RATIO).max(MIN_NUMBER_SIZE);
    let bar_width = height * BAR_WIDTH_RATIO;
    let bar_height = (height * BAR_HEIGHT_RATIO).max(MIN_BAR_HEIGHT);
    let bar_gap = (height * BAR_GAP_RATIO).max(MIN_BAR_GAP);

    let symbol = plate.create_pango_layout(Some(reading.symbol));
    symbol.set_font_description(Some(&text::symbol_font(symbol_size as f64, 1.0, 600.0)));
    let number = plate.create_pango_layout(Some(&reading.number));
    number.set_font_description(Some(&text::font(
        Family::Main,
        number_size as f64,
        "wght=600",
    )));
    // The dash has almost no height, so a digit's ink places both on the same line.
    let digit = number.copy();
    digit.set_text("0");
    let (digit_ink, _) = digit.extents();
    let digit_top = digit_ink.y() as f32 / pango::SCALE as f32;
    let digit_height = digit_ink.height() as f32 / pango::SCALE as f32;

    let symbol_height = symbol_size * SYMBOL_INK_RATIO;
    let number_gap = number_size * NUMBER_GAP_RATIO;
    let total_height = symbol_height + number_gap + digit_height + bar_gap + bar_height;
    let top = (height - total_height) / 2.0;
    let number_top = top + symbol_height + number_gap;
    let (symbol_width, symbol_line_height) = symbol.pixel_size();
    append_layout(
        snapshot,
        &symbol,
        Point::new(
            (width - symbol_width as f32) / 2.0,
            top + (symbol_height - symbol_line_height as f32) / 2.0,
        ),
        colors.col_on_secondary_container,
    );
    append_layout(
        snapshot,
        &number,
        Point::new(
            (width - number.pixel_size().0 as f32) / 2.0,
            number_top - digit_top,
        ),
        colors.col_on_secondary_container,
    );

    let bar = Rect::new(
        (width - bar_width) / 2.0,
        number_top + digit_height + bar_gap,
        bar_width,
        bar_height,
    );
    let bar_radius = bar_height / 2.0;
    fill_rounded(
        snapshot,
        bar,
        bar_radius,
        transparentize(colors.col_on_secondary_container, TRACK_TRANSPARENCY),
    );
    if reading.progress > 0.0 {
        let filled_width = (bar_width * reading.progress).max(bar_height);
        let filled_bar = Rect::new(bar.x(), bar.y(), filled_width, bar_height);
        fill_rounded(snapshot, filled_bar, bar_radius, colors.col_primary);
    }
}

fn fill_rounded(snapshot: &gtk4::Snapshot, bounds: Rect, radius: f32, color: RGBA) {
    snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(bounds, radius));
    snapshot.append_color(&color, &bounds);
    snapshot.pop();
}

fn append_layout(snapshot: &gtk4::Snapshot, layout: &pango::Layout, origin: Point, color: RGBA) {
    snapshot.save();
    snapshot.translate(&origin);
    snapshot.append_layout(layout, &color);
    snapshot.restore();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_level_sets_the_symbol_the_number_and_the_bar() {
        let build_level = |volume, is_muted| Some(AppLevel { volume, is_muted });
        for (level, symbol, number, progress) in [
            (build_level(0.6, true), "volume_off", "60", 0.0),
            (build_level(0.0, false), "volume_mute", "0", 0.0),
            (build_level(0.25, false), "volume_down", "25", 0.25),
            (build_level(0.5, false), "volume_up", "50", 0.5),
            (build_level(1.3, false), "volume_up", "130", 1.0),
            (None, "volume_off", "–", 0.0),
        ] {
            let expected = Reading {
                symbol,
                number: number.to_owned(),
                progress,
            };
            assert_eq!(build_reading(level), expected);
        }
    }
}
