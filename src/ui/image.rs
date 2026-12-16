use gtk4::gdk;
use gtk4::gdk_pixbuf::{InterpType, Pixbuf, PixbufLoader};
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use std::path::PathBuf;

type Pixels = (i32, i32, usize, bool, glib::Bytes);

const BLUR_PIXELS_PER_SIGMA: f64 = 3.0;
const BLUR_MAX_SHRINK: f64 = 8.0;
const BLUR_PASSES: usize = 3;

pub fn find_largest_monitor_scale() -> i32 {
    gdk::Display::default()
        .and_then(|display| {
            display
                .monitors()
                .iter::<gdk::Monitor>()
                .flatten()
                .map(|monitor| monitor.scale_factor())
                .max()
        })
        .unwrap_or(1)
}

pub async fn texture(path: PathBuf, (width, height): (i32, i32)) -> Option<gdk::Texture> {
    let pixels = gio::spawn_blocking(move || {
        let pixbuf = Pixbuf::from_file_at_scale(&path, width, height, true).ok()?;
        Some(pixels(&pixbuf))
    })
    .await
    .ok()
    .flatten()?;
    Some(upload(pixels))
}

pub async fn cover_textures<T: Send + 'static>(
    path: PathBuf,
    sizes: Vec<(i32, i32)>,
    measure: impl FnOnce(&Pixbuf) -> T + Send + 'static,
) -> Option<(Vec<gdk::Texture>, T)> {
    let (covers, measurement) = gio::spawn_blocking(move || {
        let (_, width, height) = Pixbuf::file_info(&path)?;
        let (width, height) = compute_cover_size((width, height), &sizes);
        let pixbuf = Pixbuf::from_file_at_scale(&path, width, height, false).ok()?;
        let covers = sizes
            .into_iter()
            .map(|size| cover(&pixbuf, size).map(|cover_pixbuf| pixels(&cover_pixbuf)))
            .collect::<Option<Vec<_>>>()?;
        Some((covers, measure(&pixbuf)))
    })
    .await
    .ok()
    .flatten()?;
    Some((covers.into_iter().map(upload).collect(), measurement))
}

pub async fn cover_texture_from_bytes(bytes: Vec<u8>, size: (i32, i32)) -> Option<gdk::Texture> {
    let pixels = gio::spawn_blocking(move || {
        let pixbuf = decode_cover(&bytes, &[size])?;
        Some(pixels(&cover(&pixbuf, size)?))
    })
    .await
    .ok()
    .flatten()?;
    Some(upload(pixels))
}

fn decode_cover(bytes: &[u8], sizes: &[(i32, i32)]) -> Option<Pixbuf> {
    let loader = PixbufLoader::new();
    let sizes = sizes.to_vec();
    loader.connect_size_prepared(move |loader, width, height| {
        let (width, height) = compute_cover_size((width, height), &sizes);
        loader.set_size(width, height);
    });
    let result = loader.write(bytes);
    loader.close().ok()?;
    result.ok()?;
    loader.pixbuf()
}

pub async fn blurred_texture(path: PathBuf, size: (i32, i32), sigma: f64) -> Option<gdk::Texture> {
    let pixels = gio::spawn_blocking(move || {
        let shrink = (sigma / BLUR_PIXELS_PER_SIGMA)
            .floor()
            .clamp(1.0, BLUR_MAX_SHRINK);
        let width = ((size.0 as f64 / shrink).round() as i32).max(1);
        let height = ((size.1 as f64 / shrink).round() as i32).max(1);
        let pixbuf = Pixbuf::from_file_at_scale(&path, width, height, false).ok()?;
        let (width, height, stride, alpha, bytes) = pixels(&pixbuf);
        let mut data = bytes.to_vec();
        let channels = if alpha { 4 } else { 3 };
        gaussian_blur(
            &mut data,
            (width as usize, height as usize),
            stride,
            channels,
            sigma / shrink,
        );
        Some((width, height, stride, alpha, glib::Bytes::from_owned(data)))
    })
    .await
    .ok()
    .flatten()?;
    Some(upload(pixels))
}

