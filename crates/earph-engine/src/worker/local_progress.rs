// ABOUTME: Transfers the latest local playback observation from the worker to the host.
// ABOUTME: Keeps progress publication and retirement independent of a held reader.
use earph_core::{
    audio::PcmFormat,
    graph_control::PlaybackTiming,
    ids::{Epochs, NodeId, QueueEntryId},
    session::{
        BackendObservation, LocalPlaybackObservation, OutputActivity, PlaybackLoad,
        PlaybackObservation, PlaybackProcessingObservation, StreamingReplacementBoundary,
        StreamingRuntimeObservation,
    },
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

// Core admits at most 128 UTF-8 bytes per ID. The graph compiler emits 64-byte SHA-256 text.
#[derive(Clone)]
pub(super) enum SampledText<const N: usize> {
    Inline { bytes: [u8; N], len: usize },
    Owned(String),
}
impl<const N: usize> From<&str> for SampledText<N> {
    fn from(text: &str) -> Self {
        let mut bytes = [0; N];
        let Some(dest) = bytes.get_mut(..text.len()) else {
            return Self::Owned(text.to_owned());
        };
        dest.copy_from_slice(text.as_bytes());
        Self::Inline {
            bytes,
            len: text.len(),
        }
    }
}
impl<const N: usize> SampledText<N> {
    pub(super) fn as_str(&self) -> &str {
        match self {
            Self::Owned(text) => text.as_str(),
            Self::Inline { bytes, len } => {
                std::str::from_utf8(&bytes[..*len]).expect("copied UTF-8")
            }
        }
    }
    fn into_string(self) -> String {
        match self {
            Self::Owned(text) => text,
            inline => inline.as_str().to_owned(),
        }
    }
}
impl From<&QueueEntryId> for SampledText<128> {
    fn from(id: &QueueEntryId) -> Self {
        id.as_str().into()
    }
}
impl From<SampledText<128>> for QueueEntryId {
    fn from(text: SampledText<128>) -> Self {
        Self::new(text.into_string()).expect("sampled an admitted queue ID")
    }
}

pub(super) struct ProcessingProgress {
    pub graph_hash: SampledText<64>,
    pub failure_node: Option<SampledText<128>>,
    pub timing: PlaybackTiming,
    pub resident_bytes: u64,
    pub audio_payload_bytes: Option<usize>,
    pub streaming: Option<StreamingRuntimeObservation>,
    pub source_boundary: Option<Arc<StreamingReplacementBoundary>>,
    pub saturation_count: u64,
    pub graph_peak: Option<f64>,
    pub prequantization_peak: Option<f64>,
}
impl ProcessingProgress {
    pub(super) fn into_observation(self) -> PlaybackProcessingObservation {
        PlaybackProcessingObservation {
            graph_hash: self.graph_hash.into_string(),
            failure_node: self
                .failure_node
                .map(|n| NodeId::new(n.into_string()).expect("sampled an admitted node ID")),
            timing: self.timing,
            resident_bytes: self.resident_bytes,
            audio_payload_bytes: self.audio_payload_bytes,
            streaming: self.streaming,
            source_boundary: self.source_boundary,
            saturation_count: self.saturation_count,
            graph_peak: self.graph_peak,
            prequantization_peak: self.prequantization_peak,
        }
    }
}

pub(super) struct PcmProgress<EntryId = SampledText<128>> {
    pub processing: Option<ProcessingProgress>,
    pub source: EntryId,
    pub source_position: u64,
    pub audible: Option<(EntryId, u64)>,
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
impl<EntryId: Into<QueueEntryId>> PcmProgress<EntryId> {
    pub(super) fn into_observation(self) -> PlaybackObservation {
        let (audible_entry_id, audible_source_position_frames) = self
            .audible
            .map(|(id, position)| (id.into(), position))
            .unzip();
        PlaybackObservation {
            processing: self.processing.map(ProcessingProgress::into_observation),
            source_entry_id: self.source.into(),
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

// Keep both period samples inline until the host asks for an owned observation.
#[allow(
    clippy::large_enum_variant,
    reason = "boxing this sample would allocate on every period"
)]
pub(super) enum Sample {
    Dsd(earph_core::dop::DsdPlaybackObservation),
    Pcm(PcmProgress),
}

// One worker publishes and invalidates samples. The host only takes them.
pub(crate) struct LocalProgress {
    /// Fences a gain query admitted before a native reopen or reprepare reached the worker.
    #[cfg(target_os = "linux")]
    pub(crate) native_generation: std::sync::atomic::AtomicU64,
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
            #[cfg(target_os = "linux")]
            native_generation: std::sync::atomic::AtomicU64::new(0),
            valid: AtomicBool::new(false),
        }
    }
}
impl LocalProgress {
    pub(super) fn publish_dsd(
        &self,
        epochs: Epochs,
        observation: earph_core::dop::DsdPlaybackObservation,
    ) {
        self.replace(|| (epochs, Sample::Dsd(observation)));
    }
    pub(super) fn publish_pcm(&self, epochs: Epochs, sample: impl FnOnce() -> PcmProgress) {
        self.replace(|| (epochs, Sample::Pcm(sample())));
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
            Sample::Dsd(observation) => observation.into(),
            Sample::Pcm(progress) => progress.into_observation().into(),
        };
        Some((epochs, observation))
    }
}
