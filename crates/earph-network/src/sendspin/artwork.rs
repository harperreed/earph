// ABOUTME: Receives one negotiated album-art channel on an authenticated Sendspin connection.
// ABOUTME: Bounds in-memory PNG decoding and displays completed artwork on the server clock.
use earph_core::queue::TrackCover;
use image::{ImageFormat, ImageReader, Limits};
use serde_json::{Value, json};
use std::{io::Cursor, sync::Arc};

const CHANNEL: u8 = 8;
const MAX_MESSAGE: usize = 65_519;
const MAX_IMAGE: usize = 256 * 1024;
const DECODE_BYTES: usize = 512 * 1024;
const DISPLAY_SIDE: u32 = 256;
const THUMBNAIL_BYTES: usize = TrackCover::SIDE as usize * TrackCover::SIDE as usize * 4;
const COVER_TEXT_BYTES: usize =
    (THUMBNAIL_BYTES.div_ceil(3) + TrackCover::MAX_DETAIL_BYTES.div_ceil(3)) * 4;
// Decoding holds the transfer, the PNG reader and at most one 16-bit RGBA image.
// The reader and transfer drop before thumbnailing and encoding begin.
const DECODE_PEAK: usize =
    MAX_IMAGE + DECODE_BYTES + DISPLAY_SIDE as usize * DISPLAY_SIDE as usize * 8;
const ENCODE_PEAK: usize =
    DISPLAY_SIDE as usize * DISPLAY_SIDE as usize * 4 + TrackCover::MAX_DETAIL_BYTES + 64 * 1024;
const _: () = assert!(ENCODE_PEAK <= DECODE_PEAK);
/// Charge the transfer workspace and the current, scheduled and last published covers.
pub const MEMORY_BYTES: usize = DECODE_PEAK + 3 * COVER_TEXT_BYTES + 32 * 1024;

/// The one display format that this player requests and accepts.
pub fn channel_state() -> Value {
    json!({"channels": [{"source": "album", "format": "png", "width": DISPLAY_SIDE, "height": DISPLAY_SIDE}]})
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArtworkError;

struct Transfer {
    at: i64,
    remaining: usize,
    // Keep counting an oversized transfer to preserve the stream framing.
    data: Option<Vec<u8>>,
}

struct Display {
    at: i64,
    cover: Option<Arc<TrackCover>>,
}

#[derive(Default)]
pub struct ArtworkReceiver {
    active: bool,
    transfer: Option<Transfer>,
    pending: Option<Display>,
    displayed: Option<Arc<TrackCover>>,
}

impl ArtworkReceiver {
    pub fn start(&mut self, config: &Value) -> Result<(), ArtworkError> {
        let channels = config["channels"].as_array().ok_or(ArtworkError)?;
        let channel = channels.first().ok_or(ArtworkError)?;
        if channels.len() > 4
            || channels[1..].iter().any(|other| other["source"] != "none")
            || channel["source"] != "album"
            || channel["format"] != "png"
            || channel["width"].as_u64() != Some(u64::from(DISPLAY_SIDE))
            || channel["height"].as_u64() != Some(u64::from(DISPLAY_SIDE))
        {
            return Err(ArtworkError);
        }
        self.active = true;
        Ok(())
    }

    pub fn end(&mut self) -> Result<(), ArtworkError> {
        if self.transfer.is_some() {
            return Err(ArtworkError);
        }
        *self = Self::default();
        Ok(())
    }

    pub fn receive(&mut self, id: u8, body: &[u8]) -> Result<(), ArtworkError> {
        if !self.active || id != CHANNEL || body.len() >= MAX_MESSAGE {
            return Err(ArtworkError);
        }
        match body {
            [1] => {
                self.transfer = None;
                self.pending = None;
            }
            [2, header @ ..] if header.len() == 12 && self.transfer.is_none() => {
                let at = i64::from_be_bytes(header[..8].try_into().unwrap());
                let size = u32::from_be_bytes(header[8..].try_into().unwrap()) as usize;
                self.pending = None;
                if size == 0 {
                    self.pending = Some(Display { at, cover: None });
                } else {
                    self.transfer = Some(Transfer {
                        at,
                        remaining: size,
                        data: (size <= MAX_IMAGE).then(|| Vec::with_capacity(size)),
                    });
                }
            }
            [0, bytes @ ..] => {
                let transfer = self.transfer.as_mut().ok_or(ArtworkError)?;
                transfer.remaining = transfer
                    .remaining
                    .checked_sub(bytes.len())
                    .ok_or(ArtworkError)?;
                if let Some(data) = &mut transfer.data {
                    data.extend_from_slice(bytes);
                }
                if transfer.remaining == 0 {
                    let transfer = self.transfer.take().unwrap();
                    let cover = transfer.data.and_then(decode).map(Arc::new);
                    self.pending = Some(Display {
                        at: transfer.at,
                        cover,
                    });
                }
            }
            _ => return Err(ArtworkError),
        }
        Ok(())
    }

    pub fn advance(&mut self, server_now_us: i64) {
        if self
            .pending
            .as_ref()
            .is_some_and(|image| image.at <= server_now_us)
        {
            self.displayed = self.pending.take().and_then(|image| image.cover);
        }
    }

    pub fn current(&self) -> Option<&Arc<TrackCover>> {
        self.displayed.as_ref()
    }
}

fn decode(bytes: Vec<u8>) -> Option<TrackCover> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(DISPLAY_SIDE);
    limits.max_image_height = Some(DISPLAY_SIDE);
    limits.max_alloc = Some(DECODE_BYTES as u64);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    if image.width() != DISPLAY_SIDE || image.height() != DISPLAY_SIDE {
        return None;
    }
    let thumbnail = image.thumbnail_exact(u32::from(TrackCover::SIDE), u32::from(TrackCover::SIDE));
    let cover =
        TrackCover::from_pixels(TrackCover::SIDE, TrackCover::SIDE, &thumbnail.into_rgba8())?;
    // Encode only decoded pixels so source metadata cannot enter the cover response.
    let pixels = if image.color().has_alpha() {
        image.into_rgba8().into_raw()
    } else {
        image.into_rgb8().into_raw()
    };
    Some(cover.with_detail_pixels(&pixels, DISPLAY_SIDE, DISPLAY_SIDE))
}
