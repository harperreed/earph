// ABOUTME: Holds the volume and mute that a Sendspin server sets for one player source.
// ABOUTME: Only attenuates behind Earph's own gain, so no server command makes the output louder.
use earph_core::{
    EngineError,
    audio::{PcmBlock, PcmFormat},
    gain::GainRamp,
};
use earph_sendspin::player::{PlayerCommand, Volume};

/// A server command reaches its level over this many frames: 20 ms at 48 kHz. Admitted, not measured.
const RAMP_FRAMES: u32 = 960;

/// The server's attenuation stage. It runs after Earph's gain and never touches Earph's volume or mute.
/// Volume 100 without mute is exact unity: every sample passes unchanged.
pub(crate) struct ServerStage {
    volume: Volume,
    muted: bool,
    ramp: GainRamp,
}
impl ServerStage {
    /// Starts at this level without a ramp.
    pub fn new(format: PcmFormat, volume: Volume, muted: bool) -> Result<Self, EngineError> {
        let mut ramp = GainRamp::new(format)?;
        ramp.set_target(gain_db(volume, muted), 0)?;
        Ok(Self {
            volume,
            muted,
            ramp,
        })
    }
    pub fn volume(&self) -> Volume {
        self.volume
    }
    pub fn muted(&self) -> bool {
        self.muted
    }
    /// Applies one server command. Returns true when the volume or the mute changed.
    /// `flowing` says that scheduled audio runs without a break. Only then the change ramps.
    /// A ramp advances with scheduled audio alone, so without it the ramp would play into the next stream.
    /// The specification keeps the two apart: a volume command never clears the mute.
    pub fn apply(&mut self, command: PlayerCommand, flowing: bool) -> Result<bool, EngineError> {
        let before = (self.volume, self.muted);
        match command {
            PlayerCommand::Volume(volume) => self.volume = volume,
            PlayerCommand::Mute(muted) => self.muted = muted,
        }
        if before == (self.volume, self.muted) {
            return Ok(false);
        }
        let ramp = if flowing { RAMP_FRAMES } else { 0 };
        self.ramp
            .set_target(gain_db(self.volume, self.muted), ramp)?;
        Ok(true)
    }
    /// Ends a ramp at its level. Call it when the scheduled audio breaks off: silence follows, so nothing clicks.
    pub fn settle(&mut self) {
        // The command that set this level already passed the same check.
        let _ = self.ramp.set_target(gain_db(self.volume, self.muted), 0);
    }
    /// Attenuates one block that Earph's own gain already processed.
    pub fn process(&mut self, block: &mut PcmBlock) -> Result<(), EngineError> {
        self.ramp.process(block).map(|_| ())
    }
}
/// Returns the stage gain in dB, or `None` for silence.
/// The amplitude comes from the specification's curve and never exceeds 1, so the gain never exceeds 0 dB.
fn gain_db(volume: Volume, muted: bool) -> Option<f64> {
    let amplitude = volume.amplitude();
    (!muted && amplitude > 0.0).then(|| 20.0 * amplitude.log10())
}

#[cfg(test)]
mod tests {
    use super::*;
    use earph_core::{
        audio::{ChannelLayout, MemoryBudget, PcmRepresentation},
        ids::Epochs,
    };

    const EPOCHS: Epochs = Epochs {
        session: 1,
        stream: 0,
    };
    fn format() -> PcmFormat {
        PcmFormat::new(48000, ChannelLayout::Stereo, PcmRepresentation::Signed16).unwrap()
    }
    fn stage(volume: u8, muted: bool) -> ServerStage {
        ServerStage::new(format(), Volume::new(volume).unwrap(), muted).unwrap()
    }
    /// Passes these frames through the stage and returns the left channel.
    fn pass(stage: &mut ServerStage, left: &[i16]) -> Vec<i16> {
        let mut block =
            PcmBlock::prepare(format(), left.len(), EPOCHS, MemoryBudget::default()).unwrap();
        block.set_span(EPOCHS, 0, 0, left.len() as u64).unwrap();
        for (frame, sample) in left.iter().enumerate() {
            block
                .set_integer_sample(frame * 2, i64::from(*sample))
                .unwrap();
            block
                .set_integer_sample(frame * 2 + 1, -i64::from(*sample).max(-32767))
                .unwrap();
        }
        stage.process(&mut block).unwrap();
        (0..left.len())
            .map(|frame| block.integer_sample(frame * 2).unwrap() as i16)
            .collect()
    }
    fn volume(value: u8) -> PlayerCommand {
        PlayerCommand::Volume(Volume::new(value).unwrap())
    }

