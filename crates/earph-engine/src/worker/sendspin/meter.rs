// ABOUTME: Measures the stereo samples the Sendspin output accepts after gain and graph processing.
// ABOUTME: Keeps only filter state and statistics for the current 50 ms window.
use super::SAMPLE_RATE_HZ;
use earph_core::{
    audio::PcmBlock,
    sendspin_source::{SENDSPIN_METER_BANDS, SendspinMeter},
};

const WINDOW: u32 = SAMPLE_RATE_HZ / 20;

pub(super) struct Meter {
    bands: [Band; SENDSPIN_METER_BANDS],
    energy: [f64; 2],
    peak: [f64; 2],
    frames: u32,
    pub(super) reading: Option<SendspinMeter>,
}

impl Meter {
    pub(super) fn new() -> Self {
        Self {
            bands: std::array::from_fn(Band::new),
            energy: [0.0; 2],
            peak: [0.0; 2],
            frames: 0,
            reading: None,
        }
    }

    pub(super) fn reset(&mut self) {
        for band in &mut self.bands {
            band.state = Default::default();
        }
        self.energy = [0.0; 2];
        self.peak = [0.0; 2];
        self.frames = 0;
        self.reading = None;
    }

    pub(super) fn accept(&mut self, period: &PcmBlock, offset: usize, frames: usize) {
        let Ok((minimum, _)) = period.header().format.representation().integer_bounds() else {
            return self.reset();
        };
        let scale = -1.0 / minimum as f64;
        for i in offset..offset + frames {
            let (Some(left), Some(right)) = (
                period.integer_sample(i * 2),
                period.integer_sample(i * 2 + 1),
            ) else {
                return self.reset();
            };
            let left = left as f64 * scale;
            let right = right as f64 * scale;
            self.energy[0] += left * left;
            self.energy[1] += right * right;
            self.peak[0] = self.peak[0].max(left.abs());
            self.peak[1] = self.peak[1].max(right.abs());
            for band in &mut self.bands {
                band.measure(left, right);
            }
            self.frames += 1;
            if self.frames == WINDOW {
                self.finish_window();
            }
        }
    }

    fn finish_window(&mut self) {
        // After a full window of digital silence, even the slowest band must stop ringing.
        if self.peak == [0.0; 2] {
            self.reset();
        }
        let dbfs = |power: f64| (10.0 * power.clamp(1e-12, 1.0).log10()).round() as i8;
        let frames = f64::from(WINDOW);
        self.reading = Some(SendspinMeter {
            peak_dbfs: self.peak.map(|peak| dbfs(peak * peak)),
            rms_dbfs: self.energy.map(|energy| dbfs(energy / frames)),
            bands_dbfs: std::array::from_fn(|i| {
                let state = &mut self.bands[i].state;
                let power = state.energy / (2.0 * frames);
                state.energy = 0.0;
                // Stop silent tails before their state reaches subnormal values.
                if power < 1e-40 {
                    *state = Default::default();
                }
                dbfs(power)
            }),
        });
        self.energy = [0.0; 2];
        self.peak = [0.0; 2];
        self.frames = 0;
    }
}

struct Band {
    gain: f64,
    first: f64,
    second: f64,
    state: BandState,
}

#[derive(Default)]
struct BandState {
    left: [f64; 2],
    right: [f64; 2],
    energy: f64,
}

impl Band {
    // W3C Audio EQ Cookbook, constant 0 dB peak bandpass, with bandwidth in octaves.
    fn new(index: usize) -> Self {
        let octaves = 1000.0_f64.log2() / (SENDSPIN_METER_BANDS - 1) as f64;
        let hz = 20.0 * (index as f64 * octaves).exp2();
        let angle = std::f64::consts::TAU * hz / f64::from(SAMPLE_RATE_HZ);
        let (sin, cos) = angle.sin_cos();
        let alpha = sin * (std::f64::consts::LN_2 * 0.5 * octaves * angle / sin).sinh();
        Self {
            gain: alpha / (1.0 + alpha),
            first: 2.0 * cos / (1.0 + alpha),
            second: (alpha - 1.0) / (1.0 + alpha),
            state: BandState::default(),
        }
    }

    // Transposed direct form II keeps two filter values per channel and no sample history.
    fn measure(&mut self, left: f64, right: f64) {
        let filter = |sample: f64, state: &mut [f64; 2]| {
            let input = sample * self.gain;
            let output = input + state[0];
            state[0] = output * self.first + state[1];
            state[1] = output * self.second - input;
            output
        };
        let l = filter(left, &mut self.state.left);
        let r = filter(right, &mut self.state.right);
        self.state.energy += l * l + r * r;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::sendspin::native_format;
    use earph_core::{audio::MemoryBudget, ids::Epochs};
    use earph_sendspin::player::StreamFormat;

    fn block(format: StreamFormat, frames: usize) -> PcmBlock {
        PcmBlock::prepare(
            native_format(format),
            frames,
            Epochs {
                session: 1,
                stream: 1,
            },
            MemoryBudget::default(),
        )
        .unwrap()
    }

    #[test]
    fn partial_writes_measure_only_accepted_frames_and_reset_at_a_boundary() {
        let mut pcm = block(StreamFormat::PCM24, 2401);
        pcm.set_integer_sample(0, -8_388_608).unwrap();
        for i in 1..=2400 {
            pcm.set_integer_sample(2 * i, -4_194_304).unwrap();
            if i % 2 == 0 {
                pcm.set_integer_sample(2 * i + 1, -8_388_608).unwrap();
            }
        }
        let mut meter = Meter::new();
        meter.accept(&pcm, 1, 2399);
        assert!(meter.reading.is_none());
        meter.accept(&pcm, 2400, 1);
        let reading = meter.reading.unwrap();
        assert_eq!(reading.peak_dbfs, [-6, 0]);
        assert_eq!(reading.rms_dbfs, [-6, -3]);
        meter.accept(&pcm, 1, 100);
        meter.reset();
        assert!(meter.reading.is_none());
        let silence = block(StreamFormat::PCM, 2400);
        meter.accept(&silence, 0, 2400);
        let reading = meter.reading.unwrap();
        assert_eq!(reading.peak_dbfs, [-120; 2]);
        assert_eq!(reading.rms_dbfs, [-120; 2]);
        assert_eq!(reading.bands_dbfs, [-120; 40]);
    }

    #[test]
    fn opposite_phase_sines_register_at_both_edges_and_the_middle_of_the_log_scale() {
        for (hz, expected) in [(20.0, 0), (1000.0, 22), (20_000.0, 39)] {
            let mut pcm = block(StreamFormat::PCM, 2400);
            for i in 0..2400 {
                let angle = std::f64::consts::TAU * hz * i as f64 / 48_000.0;
                let sample = (angle.sin() * 16_384.0).round() as i64;
                pcm.set_integer_sample(i * 2, sample).unwrap();
                pcm.set_integer_sample(i * 2 + 1, -sample).unwrap();
            }
            let mut meter = Meter::new();
            // Let the narrowest band settle before comparing its power.
            for _ in 0..12 {
                meter.accept(&pcm, 0, 2400);
            }
            let reading = meter.reading.unwrap();
            assert_eq!(reading.peak_dbfs, [-6; 2]);
            assert_eq!(reading.rms_dbfs, [-9; 2]);
            let (index, level) = reading
                .bands_dbfs
                .iter()
                .enumerate()
                .max_by_key(|(_, level)| *level)
                .unwrap();
            assert_eq!(index, expected, "{hz} Hz: {reading:?}");
            assert!((-10..=-9).contains(level));
        }
    }
}
