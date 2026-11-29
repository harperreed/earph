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
const PIXELS: usize = TrackCover::SIDE as usize * TrackCover::SIDE as usize;
const RGBA_BYTES: usize = PIXELS * 4;
const COVER_TEXT_BYTES: usize = RGBA_BYTES.div_ceil(3) * 4;
/// Reserve the encoded transfer, PNG workspace, a 16-bit decode, RGBA conversion,
/// and three thumbnails for current, pending and the last published observation.
pub const MEMORY_BYTES: usize =
    MAX_IMAGE + DECODE_BYTES + PIXELS * 8 + RGBA_BYTES + 3 * COVER_TEXT_BYTES + 32 * 1024;

/// The one display format that this player requests and accepts.
pub fn channel_state() -> Value {
    json!({"channels": [{"source": "album", "format": "png", "width": TrackCover::SIDE, "height": TrackCover::SIDE}]})
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArtworkError;

struct Transfer {
    at: i64,
    remaining: usize,
    // Keep counting an oversized or stale transfer to preserve the stream framing.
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
    displayed: Option<Display>,
    track_start: Option<i64>,
}

impl ArtworkReceiver {
    pub fn start(&mut self, config: &Value) -> Result<(), ArtworkError> {
        let channels = config["channels"].as_array().ok_or(ArtworkError)?;
        let channel = channels.first().ok_or(ArtworkError)?;
        if channels.len() > 4
            || channels[1..].iter().any(|other| other["source"] != "none")
            || channel["source"] != "album"
            || channel["format"] != "png"
            || channel["width"].as_u64() != Some(u64::from(TrackCover::SIDE))
            || channel["height"].as_u64() != Some(u64::from(TrackCover::SIDE))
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

    pub fn track_changed(&mut self, at: i64) {
        self.track_start = Some(at);
        if self.displayed.as_ref().is_some_and(|image| image.at < at) {
            self.displayed = None;
        }
        if self.pending.as_ref().is_some_and(|image| image.at < at) {
            self.pending = None;
        }
        if let Some(transfer) = self.transfer.as_mut().filter(|transfer| transfer.at < at) {
            transfer.data = None;
        }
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
                    self.schedule(at, None);
                } else {
                    let keep =
                        size <= MAX_IMAGE && self.track_start.is_none_or(|start| at >= start);
                    self.transfer = Some(Transfer {
                        at,
                        remaining: size,
                        data: keep.then(|| Vec::with_capacity(size)),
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
                    let cover = transfer.data.as_deref().and_then(decode).map(Arc::new);
                    self.schedule(transfer.at, cover);
                }
            }
            _ => return Err(ArtworkError),
        }
        Ok(())
    }

    fn schedule(&mut self, at: i64, cover: Option<Arc<TrackCover>>) {
        if self.track_start.is_none_or(|start| at >= start) {
            self.pending = Some(Display { at, cover });
        }
    }

    pub fn advance(&mut self, server_now_us: i64) {
        if self
            .pending
            .as_ref()
            .is_some_and(|image| image.at <= server_now_us)
        {
            self.displayed = self.pending.take();
        }
    }

    pub fn current(&self) -> Option<&Arc<TrackCover>> {
        self.displayed.as_ref()?.cover.as_ref()
    }
}

fn decode(bytes: &[u8]) -> Option<TrackCover> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let side = u32::from(TrackCover::SIDE);
    let mut limits = Limits::default();
    limits.max_image_width = Some(side);
    limits.max_image_height = Some(side);
    limits.max_alloc = Some(DECODE_BYTES as u64);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    if image.width() != side || image.height() != side {
        return None;
    }
    TrackCover::from_pixels(TrackCover::SIDE, TrackCover::SIDE, &image.into_rgba8())
}
