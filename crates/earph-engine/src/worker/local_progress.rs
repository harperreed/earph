// ABOUTME: Transfers the latest local playback observation from the worker to the host.
// ABOUTME: Keeps progress publication and retirement independent of a held reader.
use earph_core::{
    audio::PcmFormat,
    ids::{Epochs, QueueEntryId},
    session::{
        BackendObservation, LocalPlaybackObservation, OutputActivity, PlaybackLoad,
        PlaybackObservation, PlaybackProcessingObservation,
    },
};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

// The inline storage covers every ID currently admitted by Core, including UTF-8.
pub(super) enum SampledEntryId {
    Inline { bytes: [u8; 128], len: usize },
    Owned(QueueEntryId),
}
impl From<&QueueEntryId> for SampledEntryId {
    fn from(id: &QueueEntryId) -> Self {
        let text = id.as_str().as_bytes();
        let mut bytes = [0; 128];
        let Some(dest) = bytes.get_mut(..text.len()) else {
            return Self::Owned(id.clone());
        };
        dest.copy_from_slice(text);
        Self::Inline {
            bytes,
            len: text.len(),
        }
    }
}
impl SampledEntryId {
    fn into_id(self) -> QueueEntryId {
        match self {
            Self::Owned(id) => id,
            Self::Inline { bytes, len } => {
                let text = std::str::from_utf8(&bytes[..len]).expect("copied queue ID is UTF-8");
                QueueEntryId::new(text).expect("sampled an admitted queue ID")
            }
        }
    }
}

pub(super) struct PcmProgress {
    pub source: SampledEntryId,
    pub source_position: u64,
    pub audible: Option<(SampledEntryId, u64)>,
    pub format: PcmFormat,
    pub submitted_frames: u64,
    pub consumed_frames: Option<u64>,
    pub backend_delay_frames: Option<u64>,
    pub consumption_basis: &'static str,
    pub output_activity: Option<OutputActivity>,
    pub load: PlaybackLoad,
    pub input_peak: Option<f64>,
    pub output_peak: Option<f64>,
    pub modified: bool,
    pub backend: BackendObservation,
}
impl PcmProgress {
    pub(super) fn into_observation(
        self,
        processing: Option<PlaybackProcessingObservation>,
    ) -> PlaybackObservation {
        let (audible_entry_id, audible_source_position_frames) = self
            .audible
            .map(|(id, position)| (id.into_id(), position))
            .unzip();
        PlaybackObservation {
            processing,
            source_entry_id: self.source.into_id(),
            source_position_frames: self.source_position,
            audible_entry_id,
            audible_source_position_frames,
            format: self.format,
            submitted_frames: self.submitted_frames,
            consumed_frames: self.consumed_frames,
            backend_delay_frames: self.backend_delay_frames,
            consumption_basis: self.consumption_basis,
            output_activity: self.output_activity,
            load: self.load,
            input_peak: self.input_peak,
            output_peak: self.output_peak,
            modified: self.modified,
            backend: Some(self.backend),
        }
    }
}

// The one inline PCM sample keeps the publisher off the allocator during ordinary playback.
#[allow(
    clippy::large_enum_variant,
    reason = "boxing this sample would allocate on every period"
)]
pub(super) enum Sample {
    Owned(LocalPlaybackObservation),
    PlainPcm(PcmProgress),
}

// One worker publishes and invalidates samples. The host only takes them.
pub(crate) struct LocalProgress {
    pub(super) slot: Mutex<Option<(Epochs, Sample)>>,
    valid: AtomicBool,
}
impl Default for LocalProgress {
    fn default() -> Self {
        let slot = Mutex::new(None);
        // Darwin allocates the native mutex on first lock. Prepare it before the worker starts.
        drop(slot.try_lock().expect("new progress slot is uncontended"));
        Self {
            slot,
            valid: AtomicBool::new(false),
        }
    }
}
impl LocalProgress {
    pub(super) fn publish(&self, sample: impl FnOnce() -> (Epochs, LocalPlaybackObservation)) {
        self.replace(|| {
            let (epochs, observation) = sample();
            (epochs, Sample::Owned(observation))
        });
    }
    pub(super) fn publish_pcm(&self, epochs: Epochs, sample: impl FnOnce() -> PcmProgress) {
        self.replace(|| (epochs, Sample::PlainPcm(sample())));
    }
    fn replace(&self, sample: impl FnOnce() -> (Epochs, Sample)) {
        if let Ok(mut slot) = self.slot.try_lock() {
            *slot = Some(sample());
            self.valid.store(true, Ordering::Release);
        }
    }
    pub(super) fn invalidate(&self) {
        self.valid.store(false, Ordering::Release);
        // A competing host take already removes the sample under this lock.
        if let Ok(mut slot) = self.slot.try_lock() {
            slot.take();
        }
    }
    pub(crate) fn take(&self) -> Option<(Epochs, LocalPlaybackObservation)> {
        let (epochs, sample) = {
            let mut slot = self.slot.try_lock().ok()?;
            slot.take().filter(|_| self.valid.load(Ordering::Acquire))?
        };
        let observation = match sample {
            Sample::Owned(observation) => observation,
            Sample::PlainPcm(progress) => progress.into_observation(None).into(),
        };
        Some((epochs, observation))
    }
}
