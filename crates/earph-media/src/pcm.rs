// ABOUTME: Shares checked integer PCM conversion between file and stream readers.
// ABOUTME: Keeps decoded samples separate from engine publication identities.
use crate::{BUDGET, INVALID, MAX_FRAMES, UNSUPPORTED};
use earph_core::{
    EngineError, ErrorCode,
    audio::{PcmFormat, PcmRepresentation, PcmSamples},
};
use symphonia::core::audio::{Audio, GenericAudioBufferRef};

/// Decoded PCM before the engine assigns epochs or a clock domain.
#[derive(Debug)]
pub struct DecodedPcmFrame {
    format: PcmFormat,
    frame_position: u64,
    sequence: u64,
    frame_count: u64,
    samples: PcmSamples,
}
impl DecodedPcmFrame {
    pub fn format(&self) -> PcmFormat {
        self.format
    }
    pub fn frame_position(&self) -> u64 {
        self.frame_position
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn frame_count(&self) -> u64 {
        self.frame_count
    }
    pub fn samples(&self) -> &PcmSamples {
        &self.samples
    }
    pub fn into_samples(self) -> PcmSamples {
        self.samples
    }
}

const DOP_MARKERS: usize = 16;

pub(crate) struct PcmState {
    pub(crate) format: PcmFormat,
    pub(crate) total_frames: Option<u64>,
    pub(crate) position: u64,
    discard_until: u64,
    sequence: u64,
    held: Vec<i64>,
}
impl PcmState {
    pub(crate) fn new(format: PcmFormat, total_frames: Option<u64>) -> Self {
        Self {
            format,
            total_frames,
            position: 0,
            discard_until: 0,
            sequence: 0,
            held: Vec::new(),
        }
    }
    pub(crate) fn seek_from(&self, target: u64) -> u64 {
        if self.format.representation().bytes() >= 3 {
            target.saturating_sub((DOP_MARKERS - 1) as u64)
        } else {
            target
        }
    }
    pub(crate) fn reset_seek(&mut self, actual: u64, target: u64) {
        self.position = actual;
        self.discard_until = target;
        self.sequence = 0;
        self.held.clear();
    }
    /// Only a verified end of input can release an unconfirmed trailing marker run.
    pub(crate) fn finish(&mut self) -> Result<Option<DecodedPcmFrame>, EngineError> {
        let held = std::mem::take(&mut self.held);
        let start = self.position - (held.len() / self.format.channels().count()) as u64;
        self.frame(start, &held)
    }
    pub(crate) fn convert(
        &mut self,
        audio: GenericAudioBufferRef<'_>,
    ) -> Result<Option<DecodedPcmFrame>, EngineError> {
        let frames = audio.frames();
        let channels = self.format.channels().count();
        if frames == 0
            || frames > MAX_FRAMES
            || audio.spec().rate() != self.format.sample_rate_hz()
            || audio.num_planes() != channels
        {
            return Err(UNSUPPORTED);
        }
        let end = self
            .position
            .checked_add(frames as u64)
            .filter(|n| self.total_frames.is_none_or(|total| *n <= total))
            .filter(|n| *n <= i64::MAX as u64)
            .ok_or(INVALID)?;
        let bits = (self.format.representation().bytes() * 8) as u32;
        let start = self.position - (self.held.len() / channels) as u64;
        let mut values = Vec::with_capacity(self.held.len() + frames * channels);
        values.extend_from_slice(&self.held);
        for frame in 0..frames {
            for ch in 0..channels {
                let value = match &audio {
                    GenericAudioBufferRef::S16(b) if bits <= 16 => {
                        i64::from(b.plane(ch).ok_or(INVALID)?[frame]) >> (16 - bits)
                    }
                    GenericAudioBufferRef::S24(b) if bits <= 24 => {
                        i64::from(b.plane(ch).ok_or(INVALID)?[frame].0) >> (24 - bits)
                    }
                    GenericAudioBufferRef::S32(b) => {
                        i64::from(b.plane(ch).ok_or(INVALID)?[frame]) >> (32 - bits)
                    }
                    _ => return Err(UNSUPPORTED),
                };
                values.push(value);
            }
        }
        let count = values.len() / channels;
        let suffix = if bits >= 24 {
            dop_suffix(
                &values,
                channels,
                bits,
                self.discard_until.saturating_sub(start),
            )?
        } else {
            0
        };
        // A previous suffix may join a full packet. Keep the public block size bounded.
        let release = (count - suffix).min(MAX_FRAMES) * channels;
        self.held.clear();
        self.held.extend_from_slice(&values[release..]);
        self.position = end;
        self.frame(start, &values[..release])
    }

