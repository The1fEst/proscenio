use gtk4::gdk::{self, RGBA};
use gtk4::graphene;
use gtk4::gsk;
use gtk4::prelude::*;
use std::f64::consts::{FRAC_PI_2, PI};

use super::scroll::Outline;
use super::targets::Target;
use super::{
    AIM_OPACITY, BREATH_HIGH, BREATH_LOW, BREATH_MILLIS, DASH, GAP, LABEL_MARGIN, OVERLAY_ALPHA,
    Phase, REGION_BORDER, REGION_BORDER_TARGETED, REGION_TEXT_PADDING, Selection, TAG_PADDING,
    TAG_RADIUS, TAG_SPACING,
};
use crate::ui::theme::{mix, pixel_size, transparentize};
use crate::ui::widgets::display::text::{self, Family};
use crate::ui::widgets::layout::centered;

impl Selection {
    fn colors(&self) -> Colors {
        let theme = self.theme.borrow();
        let theme_colors = &theme.colors;
        let is_dark_mode = theme.m3.is_dark_mode;
        let bright_text = if is_dark_mode {
            theme_colors.col_on_layer0
        } else {
            theme_colors.col_layer0
        };
        let bright_secondary = if is_dark_mode {
            theme_colors.col_secondary
        } else {
            theme_colors.col_on_secondary
        };
        Colors {
            overlay: RGBA::new(0.0, 0.0, 0.0, OVERLAY_ALPHA),
            selection: mix(bright_text, bright_secondary, 0.5),
            window_border: bright_secondary,
            window_fill: transparentize(bright_secondary, 0.85),
            outline_variant: theme.m3.outline_variant,
            scroll_dash: theme_colors.col_primary,
            scroll_underlay: theme_colors.col_on_primary,
        }
    }

    pub(super) fn draw(&self, snapshot: &gtk4::Snapshot) {
        let now = self.now();
        let colors = self.colors();
        let (width, height) = self.size;
        let is_selecting = self.phase.get() == Phase::Select;
        if is_selecting && let Some(texture) = self.screenshot_texture.borrow().as_ref() {
            snapshot.append_scaled_texture(
                texture,
                gsk::ScalingFilter::Linear,
                &rect(0.0, 0.0, width, height),
            );
        }
        if self.mode.get().is_circle() {
            self.draw_circle(snapshot, &colors);
        } else {
            self.draw_rect(snapshot, &colors);
        }
        if !is_selecting {
            return;
        }
        let opacity = self.fade.get().value(now);
        if opacity <= 0.0 {
            return;
        }
        let mode = self.mode.get();
        let fills = self.fills.borrow();
        let mut index = 0;
        for (is_enabled, targets, has_icon) in [
            (
                self.config.region.target_windows && mode.picks_region(),
                &self.windows,
                true,
            ),
            (
                self.config.region.target_layers && mode.picks_region(),
                &self.layers,
                false,
            ),
        ] {
            for (position, target) in targets.iter().enumerate() {
                let fill = fills
                    .get(index)
                    .map(|tween| tween.value(now))
                    .unwrap_or(0.0);
                index += 1;
                if !is_enabled {
                    continue;
                }
                for part in uncovered_parts(&target.bounds, &targets[..position]) {
                    snapshot.push_clip(&part);
                    self.draw_target(snapshot, &colors, target, fill, opacity, has_icon);
                    snapshot.pop();
                }
            }
        }
    }