fn box_sizes(sigma: f64) -> [usize; BLUR_PASSES] {
    let passes = BLUR_PASSES as f64;
    let ideal = (12.0 * sigma * sigma / passes + 1.0).sqrt();
    let mut lower = ideal.floor();
    if lower % 2.0 == 0.0 {
        lower -= 1.0;
    }
    let lower_count =
        ((12.0 * sigma * sigma - passes * lower * lower - 4.0 * passes * lower - 3.0 * passes)
            / (-4.0 * lower - 4.0))
            .round()
            .max(0.0) as usize;
    std::array::from_fn(|pass| {
        let size = if pass < lower_count {
            lower
        } else {
            lower + 2.0
        };
        size.max(1.0) as usize
    })
}

pub fn gaussian_blur(
    data: &mut [u8],
    (width, height): (usize, usize),
    stride: usize,
    channels: usize,
    sigma: f64,
) {
    if width == 0 || height == 0 || sigma <= 0.0 {
        return;
    }
    let mut line = Vec::new();
    for size in box_sizes(sigma) {
        let radius = (size - 1) / 2;
        if radius == 0 {
            continue;
        }
        for y in 0..height {
            box_line(
                data,
                (y * stride, channels),
                width,
                channels,
                radius,
                &mut line,
            );
        }
        for x in 0..width {
            box_line(
                data,
                (x * channels, stride),
                height,
                channels,
                radius,
                &mut line,
            );
        }
    }
}

fn box_line(
    data: &mut [u8],
    (start, step): (usize, usize),
    count: usize,
    channels: usize,
    radius: usize,
    line: &mut Vec<u32>,
) {
    let window = (2 * radius + 1) as u32;
    let last = count - 1;
    for channel in 0..channels {
        line.clear();
        line.extend((0..count).map(|index| data[start + index * step + channel] as u32));
        let mut sum = line[0] * (radius as u32 + 1)
            + (1..=radius).map(|index| line[index.min(last)]).sum::<u32>();
        for index in 0..count {
            data[start + index * step + channel] = ((sum + window / 2) / window) as u8;
            sum += line[(index + radius + 1).min(last)];
            sum -= line[index.saturating_sub(radius)];
        }
    }
}

pub async fn decode_shared_cover<T: Send + 'static>(
    path: PathBuf,
    screens: Vec<(i32, i32)>,
    sigma: Option<f64>,
    measurer: impl FnOnce(&Pixbuf) -> T + Send + 'static,
) -> Option<(gdk::Texture, (i32, i32), T)> {
    gio::spawn_blocking(move || {
        if screens.is_empty() {
            return None;
        }
        let (_, width, height) = Pixbuf::file_info(&path)?;
        let is_vector = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
        let size = if is_vector {
            let scale = compute_screen_scale((width, height), &screens);
            (
                ((width as f64 * scale).round() as i32).max(1),
                ((height as f64 * scale).round() as i32).max(1),
            )
        } else {
            compute_cover_size((width, height), &screens)
        };
        let visible_size = compute_visible_size(size, &screens);
        let sigma = sigma.map(|sigma| sigma / compute_screen_scale(visible_size, &screens));
        let shrink_factor = sigma.map_or(1.0, |sigma| {
            (sigma / BLUR_PIXELS_PER_SIGMA)
                .floor()
                .clamp(1.0, BLUR_MAX_SHRINK)
        });
        let shrink_size = |(width, height): (i32, i32)| {
            (
                ((width as f64 / shrink_factor).round() as i32).max(1),
                ((height as f64 / shrink_factor).round() as i32).max(1),
            )
        };
        let (decode_width, decode_height) = shrink_size(size);
        let pixbuf = Pixbuf::from_file_at_scale(&path, decode_width, decode_height, false).ok()?;
        let measurement = measurer(&pixbuf);
        let crop = cover(&pixbuf, shrink_size(visible_size))?;
        drop(pixbuf);
        let (width, height, stride, alpha, bytes) = pixels(&crop);
        let Some(sigma) = sigma else {
            return Some((
                (width, height, stride, alpha, bytes),
                visible_size,
                measurement,
            ));
        };
        let mut data = bytes.to_vec();
        drop(bytes);
        drop(crop);
        gaussian_blur(
            &mut data,
            (width as usize, height as usize),
            stride,
            if alpha { 4 } else { 3 },
            sigma / shrink_factor,
        );
        let blurred = (width, height, stride, alpha, glib::Bytes::from_owned(data));
        Some((blurred, visible_size, measurement))
    })
    .await
    .ok()
    .flatten()
    .map(|(pixels, visible_size, measurement)| (upload(pixels), visible_size, measurement))
}

