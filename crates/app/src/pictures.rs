//! Pictures people upload. They are always drawn again from their dots, never passed on as they
//! came, so nothing hidden in a file reaches anyone else.

use crate::error::{Fail, Res};
use image::{DynamicImage, ImageFormat, ImageReader, Limits, imageops::FilterType};
use std::io::Cursor;

/// The largest file, in bytes.
pub const MOST: usize = 5 << 20;

pub fn read(body: &[u8]) -> Res<DynamicImage> {
    let no = |e: String| Fail::bad("That picture couldn't be read. Use a PNG, JPEG or WebP file of up to 5 MB.").detail(e);
    if body.len() > MOST {
        return Err(no("too large".into()));
    }
    let mut r = ImageReader::new(Cursor::new(body)).with_guessed_format().map_err(|e| no(e.to_string()))?;
    // A tiny file can claim to be enormous once unpacked.
    let mut limits = Limits::default();
    (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(8_000), Some(8_000), Some(200 << 20));
    r.limits(limits);
    r.decode().map_err(|e| no(e.to_string()))
}

pub fn webp(i: &DynamicImage) -> Res<Vec<u8>> {
    let mut out = Cursor::new(vec![]);
    i.to_rgba8().write_to(&mut out, ImageFormat::WebP).map_err(|e| Fail::new(500, "The picture couldn't be saved.").detail(e))?;
    Ok(out.into_inner())
}

pub fn avatar(body: &[u8]) -> Res<Vec<u8>> {
    webp(&read(body)?.resize_to_fill(256, 256, FilterType::Lanczos3))
}