    fn draw_rect(&self, snapshot: &gtk4::Snapshot, colors: &Colors) {
        let (width, height) = self.size;
        let [x, y, region_width, region_height] = self.region.get();
        let phase = self.phase.get();
        let is_breathing = phase == Phase::Post;
        if phase == Phase::Select {
            let hit = self
                .target_bounds
                .get()
                .filter(|_| region_width <= 0.0 && region_height <= 0.0)
                .filter(|_| self.mode.get().picks_region())
                .and_then(|bounds| {
                    find_target(
                        bounds,
                        [
                            (self.config.region.target_layers, &self.layers),
                            (self.config.region.target_windows, &self.windows),
                        ],
                    )
                });
            if let Some((target, above)) = hit {
                for part in build_dim_parts(self.size, &target.bounds, above) {
                    snapshot.append_color(&colors.overlay, &part);
                }
                let corners = build_corner_pieces(&target.bounds, target.radius);
                for part in uncovered_parts(&target.bounds, above) {
                    for (square, path) in &corners {
                        let Some(clip) = part.intersection(square) else {
                            continue;
                        };
                        snapshot.push_clip(&clip);
                        snapshot.append_fill(path, gsk::FillRule::Winding, &colors.overlay);
                        snapshot.pop();
                    }
                }
            } else {
                for bounds in [
                    rect(0.0, 0.0, width, y.max(0.0)),
                    rect(0.0, y + region_height, width, height - y - region_height),
                    rect(0.0, y, x.max(0.0), region_height),
                    rect(x + region_width, y, width - x - region_width, region_height),
                ] {
                    if bounds.width() > 0.0 && bounds.height() > 0.0 {
                        snapshot.append_color(&colors.overlay, &bounds);
                    }
                }
            }
            let text = format!("{} x {}", region_width.round(), region_height.round());
            let layout = self.paint.create_pango_layout(Some(&text));
            layout.set_font_description(Some(&text::font(
                Family::Main,
                pixel_size::SMALL as f64,
                "wght=450",
            )));
            let (_, logical_extents) = layout.pixel_extents();
            let border_right = x.round() + region_width.round() + 1.0;
            let border_bottom = y.round() + region_height.round() + 1.0;
            snapshot.save();
            snapshot.translate(&graphene::Point::new(
                (border_right - LABEL_MARGIN - logical_extents.width() as f64) as f32,
                (border_bottom + LABEL_MARGIN) as f32,
            ));
            snapshot.append_layout(&layout, &colors.selection);
            snapshot.restore();
            if self.config.region.aim_lines {
                let (pointer_x, pointer_y) = self.pointer.get();
                let aim_color = transparentize(colors.selection, 1.0 - AIM_OPACITY);
                snapshot.append_color(&aim_color, &rect(pointer_x, 0.0, 1.0, height));
                snapshot.append_color(&aim_color, &rect(0.0, pointer_y, width, 1.0));
            }
        }
        if phase == Phase::Scroll {
            self.draw_scroll_outline(snapshot, colors);
            return;
        }
        let opacity = if is_breathing {
            breath((self.now() - self.breath_start.get()) as f64 / 1000.0)
        } else {
            BREATH_HIGH
        };
        let left = x.round() - 1.0;
        let top = y.round() - 1.0;
        let border_width = region_width.round() + 2.0;
        let border_height = region_height.round() + 2.0;
        let bounds = rect(left, top, border_width.max(1.0), border_height.max(1.0));
        let cr = snapshot.append_cairo(&bounds);
        cr.set_source_rgba(
            colors.selection.red() as f64,
            colors.selection.green() as f64,
            colors.selection.blue() as f64,
            colors.selection.alpha() as f64 * opacity,
        );
        cr.set_line_width(1.0);
        cr.set_dash(&[DASH, GAP], 0.0);
        cr.rectangle(
            left + 0.5,
            top + 0.5,
            border_width - 1.0,
            border_height - 1.0,
        );
        let _ = cr.stroke();
    }

