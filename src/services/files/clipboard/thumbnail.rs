use gtk4::gdk_pixbuf::{InterpType, Pixbuf};
use std::io::{self, Write};
use std::path::Path;

use crate::services::files::encryption::{
    SegmentStream, create_private_file, create_private_folder,
};

const MAX_WIDTH: i32 = 720;
const MAX_HEIGHT: i32 = 280;
const MAX_PIXEL_COUNT: u64 = 64_000_000;
const PNG_START: &[u8; 16] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

#[derive(Default)]
pub struct Thumbnail {
    pub image_size: Option<(u32, u32)>,
    pub png: Option<Vec<u8>>,
}

struct ScratchFile<'a>(&'a Path);

impl Drop for ScratchFile<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0);
    }
}

// PixbufLoader and from_file_at_scale are not used here: with glycin they spool the image, unencrypted, into
// the temporary folder, which may be on a disk.
pub fn create(mut image: SegmentStream<'_>, scratch_path: &Path) -> io::Result<Thumbnail> {
    let Some(chunk) = image.next_chunk()? else {
        return Ok(Thumbnail::default());
    };
    if let Some((width, height)) = parse_png_size(chunk)
        && u64::from(width) * u64::from(height) > MAX_PIXEL_COUNT
    {
        return Ok(Thumbnail {
            image_size: Some((width, height)),
            png: None,
        });
    }
    if let Some(folder) = scratch_path.parent() {
        create_private_folder(folder)?;
    }
    let mut file = create_private_file(scratch_path)?;
    let _scratch_file = ScratchFile(scratch_path);
    file.write_all(chunk)?;
    while let Some(chunk) = image.next_chunk()? {
        file.write_all(chunk)?;
    }
    let Some(pixbuf) = Pixbuf::from_file(scratch_path)
        .ok()
        .and_then(|pixbuf| pixbuf.apply_embedded_orientation())
    else {
        return Ok(Thumbnail::default());
    };
    let (width, height) = (pixbuf.width(), pixbuf.height());
    let (scaled_width, scaled_height) = fit(width, height);
    let png = pixbuf
        .scale_simple(scaled_width, scaled_height, InterpType::Bilinear)
        .and_then(|scaled_pixbuf| scaled_pixbuf.save_to_bufferv("png", &[]).ok());
    Ok(Thumbnail {
        image_size: u32::try_from(width).ok().zip(u32::try_from(height).ok()),
        png,
    })
}

fn parse_png_size(start: &[u8]) -> Option<(u32, u32)> {
    let (width, rest) = start.strip_prefix(PNG_START)?.split_first_chunk::<4>()?;
    let height = rest.first_chunk::<4>()?;
    Some((u32::from_be_bytes(*width), u32::from_be_bytes(*height)))
}

fn fit(width: i32, height: i32) -> (i32, i32) {
    let scale = (f64::from(MAX_WIDTH) / f64::from(width))
        .min(f64::from(MAX_HEIGHT) / f64::from(height))
        .min(1.0);
    let shrink = |length: i32| ((f64::from(length) * scale).round() as i32).max(1);
    (shrink(width), shrink(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_is_shrunk_into_the_preview_and_never_enlarged() {
        assert_eq!(fit(100, 50), (100, 50));
        assert_eq!(fit(3840, 2160), (498, 280));
        assert_eq!(fit(10_000, 10), (720, 1));
    }
}
