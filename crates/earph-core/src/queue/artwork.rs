// ABOUTME: Encodes bounded display artwork from decoded RGB or RGBA pixels.
// ABOUTME: Streams rows into a capped buffer and omits source file metadata.
use super::TrackCover;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::{self, Write};

struct DetailBuffer(Vec<u8>);

impl Write for DetailBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // Count one overflow byte. The encoder can still finish its stream cleanly.
        let keep = bytes
            .len()
            .min(TrackCover::MAX_DETAIL_BYTES + 1 - self.0.len());
        self.0.extend_from_slice(&bytes[..keep]);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl TrackCover {
    /// Attach straight RGB8 or RGBA8 display pixels if their PNG fits the cover read.
    pub fn with_detail_pixels(mut self, pixels: &[u8], width: u32, height: u32) -> Self {
        self.detail_png = encode_detail(pixels, width, height);
        self
    }
}

fn encode_detail(pixels: &[u8], width: u32, height: u32) -> Option<String> {
    let range = 1..=TrackCover::MAX_DETAIL_SIDE;
    if !range.contains(&width) || !range.contains(&height) {
        return None;
    }
    let count = (width * height) as usize;
    let color = match pixels.len() {
        len if len == count * 3 => png::ColorType::Rgb,
        len if len == count * 4 => png::ColorType::Rgba,
        _ => return None,
    };
    let mut buffer = DetailBuffer(Vec::with_capacity(TrackCover::MAX_DETAIL_BYTES + 1));
    let mut encoder = png::Encoder::new(&mut buffer, width, height);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fastest);
    let mut image = encoder.write_header().ok()?;
    let mut stream = image.stream_writer_with_size(8192).ok()?;
    stream.write_all(pixels).ok()?;
    stream.finish().ok()?;
    image.finish().ok()?;
    (buffer.0.len() <= TrackCover::MAX_DETAIL_BYTES).then(|| STANDARD.encode(buffer.0))
}
