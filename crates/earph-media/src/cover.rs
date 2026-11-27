// ABOUTME: Reads one small embedded JPEG or PNG on the local decoder thread.
// ABOUTME: Bounds encoded bytes, image dimensions and decoding before publishing thumbnail pixels.
use earph_core::queue::TrackCover;
use image::{GenericImageView, ImageFormat, ImageReader, Limits};
use std::io::Cursor;
use symphonia::core::meta::{StandardVisualKey, Visual};

const MAX_ENCODED: usize = 256 * 1024;
const MAX_INPUT_SIDE: u32 = 1024;

pub(super) fn select(selected: &mut Option<(u8, Box<[u8]>)>, visuals: &[Visual], track: bool) {
    for visual in visuals {
        let rank = match visual.usage {
            Some(StandardVisualKey::FrontCover) => 2,
            None | Some(StandardVisualKey::Other) => 0,
            _ => continue,
        } + u8::from(track);
        if selected.as_ref().is_some_and(|(prior, _)| *prior >= rank)
            || visual.data.len() > MAX_ENCODED
            || !matches!(
                image::guess_format(&visual.data),
                Ok(ImageFormat::Png | ImageFormat::Jpeg)
            )
        {
            continue;
        }
        *selected = Some((rank, visual.data.clone()));
    }
}

pub(super) fn thumbnail(bytes: &[u8]) -> Option<TrackCover> {
    let format = image::guess_format(bytes).ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_INPUT_SIDE);
    limits.max_image_height = Some(MAX_INPUT_SIDE);
    limits.max_alloc = Some(2 * 1024 * 1024);
    let mut source = ImageReader::with_format(Cursor::new(bytes), format);
    source.limits(limits);
    let image = source.decode().ok()?;
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let side = u32::from(TrackCover::SIDE);
    let extent = width.max(height).max(side);
    let w = (width * side / extent).max(1);
    let h = (height * side / extent).max(1);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&image.get_pixel(x * width / w, y * height / h).0);
        }
    }
    TrackCover::from_pixels(w as u16, h as u16, &rgba)
}