    #[test]
    fn full_volume_without_mute_passes_every_sample_unchanged() {
        let samples = [i16::MIN, -32767, -1, 0, 1, 2, 12345, i16::MAX];
        let mut stage = stage(100, false);
        assert_eq!(pass(&mut stage, &samples), samples);
        // A command that changes nothing starts no ramp.
        assert!(!stage.apply(volume(100), true).unwrap());
        assert!(!stage.apply(PlayerCommand::Mute(false), true).unwrap());
        assert_eq!(pass(&mut stage, &samples), samples);
    }
    #[test]
    fn a_volume_command_ramps_down_to_the_curve_of_the_specification() {
        let mut stage = stage(100, false);
        assert!(stage.apply(volume(50), true).unwrap());
        let output = pass(&mut stage, &[20000; 1920]);
        assert!(
            output[0] < 20000 && output[0] > 19900,
            "the ramp starts at once: {}",
            output[0]
        );
        assert!(
            output.windows(2).all(|pair| pair[1] <= pair[0]),
            "the ramp only falls"
        );
        // 20000 * 0.5^1.5 = 7071.07
        assert!(
            output[RAMP_FRAMES as usize - 1..]
                .iter()
                .all(|sample| *sample == 7071)
        );
        assert_eq!((stage.volume().get(), stage.muted()), (50, false));
    }
    #[test]
    fn mute_and_volume_stay_independent() {
        let mut stage = stage(50, false);
        assert!(stage.apply(PlayerCommand::Mute(true), true).unwrap());
        assert_eq!(pass(&mut stage, &[20000; 1920])[1919], 0);
        // A volume command changes the reported state and leaves the mute alone.
        assert!(stage.apply(volume(80), true).unwrap());
        assert_eq!((stage.volume().get(), stage.muted()), (80, true));
        assert!(
            pass(&mut stage, &[20000; 1920])
                .iter()
                .all(|sample| *sample == 0)
        );
        // The unmute returns to the server's own volume: 20000 * 0.8^1.5 = 14310.8
        assert!(stage.apply(PlayerCommand::Mute(false), true).unwrap());
        assert_eq!(pass(&mut stage, &[20000; 1920])[1919], 14311);
        assert_eq!(pass(&mut self::stage(0, false), &[20000; 4]), [0; 4]);
    }
    /// Without flowing audio a ramp would wait and then play into the next stream.
    #[test]
    fn a_command_without_flowing_audio_holds_from_the_next_frame_and_a_break_ends_a_ramp() {
        let mut stage = stage(100, false);
        assert!(stage.apply(volume(50), false).unwrap());
        assert_eq!(pass(&mut stage, &[20000; 4]), [7071; 4]);
        assert!(stage.apply(PlayerCommand::Mute(true), false).unwrap());
        assert_eq!(pass(&mut stage, &[20000; 4]), [0; 4]);
        // A ramp that began in flowing audio ends at once when that audio breaks off.
        assert!(stage.apply(PlayerCommand::Mute(false), true).unwrap());
        assert!(pass(&mut stage, &[20000; 4])[3] < 100);
        stage.settle();
        assert_eq!(pass(&mut stage, &[20000; 4]), [7071; 4]);
    }
    /// The safety rule: whatever the server sends, no sample leaves louder than it came in.
    #[test]
    fn no_volume_and_no_ramp_raises_a_sample() {
        let samples = [i16::MIN, -20000, -1, 1, 20000, i16::MAX];
        let quieter = |output: &[i16], input: &[i16]| {
            output
                .iter()
                .zip(input)
                .all(|(output, input)| output.unsigned_abs() <= input.unsigned_abs())
        };
        for value in 0..=100 {
            assert!(
                quieter(&pass(&mut stage(value, false), &samples), &samples),
                "{value}"
            );
            // A ramp up from silence, and a ramp between two volumes.
            let mut rising = stage(0, false);
            rising.apply(volume(value), true).unwrap();
            assert!(
                quieter(&pass(&mut rising, &[i16::MAX; 1000]), &[i16::MAX; 1000]),
                "{value}"
            );
            let mut unmuting = stage(value, true);
            unmuting.apply(PlayerCommand::Mute(false), true).unwrap();
            assert!(
                quieter(&pass(&mut unmuting, &[i16::MIN; 1000]), &[i16::MIN; 1000]),
                "{value}"
            );
        }
    }
}