fn compute_visible_size((width, height): (i32, i32), screens: &[(i32, i32)]) -> (i32, i32) {
    screens
        .iter()
        .map(|&(screen_width, screen_height)| {
            let scale =
                (screen_width as f64 / width as f64).max(screen_height as f64 / height as f64);
            (
                ((screen_width as f64 / scale).round() as i32).clamp(1, width),
                ((screen_height as f64 / scale).round() as i32).clamp(1, height),
            )
        })
        .fold(
            (1, 1),
            |(max_width, max_height), (visible_width, visible_height)| {
                (max_width.max(visible_width), max_height.max(visible_height))
            },
        )
}

fn compute_screen_scale((width, height): (i32, i32), screens: &[(i32, i32)]) -> f64 {
    screens
        .iter()
        .map(|&(screen_width, screen_height)| {
            (screen_width as f64 / width as f64).max(screen_height as f64 / height as f64)
        })
        .fold(f64::MIN_POSITIVE, f64::max)
}

pub async fn cover_texture(path: PathBuf, size: (i32, i32)) -> Option<gdk::Texture> {
    let pixels = gio::spawn_blocking(move || {
        let pixbuf = Pixbuf::from_file(&path).ok()?;
        Some(pixels(&cover(&pixbuf, size)?))
    })
    .await
    .ok()
    .flatten()?;
    Some(upload(pixels))
}

fn compute_cover_size((width, height): (i32, i32), sizes: &[(i32, i32)]) -> (i32, i32) {
    let scale = sizes
        .iter()
        .map(|&(wanted_width, wanted_height)| {
            (wanted_width as f64 / width as f64).max(wanted_height as f64 / height as f64)
        })
        .fold(0.0, f64::max)
        .min(1.0);
    (
        ((width as f64 * scale).round() as i32).max(1),
        ((height as f64 * scale).round() as i32).max(1),
    )
}

fn cover(pixbuf: &Pixbuf, (width, height): (i32, i32)) -> Option<Pixbuf> {
    let scale = (width as f64 / pixbuf.width() as f64).max(height as f64 / pixbuf.height() as f64);
    let crop_width = ((width as f64 / scale).round() as i32).min(pixbuf.width());
    let crop_height = ((height as f64 / scale).round() as i32).min(pixbuf.height());
    let crop = pixbuf.new_subpixbuf(
        (pixbuf.width() - crop_width) / 2,
        (pixbuf.height() - crop_height) / 2,
        crop_width,
        crop_height,
    );
    crop.scale_simple(width, height, InterpType::Bilinear)
}

fn pixels(pixbuf: &Pixbuf) -> Pixels {
    (
        pixbuf.width(),
        pixbuf.height(),
        pixbuf.rowstride() as usize,
        pixbuf.has_alpha(),
        pixbuf.read_pixel_bytes(),
    )
}