    fn draw_scroll_outline(&self, snapshot: &gtk4::Snapshot, colors: &Colors) {
        let Outline { width, radius } = self.scroll_session.outline();
        let [x, y, region_width, region_height] = self.region.get();
        let (left, top) = (x.round() - width, y.round() - width);
        let (outer_width, outer_height) = (
            region_width.round() + width * 2.0,
            region_height.round() + width * 2.0,
        );
        let cr = snapshot.append_cairo(&rect(
            left,
            top,
            outer_width.max(1.0),
            outer_height.max(1.0),
        ));
        let half = width / 2.0;
        let (path_width, path_height) = (outer_width - width, outer_height - width);
        let corner = (radius + half).min(path_width / 2.0).min(path_height / 2.0);
        let (path_left, path_top) = (left + half, top + half);
        cr.new_sub_path();
        cr.arc(
            path_left + path_width - corner,
            path_top + corner,
            corner,
            -FRAC_PI_2,
            0.0,
        );
        cr.arc(
            path_left + path_width - corner,
            path_top + path_height - corner,
            corner,
            0.0,
            FRAC_PI_2,
        );
        cr.arc(
            path_left + corner,
            path_top + path_height - corner,
            corner,
            FRAC_PI_2,
            PI,
        );
        cr.arc(path_left + corner, path_top + corner, corner, PI, PI * 1.5);
        cr.close_path();
        cr.set_line_width(width);
        for (color, dashes) in [
            (colors.scroll_underlay, &[][..]),
            (colors.scroll_dash, &[DASH, GAP][..]),
        ] {
            cr.set_source_rgba(
                color.red() as f64,
                color.green() as f64,
                color.blue() as f64,
                color.alpha() as f64,
            );
            cr.set_dash(dashes, 0.0);
            let _ = cr.stroke_preserve();
        }
        cr.new_path();
    }

    fn draw_circle(&self, snapshot: &gtk4::Snapshot, colors: &Colors) {
        let (width, height) = self.size;
        let bounds = rect(0.0, 0.0, width, height);
        snapshot.append_color(&colors.overlay, &bounds);
        let drag = self.drag.borrow();
        if drag.points.is_empty() {
            return;
        }
        let cr = snapshot.append_cairo(&bounds);
        cr.set_source_rgba(
            colors.selection.red() as f64,
            colors.selection.green() as f64,
            colors.selection.blue() as f64,
            colors.selection.alpha() as f64,
        );
        cr.set_line_width(self.config.region.circle_stroke);
        cr.set_line_cap(gtk4::cairo::LineCap::Round);
        cr.set_line_join(gtk4::cairo::LineJoin::Round);
        let (first_x, first_y) = drag.points[0];
        cr.move_to(first_x, first_y);
        for (x, y) in drag.points.iter().skip(1) {
            cr.line_to(*x, *y);
        }
        let _ = cr.stroke();
    }

    fn draw_target(
        &self,
        snapshot: &gtk4::Snapshot,
        colors: &Colors,
        target: &Target,
        fill: f64,
        opacity: f64,
        has_icon: bool,
    ) {
        let [x, y, width, height] = target.bounds;
        let bounds = rect(x, y, width, height);
        let outline = gsk::RoundedRect::from_rect(bounds, target.radius as f32);
        let is_targeted = self.target_bounds.get() == Some(target.bounds);
        snapshot.push_opacity(opacity);
        if fill > 0.0 {
            let color = mix(
                colors.window_fill,
                RGBA::new(0.0, 0.0, 0.0, 0.0),
                fill as f32,
            );
            snapshot.push_rounded_clip(&outline);
            snapshot.append_color(&color, &bounds);
            snapshot.pop();
        }
        let stroke_width = if is_targeted {
            REGION_BORDER_TARGETED
        } else {
            REGION_BORDER
        };
        snapshot.append_border(&outline, &[stroke_width; 4], &[colors.window_border; 4]);
        if self.config.region.show_label {
            self.draw_tag(snapshot, colors, target, has_icon);
        }
        snapshot.pop();
    }