    fn frame(
        &mut self,
        start: u64,
        values: &[i64],
    ) -> Result<Option<DecodedPcmFrame>, EngineError> {
        let channels = self.format.channels().count();
        let count = (values.len() / channels) as u64;
        let skip = self.discard_until.saturating_sub(start).min(count);
        if skip == count {
            return Ok(None);
        }
        let values = &values[skip as usize * channels..];
        let samples = match self.format.representation() {
            PcmRepresentation::Signed16 => {
                PcmSamples::Signed16(values.iter().map(|v| *v as i16).collect())
            }
            PcmRepresentation::Signed24 => {
                PcmSamples::Signed24(values.iter().map(|v| *v as i32).collect())
            }
            PcmRepresentation::Signed32 => {
                PcmSamples::Signed32(values.iter().map(|v| *v as i32).collect())
            }
            _ => return Err(UNSUPPORTED),
        };
        let result = DecodedPcmFrame {
            format: self.format,
            frame_position: start + skip,
            sequence: self.sequence,
            frame_count: count - skip,
            samples,
        };
        self.sequence = self.sequence.checked_add(1).ok_or(BUDGET)?;
        Ok(Some(result))
    }
}

fn dop_suffix(values: &[i64], channels: usize, bits: u32, skip: u64) -> Result<usize, EngineError> {
    let mut previous = None;
    let mut run = 0;
    for (index, frame) in values.chunks_exact(channels).enumerate() {
        let marker = ((frame[0] >> (bits - 8)) & 255) as u8;
        if matches!(marker, 0x05 | 0xfa)
            && frame
                .iter()
                .all(|s| ((s >> (bits - 8)) & 255) as u8 == marker)
        {
            run = if previous.is_some_and(|p| p != marker) {
                run + 1
            } else {
                1
            };
            if run >= DOP_MARKERS && index as u64 >= skip {
                return Err(EngineError::new(
                    ErrorCode::FidelityPolicyConflict,
                    "DoP transport cannot enter the PCM lane",
                ));
            }
            previous = Some(marker);
        } else {
            run = 0;
            previous = None;
        }
    }
    Ok(run.min(DOP_MARKERS - 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use earph_core::audio::ChannelLayout;
    use symphonia::core::audio::{AudioBuffer, AudioMut, AudioSpec, layouts::CHANNEL_LAYOUT_MONO};

    #[test]
    fn a_pending_marker_suffix_does_not_enlarge_a_maximum_pcm_block() {
        let format =
            PcmFormat::new(176400, ChannelLayout::Mono, PcmRepresentation::Signed32).unwrap();
        let mut pcm = PcmState::new(format, None);
        let spec = AudioSpec::new(format.sample_rate_hz(), CHANNEL_LAYOUT_MONO);
        let mut packet = AudioBuffer::<i32>::new(spec, MAX_FRAMES);
        packet.resize_with_silence(DOP_MARKERS - 1);
        for (i, sample) in packet.plane_mut(0).unwrap().iter_mut().enumerate() {
            *sample = if i.is_multiple_of(2) {
                0x0500_0001
            } else {
                -0x05ff_ffff
            };
        }
        assert!(
            pcm.convert(GenericAudioBufferRef::S32(&packet))
                .unwrap()
                .is_none()
        );
        packet.resize_with_silence(MAX_FRAMES);
        packet.plane_mut(0).unwrap().fill(7);
        let block = pcm
            .convert(GenericAudioBufferRef::S32(&packet))
            .unwrap()
            .unwrap();
        assert_eq!(block.frame_count(), MAX_FRAMES as u64);
        assert_eq!(block.frame_position(), 0);
        let PcmSamples::Signed32(samples) = block.into_samples() else {
            panic!("signed32")
        };
        assert_eq!(samples[..15], [0x0500_0001, -0x05ff_ffff].repeat(8)[..15]);
        assert!(samples[15..].iter().all(|&n| n == 7));
        let tail = pcm.finish().unwrap().unwrap();
        assert_eq!(tail.frame_position(), MAX_FRAMES as u64);
        assert_eq!(tail.into_samples(), PcmSamples::Signed32(vec![7; 15]));
    }
}
