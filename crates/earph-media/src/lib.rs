// ABOUTME: Reads local lossless audio without modifying original files.
// ABOUTME: Preserves integer samples at the worker-to-engine boundary.
#![forbid(unsafe_code)]
mod admission;
mod cover;
pub use admission::is_dsd;
pub mod cli_io;
pub mod correction_text;
pub mod dsd;
mod fir;
mod fir_manifest;
mod labels;
mod pcm;
mod render;
mod streaming_flac;
pub use earph_core::queue::LocalTrackLabels;
use earph_core::{
    EngineError, ErrorCode,
    audio::{BlockHeader, ChannelLayout, PcmBlock, PcmFormat, PcmRepresentation, TimeDomain},
    ids::Epochs,
};
pub use fir::{FirCorrection, MAX_FIR_WAV_BYTES, decode_fir_wav, read_fir_file, read_fir_source};
pub use fir_manifest::{FirCorrectionManifest, MAX_FIR_MANIFEST_BYTES, read_fir_manifest};
pub use pcm::DecodedPcmFrame;
use pcm::PcmState;
pub use render::{RenderReport, render};
use std::path::Path;
pub use streaming_flac::StreamingFlac;
use symphonia::core::{
    codecs::audio::AudioDecoder,
    common::Limit,
    formats::{FormatReader, SeekMode, SeekTo, TrackType, probe::Hint},
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
    units::{TimeBase, Timestamp},
};

const INVALID: EngineError = EngineError::new(
    ErrorCode::AssetInvalid,
    "local media is missing, corrupt, or incomplete",
);
const UNSUPPORTED: EngineError = EngineError::new(
    ErrorCode::FormatUnsupported,
    "Earph can't play this audio format.",
);
const BUDGET: EngineError = EngineError::new(
    ErrorCode::ResourceBudgetExceeded,
    "local media packet budget exceeded",
);
const MAX_FRAMES: usize = 65536;
const MAX_TAG_BYTES: usize = 64 * 1024;

/// A worker-side reader. Never call this API from an output callback.
pub struct LocalFile {
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    track_labels: LocalTrackLabels,
    cover: Option<earph_core::queue::TrackCover>,
    pcm: PcmState,
    epochs: Epochs,
    pending: Option<PcmBlock>,
    state: ReadState,
}

#[derive(Clone, Copy)]
enum ReadState {
    Reading,
    SeekedEnd,
    Ended,
    Failed,
}

impl LocalFile {
    pub fn open(path: &Path, epochs: Epochs) -> Result<Self, EngineError> {
        let (file, wave_labels) = admission::open(path)?;
        Self::decode_source(Box::new(file), wave_labels, epochs)
    }

    /// Decode an embedded fixture with the same container limits as a local file.
    pub fn from_embedded(bytes: &'static [u8], epochs: Epochs) -> Result<Self, EngineError> {
        let mut source = std::io::Cursor::new(bytes);
        let labels = admission::admit(&mut source, bytes.len() as u64)?;
        Self::decode_source(Box::new(source), labels, epochs)
    }