fn upload((width, height, stride, alpha, pixels): Pixels) -> gdk::Texture {
    let format = if alpha {
        gdk::MemoryFormat::R8g8b8a8
    } else {
        gdk::MemoryFormat::R8g8b8
    };
    gdk::MemoryTexture::new(width, height, format, &pixels, stride).upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_boxes_add_up_to_the_gaussian_variance() {
        for sigma in [2.0, 5.6, 14.0] {
            let variance: f64 = box_sizes(sigma)
                .iter()
                .map(|&size| ((size * size) as f64 - 1.0) / 12.0)
                .sum();
            assert!(
                (variance.sqrt() - sigma).abs() < sigma * 0.1,
                "{sigma}: {variance}"
            );
        }
    }

    #[test]
    fn a_cover_decodes_just_large_enough_to_fill_every_size() {
        let sizes = [(420, 140), (100, 100)];
        assert_eq!(compute_cover_size((6600, 3600), &sizes), (420, 229));
        assert_eq!(compute_cover_size((300, 3000), &sizes), (300, 3000));
        assert_eq!(compute_cover_size((3000, 300), &sizes), (1400, 140));
    }

    #[test]
    fn an_encoded_image_becomes_a_texture_that_fills_the_size() {
        let pixbuf = Pixbuf::new(gtk4::gdk_pixbuf::Colorspace::Rgb, false, 8, 400, 200).unwrap();
        pixbuf.fill(0x3366_99ff);
        let png = pixbuf.save_to_bufferv("png", &[]).unwrap();
        let context = glib::MainContext::new();
        let decoded_image = decode_cover(&png, &[(50, 50)]).unwrap();
        assert_eq!((decoded_image.width(), decoded_image.height()), (100, 50));
        let texture = context
            .block_on(cover_texture_from_bytes(png.clone(), (50, 50)))
            .unwrap();
        assert_eq!((texture.width(), texture.height()), (50, 50));
        for bytes in [b"<html>404</html>".to_vec(), png[..40].to_vec(), Vec::new()] {
            assert!(
                context
                    .block_on(cover_texture_from_bytes(bytes, (50, 50)))
                    .is_none()
            );
        }
    }

    #[test]
    fn a_shared_cover_keeps_only_what_some_screen_shows() {
        let cases = [
            ((2560, 1440), vec![(2560, 1440)], (2560, 1440)),
            ((2560, 5120), vec![(2560, 1440)], (2560, 1440)),
            ((2880, 1440), vec![(1920, 1080), (2560, 1440)], (2560, 1440)),
            ((3000, 2000), vec![(2560, 1440), (1440, 2560)], (3000, 2000)),
            ((1280, 720), vec![(2560, 1440)], (1280, 720)),
        ];
        for (size, screens, visible_size) in cases {
            assert_eq!(
                compute_visible_size(size, &screens),
                visible_size,
                "{size:?} {screens:?}"
            );
        }
    }

    #[test]
    fn a_shared_cover_blurs_for_the_screen_that_enlarges_it_most() {
        let cases = [
            ((2560, 1440), vec![(2560, 1440)], 1.0),
            ((1280, 720), vec![(2560, 1440)], 2.0),
            ((2560, 1440), vec![(1920, 1080), (2560, 1440)], 1.0),
        ];
        for (visible_size, screens, screen_scale) in cases {
            assert_eq!(
                compute_screen_scale(visible_size, &screens),
                screen_scale,
                "{visible_size:?} {screens:?}"
            );
        }
    }

    #[test]
    fn blur_keeps_a_flat_image_and_spreads_a_point_evenly() {
        let (width, height) = (21, 21);
        let mut flat = vec![90u8; width * height * 3];
        gaussian_blur(&mut flat, (width, height), width * 3, 3, 3.0);
        assert!(flat.iter().all(|&value| value == 90));

        let mut spread = vec![0u8; width * height];
        spread[10 * width + 10] = 255;
        gaussian_blur(&mut spread, (width, height), width, 1, 1.5);
        let at = |x: usize, y: usize| spread[y * width + x];
        assert!(at(10, 10) > at(11, 10) && at(11, 10) > at(12, 10));
        assert_eq!(at(9, 10), at(11, 10));
        assert_eq!(at(10, 9), at(10, 11));
        assert_eq!(at(9, 10), at(10, 9));
    }
}