    fn draw_tag(
        &self,
        snapshot: &gtk4::Snapshot,
        colors: &Colors,
        target: &Target,
        has_icon: bool,
    ) {
        let layout = self.paint.create_pango_layout(Some(&target.label));
        layout.set_font_description(Some(&text::font(
            Family::Main,
            pixel_size::SMALL as f64,
            "wght=450",
        )));
        let (_, logical_extents) = layout.pixel_extents();
        let text_height = centered::layout_qt_metrics(&layout)
            .map(|(height, _)| height as f64)
            .unwrap_or(logical_extents.height() as f64);
        let icon_size = pixel_size::LARGER as f64;
        let icon_width = if has_icon {
            icon_size + TAG_SPACING
        } else {
            0.0
        };
        let row_height = text_height.max(if has_icon { icon_size } else { 0.0 });
        let width = icon_width + logical_extents.width() as f64 + TAG_PADDING.0 * 2.0;
        let height = row_height + TAG_PADDING.1 * 2.0;
        let left = target.bounds[0] + REGION_TEXT_PADDING;
        let top = target.bounds[1] + REGION_TEXT_PADDING;
        let bounds = rect(left, top, width, height);
        let outline = gsk::RoundedRect::from_rect(bounds, TAG_RADIUS as f32);
        snapshot.push_rounded_clip(&outline);
        snapshot.append_color(
            &RGBA::new(
                0x11 as f32 / 255.0,
                0x11 as f32 / 255.0,
                0x11 as f32 / 255.0,
                0.9,
            ),
            &bounds,
        );
        snapshot.pop();
        snapshot.append_border(&outline, &[1.0; 4], &[colors.outline_variant; 4]);
        let mut cursor = left + TAG_PADDING.0;
        if has_icon && let Some(display) = gdk::Display::default() {
            let theme = gtk4::IconTheme::for_display(&display);
            let name = crate::platform::system::appicon::guess(&theme, &target.label);
            let paintable = crate::platform::system::appicon::load_icon(
                &theme,
                &name,
                "image-missing",
                icon_size as i32,
                self.paint.scale_factor(),
            );
            snapshot.save();
            snapshot.translate(&graphene::Point::new(
                cursor as f32,
                (top + (height - icon_size) / 2.0) as f32,
            ));
            paintable.snapshot(snapshot, icon_size, icon_size);
            snapshot.restore();
            cursor += icon_width;
        }
        snapshot.save();
        snapshot.translate(&graphene::Point::new(
            cursor as f32,
            (top + (height - logical_extents.height() as f64) / 2.0) as f32,
        ));
        snapshot.append_layout(&layout, &RGBA::new(1.0, 1.0, 1.0, 0xdd as f32 / 255.0));
        snapshot.restore();
    }
}

struct Colors {
    overlay: RGBA,
    selection: RGBA,
    window_border: RGBA,
    window_fill: RGBA,
    outline_variant: RGBA,
    scroll_dash: RGBA,
    scroll_underlay: RGBA,
}