    fn decode_source(
        source: Box<dyn MediaSource>,
        wave_labels: LocalTrackLabels,
        epochs: Epochs,
    ) -> Result<Self, EngineError> {
        let stream = MediaSourceStream::new(source, Default::default());
        let metadata = MetadataOptions::default()
            .limit_tag_bytes(Limit::Maximum(MAX_TAG_BYTES))
            .limit_visual_bytes(Limit::Maximum(0));
        let mut reader = symphonia::default::get_probe()
            .probe(&Hint::new(), stream, Default::default(), metadata)
            .map_err(|_| UNSUPPORTED)?;
        let track = reader.default_track(TrackType::Audio).ok_or(UNSUPPORTED)?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or(UNSUPPORTED)?;
        let rate = params.sample_rate.ok_or(UNSUPPORTED)?;
        let channels = match params.channels.as_ref().ok_or(UNSUPPORTED)?.count() {
            1 => ChannelLayout::Mono,
            2 => ChannelLayout::Stereo,
            _ => {
                return Err(EngineError::new(
                    ErrorCode::FormatUnsupported,
                    "Earph can't play this channel layout. Choose a mono or stereo version of this track.",
                ));
            }
        };
        let representation = match params.bits_per_sample {
            Some(16) => PcmRepresentation::Signed16,
            Some(24) => PcmRepresentation::Signed24,
            Some(32) => PcmRepresentation::Signed32,
            Some(_) => {
                return Err(EngineError::new(
                    ErrorCode::FormatUnsupported,
                    "Earph plays integer audio with 16, 24 or 32 bits per sample.",
                ));
            }
            None => return Err(UNSUPPORTED),
        };
        let format = PcmFormat::new(rate, channels, representation)?;
        let total_frames = track.num_frames.ok_or(UNSUPPORTED)?;
        if total_frames > i64::MAX as u64
            || track.start_ts != Timestamp::ZERO
            || track.time_base != TimeBase::try_new(1, rate)
        {
            return Err(UNSUPPORTED);
        }
        if params
            .max_frames_per_packet
            .is_some_and(|n| n > MAX_FRAMES as u64)
            || params.extra_data.as_ref().is_some_and(|b| b.len() > 65536)
        {
            return Err(BUDGET);
        }
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &Default::default())
            .map_err(|_| UNSUPPORTED)?;
        let track_id = track.id;
        let (track_labels, cover) = labels::read(reader.metadata(), track_id, wave_labels);
        let mut file = Self {
            reader,
            decoder,
            track_id,
            track_labels,
            cover,
            pcm: PcmState::new(format, Some(total_frames)),
            epochs,
            pending: None,
            state: ReadState::Reading,
        };
        file.pending = file.decode_block()?;
        Ok(file)
    }
    pub fn take_cover(&mut self) -> Option<earph_core::queue::TrackCover> {
        self.cover.take()
    }

    pub fn track_labels(&self) -> &LocalTrackLabels {
        &self.track_labels
    }
    pub fn format(&self) -> PcmFormat {
        self.pcm.format
    }
    pub fn total_frames(&self) -> u64 {
        self.pcm
            .total_frames
            .expect("local files require known duration")
    }
    pub fn next_block(&mut self) -> Result<Option<PcmBlock>, EngineError> {
        if let Some(block) = self.pending.take() {
            return Ok(Some(block));
        }
        match self.state {
            ReadState::Failed => return Err(INVALID),
            ReadState::SeekedEnd | ReadState::Ended => return Ok(None),
            ReadState::Reading => {}
        }
        let result = self.decode_block();
        if result.is_err() {
            self.state = ReadState::Failed;
        }
        result
    }
    pub fn seek(&mut self, frame: u64, epochs: Epochs) -> Result<(), EngineError> {
        if frame > self.total_frames() {
            return Err(INVALID);
        }
        if matches!(self.state, ReadState::Failed) {
            return Err(INVALID);
        }
        // A failed native seek may have changed reader state. Never expose the old pending block.
        self.pending = None;
        self.state = ReadState::Failed;
        let actual = if frame < self.total_frames() {
            let from = self.pcm.seek_from(frame);
            let result = self
                .reader
                .seek(
                    SeekMode::Accurate,
                    SeekTo::Timestamp {
                        ts: Timestamp::new(from as i64),
                        track_id: self.track_id,
                    },
                )
                .map_err(|_| INVALID)?;
            let actual = u64::try_from(result.actual_ts.get()).map_err(|_| INVALID)?;
            if actual > from {
                return Err(INVALID);
            }
            actual
        } else {
            frame
        };
        self.decoder.reset();
        self.pcm.reset_seek(actual, frame);
        self.epochs = epochs;
        self.state = if frame == self.total_frames() {
            ReadState::SeekedEnd
        } else {
            ReadState::Reading
        };
        Ok(())
    }
    fn decode_block(&mut self) -> Result<Option<PcmBlock>, EngineError> {
        let frame = loop {
            if self.pcm.position == self.total_frames() {
                if self.reader.next_packet().map_err(|_| INVALID)?.is_some() {
                    return Err(INVALID);
                }
                self.state = ReadState::Ended;
                break self.pcm.finish()?;
            }
            let packet = self
                .reader
                .next_packet()
                .map_err(|_| INVALID)?
                .ok_or(INVALID)?;
            if packet.track_id != self.track_id {
                return Err(UNSUPPORTED);
            }
            if packet.data.len() > 1024 * 1024 || packet.block_dur().get() > MAX_FRAMES as u64 {
                return Err(BUDGET);
            }
            if packet.pts.get() != self.pcm.position as i64 {
                return Err(INVALID);
            }
            let audio = self.decoder.decode(&packet).map_err(|_| INVALID)?;
            if let Some(frame) = self.pcm.convert(audio)? {
                break Some(frame);
            }
        };
        frame
            .map(|frame| {
                PcmBlock::new(
                    BlockHeader {
                        epochs: self.epochs,
                        sequence: frame.sequence(),
                        frame_position: frame.frame_position(),
                        frame_count: frame.frame_count(),
                        format: self.pcm.format,
                        time_domain: TimeDomain::LocalFrames,
                    },
                    frame.into_samples(),
                )
            })
            .transpose()
    }
}
