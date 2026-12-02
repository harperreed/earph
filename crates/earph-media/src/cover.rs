// ABOUTME: Reads one small embedded JPEG or PNG on the local decoder thread.
// ABOUTME: Publishes a filtered thumbnail and a bounded detail image containing only decoded pixels.
use earph_core::queue::TrackCover;
use image::{DynamicImage, ImageFormat, ImageReader, Limits};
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

pub(super) fn decode(bytes: &[u8]) -> Option<TrackCover> {
    let format = image::guess_format(bytes).ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_INPUT_SIDE);
    limits.max_image_height = Some(MAX_INPUT_SIDE);
    limits.max_alloc = Some(2 * 1024 * 1024);
    let mut source = ImageReader::with_format(Cursor::new(bytes), format);
    source.limits(limits);
    let image = source.decode().ok()?;
    let long_edge = image.width().max(image.height());
    let thumb_side = u32::from(TrackCover::SIDE);
    if long_edge <= thumb_side {
        let rgba = image.into_rgba8();
        return TrackCover::from_pixels(rgba.width() as u16, rgba.height() as u16, &rgba);
    }

    let rgba = image.thumbnail(thumb_side, thumb_side).into_rgba8();
    let mut cover = TrackCover::from_pixels(rgba.width() as u16, rgba.height() as u16, &rgba)?;
    let mut detail = if long_edge > TrackCover::MAX_DETAIL_SIDE {
        image.thumbnail(TrackCover::MAX_DETAIL_SIDE, TrackCover::MAX_DETAIL_SIDE)
    } else {
        image
    };
    detail = if detail.color().has_alpha() {
        DynamicImage::ImageRgba8(detail.into_rgba8())
    } else {
        DynamicImage::ImageRgb8(detail.into_rgb8())
    };
    loop {
        cover = cover.with_detail_pixels(detail.as_bytes(), detail.width(), detail.height());
        let next_side = detail.width().max(detail.height()) / 2;
        if cover.detail_png.is_some() || next_side <= thumb_side {
            return Some(cover);
        }
        detail = detail.thumbnail(next_side, next_side);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};

    #[test]
    fn detailed_photo_fits_the_reply_without_dropping_to_the_thumbnail() {
        let mut noise = 17_u32;
        let photo = image::RgbImage::from_fn(680, 680, |_, _| {
            image::Rgb(std::array::from_fn(|_| {
                noise ^= noise << 13;
                noise ^= noise >> 17;
                noise ^= noise << 5;
                noise as u8
            }))
        });
        let mut embedded = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut embedded, 30)
            .encode_image(&photo)
            .unwrap();
        assert!(embedded.len() <= MAX_ENCODED);
        let cover = decode(&embedded).unwrap();
        let png = STANDARD.decode(cover.detail_png.unwrap()).unwrap();
        assert!(png.len() <= TrackCover::MAX_DETAIL_BYTES);
        let detail = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();
        assert_eq!(detail.height(), detail.width());
        assert!((97..680).contains(&detail.width()));
    }

    #[test]
    fn album_detail_keeps_thin_lines_while_the_thumbnail_averages_them() {
        let stripes = image::GrayImage::from_fn(384, 192, |x, _| {
            image::Luma([if x % 2 == 0 { 0 } else { 255 }])
        });
        let mut embedded = Cursor::new(Vec::new());
        stripes.write_to(&mut embedded, ImageFormat::Png).unwrap();
        let mut bytes = embedded.into_inner();
        bytes.extend_from_slice(b"private trailing tag");
        let cover = decode(&bytes).unwrap();
        assert_eq!((cover.width, cover.height), (96, 48));
        assert!(
            cover
                .pixels()
                .unwrap()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|rgba| { (126..=129).contains(&rgba[0]) && rgba[3] == 255 }),
            "the thumbnail should average black and white stripes"
        );

        let wire = serde_json::to_value(cover).unwrap();
        let png = STANDARD
            .decode(wire["detail_png"].as_str().unwrap())
            .unwrap();
        assert!(!png.ends_with(b"private trailing tag"));
        let detail = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();
        assert_eq!(detail.into_luma8(), stripes);
    }
}