fn breath(seconds: f64) -> f64 {
    let half_period = BREATH_MILLIS / 1000.0;
    let phase = seconds % (half_period * 2.0);
    let (from, to, part) = if phase < half_period {
        (BREATH_HIGH, BREATH_LOW, phase / half_period)
    } else {
        (BREATH_LOW, BREATH_HIGH, (phase - half_period) / half_period)
    };
    let eased_part = if part < 0.5 {
        2.0 * part * part
    } else {
        1.0 - (-2.0 * part + 2.0).powi(2) / 2.0
    };
    from + (to - from) * eased_part
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> graphene::Rect {
    graphene::Rect::new(x as f32, y as f32, width as f32, height as f32)
}

fn find_target(bounds: [f64; 4], groups: [(bool, &[Target]); 2]) -> Option<(&Target, &[Target])> {
    groups
        .into_iter()
        .filter(|(is_enabled, _)| *is_enabled)
        .find_map(|(_, targets)| {
            let position = targets.iter().position(|target| target.bounds == bounds)?;
            Some((&targets[position], &targets[..position]))
        })
}

fn build_uncovered_region(bounds: &[f64; 4], above: &[Target]) -> gtk4::cairo::Region {
    let region = gtk4::cairo::Region::create_rectangle(&snap_to_pixels(*bounds));
    for other in above {
        let _ = region.subtract_rectangle(&snap_to_pixels(other.bounds));
    }
    region
}

fn snap_to_pixels([x, y, width, height]: [f64; 4]) -> gtk4::cairo::RectangleInt {
    let (left, top) = (x.floor() as i32, y.floor() as i32);
    let (right, bottom) = ((x + width).ceil() as i32, (y + height).ceil() as i32);
    gtk4::cairo::RectangleInt::new(left, top, right - left, bottom - top)
}

fn split_region(region: &gtk4::cairo::Region) -> Vec<graphene::Rect> {
    (0..region.num_rectangles())
        .map(|index| {
            let part = region.rectangle(index);
            rect(
                part.x() as f64,
                part.y() as f64,
                part.width() as f64,
                part.height() as f64,
            )
        })
        .collect()
}

fn uncovered_parts(bounds: &[f64; 4], above: &[Target]) -> Vec<graphene::Rect> {
    split_region(&build_uncovered_region(bounds, above))
}

fn build_dim_parts(size: (f64, f64), bounds: &[f64; 4], above: &[Target]) -> Vec<graphene::Rect> {
    let region = gtk4::cairo::Region::create_rectangle(&snap_to_pixels([0.0, 0.0, size.0, size.1]));
    let _ = region.subtract(&build_uncovered_region(bounds, above));
    split_region(&region)
}

fn build_corner_pieces(bounds: &[f64; 4], radius: f64) -> Vec<(graphene::Rect, gsk::Path)> {
    let [x, y, width, height] = bounds.map(|value| value as f32);
    let radius = (radius as f32).min(width / 2.0).min(height / 2.0);
    if radius <= 0.0 {
        return Vec::new();
    }
    let (right, bottom) = (x + width, y + height);
    [
        ((x, y), (x + radius, y), (x, y + radius)),
        ((right, y), (right, y + radius), (right - radius, y)),
        (
            (right, bottom),
            (right - radius, bottom),
            (right, bottom - radius),
        ),
        ((x, bottom), (x, bottom - radius), (x + radius, bottom)),
    ]
    .into_iter()
    .map(|(corner, start, end)| {
        let builder = gsk::PathBuilder::new();
        builder.move_to(corner.0, corner.1);
        builder.line_to(start.0, start.1);
        builder.svg_arc_to(radius, radius, 0.0, false, false, end.0, end.1);
        builder.close();
        let min_x = corner.0.min(start.0).min(end.0);
        let min_y = corner.1.min(start.1).min(end.1);
        (
            graphene::Rect::new(min_x, min_y, radius, radius),
            builder.to_path(),
        )
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_outline_keeps_only_what_the_windows_above_leave_visible() {
        let above = |bounds: [f64; 4]| Target {
            bounds,
            label: String::new(),
            radius: 0.0,
        };
        let area = |parts: Vec<graphene::Rect>| {
            parts
                .iter()
                .map(|part| part.width() * part.height())
                .sum::<f32>()
        };
        let window = [0.0, 0.0, 100.0, 100.0];
        assert_eq!(area(uncovered_parts(&window, &[])), 10000.0);
        assert_eq!(
            area(uncovered_parts(&window, &[above([50.0, 50.0, 80.0, 80.0])])),
            7500.0
        );
        assert!(uncovered_parts(&window, &[above([-10.0, -10.0, 200.0, 200.0])]).is_empty());
    }

    #[test]
    fn the_dimmed_parts_and_the_uncovered_parts_tile_the_screen() {
        let above = |bounds: [f64; 4]| Target {
            bounds,
            label: String::new(),
            radius: 0.0,
        };
        let size = (200.0, 100.0);
        let window = [50.0, 20.0, 80.0, 60.0];
        let windows_above = [above([100.0, 40.0, 100.0, 100.0])];
        let mut parts = build_dim_parts(size, &window, &windows_above);
        parts.extend(uncovered_parts(&window, &windows_above));
        let area: f32 = parts.iter().map(|part| part.width() * part.height()).sum();
        assert_eq!(area, 200.0 * 100.0);
        for (index, part) in parts.iter().enumerate() {
            for other in &parts[index + 1..] {
                assert!(part.intersection(other).is_none());
            }
        }
    }

    #[test]
    fn the_targeted_window_comes_with_the_windows_above_it() {
        let target = |bounds: [f64; 4]| Target {
            bounds,
            label: String::new(),
            radius: 0.0,
        };
        let windows = [target([0.0; 4]), target([1.0; 4]), target([2.0; 4])];
        let layers = [target([3.0; 4])];
        let (found, above) = find_target([1.0; 4], [(true, &windows), (true, &layers)]).unwrap();
        assert_eq!((found.bounds, above.len()), ([1.0; 4], 1));
        assert!(find_target([1.0; 4], [(false, &windows), (true, &layers)]).is_none());
        assert_eq!(
            find_target([3.0; 4], [(true, &windows), (true, &layers)])
                .unwrap()
                .1
                .len(),
            0
        );
    }
}
