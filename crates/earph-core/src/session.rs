// ABOUTME: Owns the in-memory session state and bounded controller history.
// ABOUTME: Applies safety and epoch rules before committing any state change.
use crate::{
    EngineError, ErrorCode,
    audio::{PcmFormat, PcmRepresentation},
    control::*,
    diagnostics::{Metric, MetricScope, UnavailableReason},
    graph_control::*,
    ids::{increment, *},
    queue::{LocalQueue, QueueSnapshot},
    safety::{FidelityPolicy, OutputContext, SampleDomain, VolumeMode, VolumePolicy},
};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, sync::Arc};

#[path = "session_graph.rs"]
mod graph;
use graph::GraphControl;
#[path = "session_profiles.rs"]
mod profiles;
use profiles::ProfileControl;
#[path = "session_associations.rs"]
mod associations;
#[path = "session_devices.rs"]
mod devices;
use devices::DeviceControl;
#[path = "session_diagnostics.rs"]
mod diagnostics;
#[path = "session_network.rs"]
mod network;
#[path = "session_renderer.rs"]
mod renderer;
#[path = "session_renderer_events.rs"]
mod renderer_events;
#[path = "session_sendspin.rs"]
mod sendspin;
#[path = "session_sources.rs"]
mod sources;

enum RendererIngress {
    Local,
    CheckedProfile(Arc<crate::devices::OpenedOutputObservation>),
    Peer(std::net::IpAddr),
    Graph(Arc<crate::renderer::RendererGraphBinding>),
}

// A fresh owner needs room for consent, preparation, activation, and transport acknowledgements.
const RESTART_REVISION_HEADROOM: u64 = 64;

const STALE: EngineError =
    EngineError::new(ErrorCode::StaleSession, "session or zone target changed");
const STATE: EngineError = EngineError::new(
    ErrorCode::CapabilityUnsupported,
    "operation unavailable in current state",
);
const OUTPUT: EngineError = EngineError::new(
    ErrorCode::OutputFault,
    "output stopped; explicit recovery required",
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportState {
    Idle,
    Preparing,
    Buffering,
    Playing,
    Paused,
    Reconfiguring,
    Draining,
    Suspended,
    Failed,
}
impl TransportState {
    fn accepts_source_events(self) -> bool {
        matches!(
            self,
            Self::Preparing
                | Self::Buffering
                | Self::Playing
                | Self::Paused
                | Self::Reconfiguring
                | Self::Draining
        )
    }
}

#[derive(Clone, Copy)]
enum PlaybackIntent {
    Playing,
    Paused,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum LocalBoundary {
    Pause,
    Seek,
    Stop,
}
impl PlaybackIntent {
    fn transport(self) -> TransportState {
        match self {
            Self::Playing => TransportState::Playing,
            Self::Paused => TransportState::Paused,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionSnapshot {
    pub profile_worker_busy: bool,
    /// Conservative profile payload retention allowance; excludes allocator overhead.
    pub profile_storage_bytes: u64,
    pub zone_id: ZoneId,
    pub owner_id: Option<OwnerId>,
    pub session_id: Option<SessionId>,
    pub source: Option<SourceKind>,
    pub output_id: Option<DeviceId>,
    pub transport: TransportState,
    pub muted: bool,
    /// The last explicit listener mute choice, independent of startup and safety mutes.
    pub listener_muted: bool,
    pub software_gain_db: f64,
    pub software_gain_zero: bool,
    pub epochs: Epochs,
    pub revision: u64,
    pub graph_epoch: u64,
    pub device_epoch: u64,
    pub event_sequence: u64,
    pub monotonic_ns: u64,
    pub audible_position_frames: Option<u64>,
    pub decoded_position_frames: u64,
    pub operation: Option<RequestId>,
    pub error: Option<ErrorCode>,
    pub seekable: bool,
    pub shutdown_requested: bool,
    pub output: Option<OutputConfiguration>,
    pub output_consented: bool,
    pub volume_policy: VolumePolicy,
    pub local_volume_policy: VolumePolicy,
    pub configured_profile: Option<crate::profile_control::ProfileCatalogReference>,
    pub gain_ramp_frames: u32,
    pub active_entry_id: Option<QueueEntryId>,
    pub reserved_next_entry_id: Option<QueueEntryId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sendspin_now_playing: Option<crate::sendspin_control::SendspinNowPlaying>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sendspin_cover_id: Option<u64>,
    /// The last failed Sendspin session in this epoch released its workers and can start again.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sendspin_retry_ready: bool,
    #[serde(flatten)]
    pub observation: PlaybackState,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LocalPlaybackObservation {
    Pcm(Box<PlaybackObservation>),
    Dsd(Box<crate::dop::DsdPlaybackObservation>),
}
impl From<PlaybackObservation> for LocalPlaybackObservation {
    fn from(value: PlaybackObservation) -> Self {
        Self::Pcm(Box::new(value))
    }
}
impl From<crate::dop::DsdPlaybackObservation> for LocalPlaybackObservation {
    fn from(value: crate::dop::DsdPlaybackObservation) -> Self {
        Self::Dsd(Box::new(value))
    }
}
impl LocalPlaybackObservation {
    pub fn pcm(&self) -> Option<&PlaybackObservation> {
        match self {
            Self::Pcm(value) => Some(value),
            Self::Dsd(_) => None,
        }
    }
    pub fn entry_id(&self) -> &QueueEntryId {
        match self {
            Self::Pcm(value) => &value.source_entry_id,
            Self::Dsd(value) => &value.source_entry_id,
        }
    }
    pub fn decoded_pcm_frames(&self) -> u64 {
        self.pcm().map_or(0, |value| value.source_position_frames)
    }
    pub fn audible_pcm_frames(&self) -> Option<u64> {
        self.pcm()
            .and_then(|value| value.audible_source_position_frames)
    }
    fn validate(&self, epochs: Epochs) -> Result<(), EngineError> {
        match self {
            Self::Pcm(_) => Ok(()),
            Self::Dsd(value) => {
                if value.source_epochs.session != epochs.session
                    || value.source_epochs.stream > epochs.stream
                    || value.output.as_ref().is_some_and(|output| {
                        output.output_epochs != epochs
                            || output.output_epochs != value.source_epochs
                    })
                {
                    return Err(STALE);
                }
                value.validate()
            }
        }
    }
}
#[derive(Debug, Clone, PartialEq)]
pub enum CurrentPlaybackObservation {
    Local(LocalPlaybackObservation),
    Network(Box<crate::network_source::NetworkPlaybackObservation>),
    Sendspin(Box<crate::sendspin_source::SendspinSourceObservation>),
}
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PlaybackState(pub Option<CurrentPlaybackObservation>);
impl From<LocalPlaybackObservation> for PlaybackState {
    fn from(value: LocalPlaybackObservation) -> Self {
        Self(Some(CurrentPlaybackObservation::Local(value)))
    }
}
impl From<PlaybackObservation> for PlaybackState {
    fn from(value: PlaybackObservation) -> Self {
        LocalPlaybackObservation::from(value).into()
    }
}
impl From<crate::network_source::NetworkPlaybackObservation> for PlaybackState {
    fn from(value: crate::network_source::NetworkPlaybackObservation) -> Self {
        Self(Some(CurrentPlaybackObservation::Network(Box::new(value))))
    }
}
impl From<crate::sendspin_source::SendspinSourceObservation> for PlaybackState {
    fn from(value: crate::sendspin_source::SendspinSourceObservation) -> Self {
        Self(Some(CurrentPlaybackObservation::Sendspin(Box::new(value))))
    }
}
impl PlaybackState {
    pub fn sendspin(&self) -> Option<&crate::sendspin_source::SendspinSourceObservation> {
        match &self.0 {
            Some(CurrentPlaybackObservation::Sendspin(value)) => Some(value.as_ref()),
            _ => None,
        }
    }
    pub fn local(&self) -> Option<&LocalPlaybackObservation> {
        match &self.0 {
            Some(CurrentPlaybackObservation::Local(value)) => Some(value),
            _ => None,
        }
    }
    pub fn pcm(&self) -> Option<&PlaybackObservation> {
        self.local().and_then(LocalPlaybackObservation::pcm)
    }
    pub fn pcm_mut(&mut self) -> Option<&mut PlaybackObservation> {
        match &mut self.0 {
            Some(CurrentPlaybackObservation::Local(LocalPlaybackObservation::Pcm(value))) => {
                Some(value)
            }
            _ => None,
        }
    }
    pub fn dsd(&self) -> Option<&crate::dop::DsdPlaybackObservation> {
        match self.local() {
            Some(LocalPlaybackObservation::Dsd(value)) => Some(value),
            _ => None,
        }
    }
    pub fn network(&self) -> Option<&crate::network_source::NetworkPlaybackObservation> {
        match &self.0 {
            Some(CurrentPlaybackObservation::Network(value)) => Some(value),
            _ => None,
        }
    }
    pub fn network_mut(
        &mut self,
    ) -> Option<&mut crate::network_source::NetworkPlaybackObservation> {
        match &mut self.0 {
            Some(CurrentPlaybackObservation::Network(value)) => Some(value),
            _ => None,
        }
    }
}
impl Serialize for PlaybackState {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("playback", &self.pcm())?;
        if let Some(value) = self.network() {
            map.serialize_entry("network_playback", value)?;
        }
        if let Some(value) = self.dsd() {
            map.serialize_entry("dsd_playback", value)?;
        }
        if let Some(value) = self.sendspin() {
            map.serialize_entry("sendspin_playback", value)?;
        }
        map.end()
    }
}
impl SessionSnapshot {
    /// Capture an absolute volume gesture without granting consent or source ownership.
    pub fn volume_observation(&self) -> Option<crate::control::VolumeObservation> {
        let output = self.output.as_ref()?;
        if !self.output_consented
            || self.shutdown_requested
            || output.volume_mode != VolumeMode::Software
        {
            return None;
        }
        // Software gestures carry serializable caps. Fixed arming remains private to the owner.
        let mut volume_policy = self.volume_policy.clone();
        volume_policy.disarm();
        let mut local_volume_policy = self.local_volume_policy.clone();
        local_volume_policy.disarm();
        Some(crate::control::VolumeObservation {
            source: self.source,
            active_entry_id: self.active_entry_id.clone(),
            epochs: self.epochs,
            device_epoch: self.device_epoch,
            graph_epoch: self.graph_epoch,
            output: output.clone(),
            output_consented: self.output_consented,
            muted: self.muted,
            software_gain_zero: self.software_gain_zero,
            volume_policy,
            local_volume_policy,
        })
    }
    pub fn sample_domain(&self) -> SampleDomain {
        if self.source == Some(SourceKind::LocalFile) && self.observation.dsd().is_some() {
            SampleDomain::Dsd
        } else {
            SampleDomain::Pcm
        }
    }
    /// Validates software passthrough only. This grants no endpoint submission authority.
    pub fn validate_dsd_passthrough(&self) -> Result<(), EngineError> {
        let blocked = EngineError::new(
            ErrorCode::FidelityPolicyConflict,
            "DSD requires armed fixed zero-dB passthrough without a graph or ramp",
        );
        let output = self.output.as_ref().ok_or(blocked)?;
        if output.volume_mode != VolumeMode::Fixed
            || self.software_gain_db != 0.0
            || self.software_gain_zero
            || self.gain_ramp_frames != 0
            || self.configured_profile.is_some()
        {
            return Err(blocked);
        }
        if !self.output_consented {
            return Err(EngineError::new(
                ErrorCode::SafetyPolicyBlocked,
                "DSD requires current output consent",
            ));
        }
        self.volume_policy.validate_unmute_for(
            (&output.device_id, &output.profile_id),
            output.volume_mode,
            SampleDomain::Dsd,
            output.fidelity,
            self.software_gain_db,
            None,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlaybackObservation {
    pub processing: Option<PlaybackProcessingObservation>,
    pub format: PcmFormat,
    pub submitted_frames: u64,
    pub consumed_frames: Option<u64>,
    pub backend_delay_frames: Option<u64>,
    pub consumption_basis: &'static str,
    pub source_entry_id: QueueEntryId,
    pub source_position_frames: u64,
    pub audible_entry_id: Option<QueueEntryId>,
    pub audible_source_position_frames: Option<u64>,
    pub input_peak: Option<f64>,
    pub output_peak: Option<f64>,
    pub modified: bool,
    pub backend: Option<BackendObservation>,
    pub output_activity: Option<OutputActivity>,
    /// `metrics.get` reports these measurements. State leaves them out.
    #[serde(skip)]
    pub load: PlaybackLoad,
}

/// What the playback worker measured about its own load and its output.
/// Each metric says on its own whether the platform measures it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaybackLoad {
    /// Native underruns that failed an output call since the output opened.
    pub underruns: Metric<u64>,
    /// Periods that took longer to process than they last, since the worker opened this playback.
    pub deadline_misses: Metric<u64>,
    /// Worker thread CPU time over wall time across the last completed window.
    pub cpu_load: Metric<f64>,
    /// Frames that the output accepted and has not reported as consumed.
    pub queue_depth_frames: Metric<u64>,
}
impl PlaybackLoad {
    /// The load of a platform or a source that measures none of it.
    pub fn unsupported() -> Self {
        Self {
            underruns: Metric::unavailable(UnavailableReason::Unsupported),
            deadline_misses: Metric::unavailable(UnavailableReason::Unsupported),
            cpu_load: Metric::unavailable(UnavailableReason::Unsupported),
            queue_depth_frames: Metric::unavailable(UnavailableReason::Unsupported),
        }
    }
    /// The load before any playback worker reported.
    pub(super) fn not_observed() -> Self {
        let scope = MetricScope::LastPlaybackObservation;
        Self {
            underruns: Metric::observed(None, scope),
            deadline_misses: Metric::observed(None, scope),
            cpu_load: Metric::observed(None, scope),
            queue_depth_frames: Metric::observed(None, scope),
        }
    }
}

pub(super) struct MeasuredPlaybackFacts<'a> {
    format: PcmFormat,
    modified: bool,
    input_peak: Option<f64>,
    output_peak: Option<f64>,
    backend_delay_frames: Option<u64>,
    backend: Option<&'a BackendObservation>,
    saturation_count: Option<u64>,
    load: PlaybackLoad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputActivityScope {
    OutputInstanceAcrossNativeReopens,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputActivityBoundary {
    CoreAudioSdkEntryCalls,
}

/// Runtime samples only; overflow makes all totals lower bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct OutputActivity {
    pub scope: OutputActivityScope,
    pub measurement_boundary: OutputActivityBoundary,
    pub origin_epochs: Epochs,
    pub native_open_successes: u64,
    pub sdk_write_attempts: u64,
    pub accepted_frames: u64,
    pub sdk_start_attempts: u64,
    pub counter_overflow: bool,
    pub close_confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlaybackProcessingObservation {
    pub resident_bytes: u64,
    pub audio_payload_bytes: Option<usize>,
    pub failure_node: Option<NodeId>,
    pub graph_hash: String,
    #[serde(flatten)]
    pub timing: PlaybackTiming,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streaming: Option<StreamingRuntimeObservation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_boundary: Option<Arc<StreamingReplacementBoundary>>,
    pub saturation_count: u64,
    pub graph_peak: Option<f64>,
    pub prequantization_peak: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StreamingReplacementBoundary {
    pub source_entry_id: QueueEntryId,
    pub source_position_frames: u64,
    pub source_epochs: Epochs,
    pub discarded_output_frames: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StreamingRuntimeObservation {
    pub source_epochs: Epochs,
    pub output_epochs: Epochs,
    /// Frames accepted by this stream in its input rate domain.
    pub source_accepted_frames: u64,
    /// All following frame counters use the native output rate domain.
    pub generated_output_frames: u64,
    pub submission_frontier_frames: u64,
    pub backend_origin_frames: u64,
    pub retained_start_frames: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservedSampleRepresentation {
    Signed16,
    Signed24,
    Signed32,
    Float32,
    Float64,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservedStreamFormat {
    pub sample_rate_hz: f64,
    pub channels: u32,
    pub representation: ObservedSampleRepresentation,
    pub bytes_per_frame: u32,
    pub interleaved: bool,
}
impl From<PcmFormat> for ObservedStreamFormat {
    fn from(format: PcmFormat) -> Self {
        Self {
            sample_rate_hz: f64::from(format.sample_rate_hz()),
            channels: format.channels().count() as u32,
            representation: match format.representation() {
                PcmRepresentation::Signed16 => ObservedSampleRepresentation::Signed16,
                PcmRepresentation::Signed24 => ObservedSampleRepresentation::Signed24,
                PcmRepresentation::Signed32 => ObservedSampleRepresentation::Signed32,
                PcmRepresentation::Float64 => ObservedSampleRepresentation::Float64,
            },
            bytes_per_frame: (format.channels().count() * format.representation().bytes()) as u32,
            interleaved: true,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreservationState {
    Unverified,
    Modified,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BackendObservation {
    pub backend: OutputBackend,
    pub device_identity_sha256: Option<crate::profiles::ProfileObjectHash>,
    /// Actual Rust-owned adapter audio storage; excludes metadata and opaque native storage.
    pub audio_storage_bytes: u64,
    pub client_format: ObservedStreamFormat,
    pub device_format: Option<ObservedStreamFormat>,
    pub measurement_boundary: &'static str,
    pub preservation: PreservationState,
}
impl BackendObservation {
    pub fn core_audio_identity(&self) -> Option<crate::profiles::ProfileObjectHash> {
        (self.backend == OutputBackend::CoreAudio)
            .then_some(self.device_identity_sha256)
            .flatten()
    }
    /// System routes promise the client format; direct routes also promise the observed device mode.
    pub fn verify_exact_pcm_target(
        &self,
        route: crate::control::OutputRoute,
        target: PcmFormat,
    ) -> Result<(), EngineError> {
        let expected = ObservedStreamFormat::from(target);
        let check = |actual: &ObservedStreamFormat| {
            let message = if actual.sample_rate_hz != expected.sample_rate_hz {
                "opened output sample rate differs from the exact PCM target"
            } else if actual.channels != expected.channels {
                "opened output channel layout differs from the exact PCM target"
            } else if actual.representation != expected.representation {
                "opened output sample representation differs from the exact PCM target"
            } else {
                return Ok(());
            };
            Err(EngineError::new(ErrorCode::FormatUnsupported, message))
        };
        check(&self.client_format)?;
        if route == crate::control::OutputRoute::DirectHardware {
            check(self.device_format.as_ref().ok_or(EngineError::new(
                ErrorCode::DeviceUnavailable,
                "exact hardware format requires an observed device mode",
            ))?)?;
        }
        Ok(())
    }
}
#[derive(Debug, Clone)]
pub struct EngineEvent {
    pub epochs: Epochs,
    pub monotonic_ns: u64,
    pub kind: EngineEventKind,
}
#[derive(Debug, Clone)]
pub enum EngineEventKind {
    LocalPrepared {
        observation: LocalPlaybackObservation,
    },
    LocalProgress {
        observation: LocalPlaybackObservation,
    },
    LocalReserved {
        active: QueueEntryId,
        next: Option<QueueEntryId>,
    },
    /// The drained output closed for a queue format change. The reopen needs the next epoch.
    LocalReconfiguring,
    LocalPaused {
        observation: LocalPlaybackObservation,
    },
    LocalStopped {
        observation: Option<LocalPlaybackObservation>,
    },
    LocalCompleted {
        observation: LocalPlaybackObservation,
    },
    LocalFailed {
        code: ErrorCode,
    },
    Prepared,
    Started {
        activation_frame: u64,
    },
    Decoded {
        position_frames: u64,
    },
    Consumed {
        frames: u64,
    },
    EndOfInput,
    Drained,
    Discontinuity,
    OutputReplaced {
        device_id: DeviceId,
    },
    OutputFailed,
    Cancelled {
        request_id: RequestId,
    },
}
#[derive(Debug, Clone, Serialize)]
pub struct StateEvent {
    pub sequence: u64,
    pub revision: u64,
    pub epochs: Epochs,
    pub monotonic_ns: u64,
    pub request_id: Option<RequestId>,
    pub transport: TransportState,
    pub muted: bool,
    pub error: Option<ErrorCode>,
}
#[derive(Debug, Serialize)]
pub struct EventBatch {
    pub gap: bool,
    pub events: Vec<StateEvent>,
    pub snapshot: SessionSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionCheckpoint {
    pub schema_version: u32,
    pub revision: u64,
    pub queue: QueueSnapshot,
    #[serde(default)]
    pub volume_policy: VolumePolicy,
    #[serde(default)]
    pub local_volume_policy: Option<VolumePolicy>,
    #[serde(default)]
    pub configured_profile: Option<crate::profile_control::ProfileCatalogReference>,
    #[serde(default)]
    pub output: Option<OutputConfiguration>,
    #[serde(default)]
    pub graph_intent: Option<Arc<GraphIntent>>,
    #[serde(default)]
    pub profile_catalog: Vec<crate::profile_control::ProfileCatalogReference>,
    #[serde(default)]
    pub profile_associations: Vec<crate::profiles::ProfileAssociation>,
}

#[derive(Clone)]
struct LocalSourceAdmission {
    epochs: Epochs,
    entry_id: QueueEntryId,
    domain: SampleDomain,
}
#[derive(Clone)]
pub struct Session {
    state: SessionSnapshot,
    limits: ControlLimits,
    receipts: VecDeque<Arc<(CommandEnvelope, Receipt)>>,
    transport_record: Option<Arc<(CommandEnvelope, Receipt)>>,
    events: VecDeque<StateEvent>,
    playback_intent: PlaybackIntent,
    queue: LocalQueue,
    local_playback_enabled: bool,
    local_boundary: Option<LocalBoundary>,
    local_admission: Option<LocalSourceAdmission>,
    graph: GraphControl,
    profiles: ProfileControl,
    devices: DeviceControl,
    sources: crate::source::SourceStaging,
    network: crate::network_source::NetworkSources,
    sendspin: crate::sendspin_control::SendspinControl,
    renderer: crate::renderer::RendererControl,
    diagnostics: diagnostics::DiagnosticState,
}
impl Session {
    pub fn new(zone_id: ZoneId, limits: ControlLimits) -> Self {
        Self {
            state: SessionSnapshot {
                profile_worker_busy: false,
                profile_storage_bytes: 0,
                zone_id,
                owner_id: None,
                session_id: None,
                source: None,
                output_id: None,
                transport: TransportState::Idle,
                muted: true,
                listener_muted: false,
                software_gain_db: -40.0,
                software_gain_zero: false,
                epochs: Epochs::default(),
                revision: 0,
                graph_epoch: 0,
                device_epoch: 0,
                event_sequence: 0,
                monotonic_ns: 0,
                audible_position_frames: Some(0),
                decoded_position_frames: 0,
                operation: None,
                error: None,
                seekable: false,
                shutdown_requested: false,
                output: None,
                output_consented: false,
                volume_policy: VolumePolicy::default(),
                local_volume_policy: VolumePolicy::default(),
                configured_profile: None,
                gain_ramp_frames: 0,
                active_entry_id: None,
                reserved_next_entry_id: None,
                sendspin_now_playing: None,
                sendspin_cover_id: None,
                sendspin_retry_ready: false,
                observation: PlaybackState::default(),
            },
            receipts: VecDeque::with_capacity(limits.receipts),
            transport_record: None,
            events: VecDeque::with_capacity(limits.events),
            limits,
            playback_intent: PlaybackIntent::Playing,
            queue: LocalQueue::default(),
            local_playback_enabled: false,
            local_boundary: None,
            local_admission: None,
            graph: GraphControl::default(),
            profiles: ProfileControl::default(),
            devices: DeviceControl::default(),
            sources: crate::source::SourceStaging::default(),
            network: crate::network_source::NetworkSources::default(),
            sendspin: crate::sendspin_control::SendspinControl::default(),
            renderer: crate::renderer::RendererControl::default(),
            diagnostics: diagnostics::DiagnosticState::default(),
        }
    }
    pub fn new_owner(zone_id: ZoneId, owner_id: OwnerId, limits: ControlLimits) -> Self {
        let mut session = Self::new(zone_id, limits);
        session.state.owner_id = Some(owner_id);
        session.state.audible_position_frames = None;
        session
    }
    pub fn enable_local_playback(&mut self) {
        self.local_playback_enabled = true;
    }
    pub fn wants_playback(&self) -> bool {
        matches!(self.playback_intent, PlaybackIntent::Playing)
    }
    pub fn receipt_capacity(&self) -> usize {
        self.limits.receipts
    }
    /// Looks up a Stop without dispatching a command or changing owner state.
    pub fn retained_stop_receipt(&self, stop: &CommandEnvelope) -> Option<&Receipt> {
        if !matches!(stop.payload, Command::Stop) {
            return None;
        }
        self.transport_record
            .iter()
            .chain(self.receipts.iter())
            .find(|record| record.0 == *stop)
            .map(|record| &record.1)
    }
    pub fn pending_local_stop_request(&self) -> Option<&RequestId> {
        let record = self.transport_record.as_ref()?;
        (self.state.source == Some(SourceKind::LocalFile)
            && self.local_boundary == Some(LocalBoundary::Stop)
            && self.state.operation.as_ref() == Some(&record.0.request_id)
            && record.1.status == ReceiptStatus::Accepted
            && matches!(record.0.payload, Command::Stop | Command::OwnerShutdown))
        .then_some(&record.0.request_id)
    }
    pub fn restore_owner(
        zone_id: ZoneId,
        owner_id: OwnerId,
        limits: ControlLimits,
        checkpoint: SessionCheckpoint,
    ) -> Result<Self, EngineError> {
        if checkpoint.schema_version != 1 {
            return Err(EngineError::new(
                ErrorCode::CapabilityUnsupported,
                "unsupported checkpoint version",
            ));
        }
        if checkpoint.configured_profile.is_some() && checkpoint.local_volume_policy.is_none() {
            return Err(crate::profile_control::INVALID);
        }
        let mut session = Self::new_owner(zone_id, owner_id, limits);
        session.queue = LocalQueue::restore(checkpoint.queue)?;
        crate::profile_control::validate_catalog(
            &checkpoint.profile_catalog,
            checkpoint.profile_catalog.capacity(),
        )?;
        session.profiles.references = checkpoint.profile_catalog;
        session.profiles.associations = checkpoint.profile_associations;
        session.validate_profile_associations(false)?;
        // Terminal observations can exhaust an owner after its last persisted command.
        session.state.revision = if checkpoint
            .revision
            .checked_add(RESTART_REVISION_HEADROOM)
            .is_none()
        {
            0
        } else {
            checkpoint.revision
        };
        if let Some(output) = &checkpoint.output {
            output.validate()?;
        }
        session.state.output = checkpoint.output;
        if let Some(intent) = checkpoint.graph_intent {
            intent.graph.validate_structure()?;
            session.graph.configured = Some(intent);
        }
        session.state.local_volume_policy = checkpoint
            .local_volume_policy
            .unwrap_or_else(|| checkpoint.volume_policy.clone());
        session.state.local_volume_policy.disarm();
        session.state.configured_profile = checkpoint.configured_profile;
        session.state.volume_policy = checkpoint.volume_policy;
        session.state.volume_policy.disarm();
        let persisted = crate::profiles::ProfileVolumeIntent {
            mode: VolumeMode::Software,
            software_cap_db: session.state.volume_policy.software_cap_db(),
            hardware_cap_db: session.state.volume_policy.hardware_cap_db(),
        };
        if persisted.effective_policy(&session.state.local_volume_policy)?
            != session.state.volume_policy
            || session.state.configured_profile.is_none()
                && session.state.volume_policy != session.state.local_volume_policy
        {
            return Err(crate::profile_control::INVALID);
        }
        if let Some(reference) = &session.state.configured_profile {
            crate::profile_control::validate_catalog(std::slice::from_ref(reference), 1)?;
            if !session.profiles.references.contains(reference)
                || session.graph.configured.is_none()
            {
                return Err(crate::profile_control::INVALID);
            }
        }
        session.state.software_gain_db =
            (-40.0_f64).min(session.state.volume_policy.software_cap_db());
        session.state.transport = TransportState::Paused;
        session.playback_intent = PlaybackIntent::Paused;
        Ok(session)
    }
    pub fn queue_snapshot(&self) -> QueueSnapshot {
        self.queue.snapshot()
    }
    pub fn checkpoint(&self) -> SessionCheckpoint {
        SessionCheckpoint {
            schema_version: 1,
            revision: self.state.revision,
            queue: self.queue.snapshot(),
            volume_policy: self.state.volume_policy.clone(),
            local_volume_policy: Some(self.state.local_volume_policy.clone()),
            configured_profile: self.state.configured_profile.clone(),
            output: self.state.output.clone(),
            graph_intent: self.graph.configured.clone(),
            profile_catalog: self.profiles.references.clone(),
            profile_associations: self.profiles.associations.clone(),
        }
    }
    pub fn shutdown_requested(&self) -> bool {
        self.state.shutdown_requested
    }
    pub fn has_pcm_processing(&self) -> bool {
        self.graph.configured.is_some() || self.graph.active.is_some()
    }
    fn current_sample_domain(&self) -> Option<SampleDomain> {
        if self.state.source != Some(SourceKind::LocalFile) {
            return Some(SampleDomain::Pcm);
        }
        if self.state.observation.local().is_some() {
            return Some(self.state.sample_domain());
        }
        self.local_admission
            .as_ref()
            .filter(|admission| {
                admission.epochs == self.state.epochs
                    && Some(&admission.entry_id) == self.state.active_entry_id.as_ref()
            })
            .map(|admission| admission.domain)
    }
    fn measured_playback_facts(&self) -> Option<MeasuredPlaybackFacts<'_>> {
        if let Some(p) = self.state.observation.sendspin() {
            let active = self.graph.active.as_ref()?;
            let processing = p.processing?;
            let format = p.received_format.format?;
            if p.phase != crate::sendspin_source::SendspinTransportPhase::Streaming
                || processing.graph_epoch != self.state.graph_epoch
                || p.output_format.format != Some(format)
                || active.source_format != format
            {
                return None;
            }
            return Some(MeasuredPlaybackFacts {
                format,
                modified: true,
                input_peak: None,
                output_peak: None,
                backend_delay_frames: None,
                backend: None,
                saturation_count: Some(processing.saturation_count),
                load: PlaybackLoad::unsupported(),
            });
        }
        if let Some(p) = self.state.observation.network() {
            Some(MeasuredPlaybackFacts {
                format: p.format,
                modified: p.modified,
                input_peak: p.input_peak,
                output_peak: p.output_peak,
                backend_delay_frames: p.backend_delay_frames,
                backend: p.backend.as_ref(),
                saturation_count: p.processing.as_ref().map(|p| p.saturation_count),
                load: p.load,
            })
        } else {
            self.state.observation.pcm().map(|p| MeasuredPlaybackFacts {
                format: p.format,
                modified: p.modified,
                input_peak: p.input_peak,
                output_peak: p.output_peak,
                backend_delay_frames: p.backend_delay_frames,
                backend: p.backend.as_ref(),
                saturation_count: p.processing.as_ref().map(|p| p.saturation_count),
                load: p.load,
            })
        }
    }
    pub fn snapshot(&self) -> SessionSnapshot {
        let mut state = self.state.clone();
        state.sendspin_retry_ready = state.transport == TransportState::Failed
            && self
                .sendspin
                .error
                .is_some_and(|(epoch, _)| epoch == state.epochs.session)
            && self.sendspin.connection.is_none()
            && !self.sendspin.credential_recovery_required;
        if let Some(connection) = self.displaying_sendspin() {
            state.sendspin_now_playing = connection.track.clone();
            state.sendspin_cover_id = connection
                .cover
                .as_ref()
                .map(|_| connection.cover_generation);
        }
        state.profile_storage_bytes = self.profile_storage_bytes();
        state.profile_worker_busy = self.profile_worker_busy();
        state
    }
    pub fn events_since(&self, cursor: u64) -> EventBatch {
        EventBatch {
            gap: self.event_history_gap(cursor),
            events: self
                .events
                .iter()
                .filter(|e| e.sequence > cursor)
                .cloned()
                .collect(),
            snapshot: self.snapshot(),
        }
    }
    fn event_history_gap(&self, cursor: u64) -> bool {
        let oldest = self
            .events
            .front()
            .map_or(self.state.event_sequence.saturating_add(1), |e| e.sequence);
        cursor > self.state.event_sequence || cursor.saturating_add(1) < oldest
    }
    fn active_local_cover(&self) -> Option<Arc<crate::queue::QueueCover>> {
        self.state
            .active_entry_id
            .as_ref()
            .filter(|_| self.state.source == Some(SourceKind::LocalFile))
            .and_then(|id| self.queue.covers.get(id))
    }

    fn replay_receipt(&self, command: &CommandEnvelope, original: &Receipt) -> Receipt {
        let mut reply = original.clone();
        if matches!(
            command.payload,
            Command::QueueCover {
                include_detail: true
            }
        ) && let Some(QueryResult::QueueCover(read)) = &mut reply.result
            && let Some(saved) = &read.cover
        {
            // The retained thumb shares its pixels with the exact prepared image.
            let current = self.active_local_cover().filter(|cover| {
                original.epochs.session == self.state.epochs.session
                    && cover.entry_id == saved.entry_id
                    && Arc::ptr_eq(&cover.image.rgba, &saved.image.rgba)
            });
            if current.is_none() {
                reply.status = ReceiptStatus::Rejected;
                reply.error = Some(EngineError::new(
                    ErrorCode::StaleRevision,
                    "refresh the current local cover",
                ));
                reply.result = None;
                return reply;
            }
            read.cover = current;
        }
        reply
    }

    fn receipt(
        &self,
        c: &CommandEnvelope,
        status: ReceiptStatus,
        error: Option<EngineError>,
    ) -> Receipt {
        self.profile_aware_receipt(c, status, error, None)
    }
    fn profile_aware_receipt(
        &self,
        c: &CommandEnvelope,
        status: ReceiptStatus,
        error: Option<EngineError>,
        alsa_identity: Option<crate::profiles::ProfileObjectHash>,
    ) -> Receipt {
        Receipt {
            request_id: c.request_id.clone(),
            zone_id: c.zone_id.clone(),
            session_id: c.session_id.clone(),
            status,
            error,
            revision: self.state.revision,
            epochs: self.state.epochs,
            activation_frame: None,
            result: if status == ReceiptStatus::Accepted && c.payload.starts_diagnostic_work() {
                self.diagnostic_artifact_reply(&c.request_id)
            } else if status == ReceiptStatus::Applied {
                match c.payload {
                    Command::RendererGet {}
                    | Command::RendererGrantsReplace { .. }
                    | Command::RendererGrantsRevoke { .. }
                    | Command::RendererCallbackGrantsReplace { .. }
                    | Command::RendererCallbackGrantsRevoke { .. }
                    | Command::RendererSubscription { .. }
                    | Command::RendererRequest { .. } => {
                        Some(QueryResult::Renderer(self.renderer_snapshot()))
                    }
                    Command::NetworkGet {}
                    | Command::NetworkGrantsReplace { .. }
                    | Command::NetworkGrantsRevoke { .. } => {
                        Some(QueryResult::Network(self.network_snapshot()))
                    }
                    Command::SendspinGet {} => {
                        Some(QueryResult::Sendspin(self.sendspin_snapshot()))
                    }
                    Command::SourcesGet {} | Command::SourceStageUri { .. } => {
                        Some(QueryResult::Sources(self.sources.snapshot()))
                    }
                    Command::State => Some(QueryResult::State(Box::new(self.snapshot()))),
                    Command::SignalPathGet {}
                    | Command::SignalPathStages {}
                    | Command::MetricsGet {}
                    | Command::FixedArmingGet {} => {
                        self.diagnostic_query(&c.payload).ok().flatten()
                    }
                    Command::EventsGet { ref cursor } => self
                        .diagnostic_events(cursor.as_ref())
                        .ok()
                        .map(|read| QueryResult::Events(Arc::new(read))),
                    Command::DiagnosticsPreview { .. } => {
                        self.diagnostic_preview_reply(&c.request_id)
                    }
                    Command::DiagnosticsCancel { .. } => {
                        self.diagnostic_cancel_reply(&c.request_id)
                    }
                    Command::SendspinCover { include_detail, .. } => self
                        .sendspin_cover()
                        .map(|cover| QueryResult::SendspinCover(cover.for_read(include_detail))),
                    Command::QueueCover { include_detail } => {
                        let cover = self
                            .active_local_cover()
                            .map(|cover| cover.for_read(include_detail));
                        Some(QueryResult::QueueCover(crate::queue::QueueCoverRead {
                            cover,
                        }))
                    }
                    Command::QueueDisplay { offset, limit } => self
                        .queue
                        .display_page(offset, limit)
                        .ok()
                        .map(QueryResult::QueueDisplay),
                    Command::QueueGet { offset, limit } => {
                        self.queue.page(offset, limit).ok().map(QueryResult::Queue)
                    }
                    Command::DevicesEvidenceCapabilities {} => {
                        Some(QueryResult::DeviceEvidenceCapabilities(
                            self.device_evidence_capabilities(),
                        ))
                    }
                    Command::Capabilities => Some(QueryResult::Capabilities(Capabilities {
                        diagnostics: crate::diagnostics::DiagnosticCapabilities::default(),
                        devices: Arc::new(self.device_capabilities()),
                        schema_version: 1,
                        sources: if self.local_playback_enabled {
                            let mut sources = vec![SourceKind::LocalFile];
                            if self.network.enabled {
                                sources.push(SourceKind::HttpFlac);
                            }
                            if self.sendspin.configured {
                                sources.push(SourceKind::Sendspin);
                            }
                            sources
                        } else if self.state.owner_id.is_some() {
                            vec![]
                        } else {
                            vec![SourceKind::Virtual]
                        },
                        physical_output: self.local_playback_enabled,
                        output_activity: OutputActivityCapabilities {
                            backends: if self.local_playback_enabled && cfg!(target_os = "macos") {
                                vec![OutputBackend::CoreAudio]
                            } else {
                                vec![]
                            },
                            scope: OutputActivityScope::OutputInstanceAcrossNativeReopens,
                            measurement_boundary: OutputActivityBoundary::CoreAudioSdkEntryCalls,
                        },
                        profiles: crate::profile_control::ProfileCapabilities {
                            save: true,
                            manual_resolution: true,
                            exact_associations: self.local_playback_enabled
                                && cfg!(any(target_os = "linux", target_os = "macos")),
                            exact_association_backends: if self.local_playback_enabled
                                && cfg!(target_os = "macos")
                            {
                                vec![OutputBackend::CoreAudio]
                            } else if self.local_playback_enabled && cfg!(target_os = "linux") {
                                vec![OutputBackend::Alsa]
                            } else {
                                vec![]
                            },
                            apply: self.local_playback_enabled,
                            application: crate::profile_control::ProfileApplicationCapabilities {
                                volume_modes: vec![VolumeMode::Software, VolumeMode::Fixed],
                                fixed_requires_current_arming: true,
                                fixed_requires_unity_gain: true,
                                fixed_requires_zero_gain_ramp: true,
                                requires_current_output: true,
                                requires_output_consent: true,
                                requires_matching_fidelity: true,
                                live_selected_profile_update: false,
                                finite_aggregate_src_latency: false,
                            },
                            correction_import: true,
                            packages: true,
                            package: crate::profile_control::ProfilePackageCapabilities::default(),
                            max_profiles: crate::profiles::MAX_PROFILES,
                            max_page: crate::profile_control::MAX_PROFILE_PAGE,
                            max_profile_bytes: crate::profiles::MAX_PROFILE_BYTES,
                            max_graph_bytes: crate::graph::MAX_GRAPH_INTENT_BYTES,
                        },
                    })),
                    Command::GraphInspect {} => {
                        Some(QueryResult::GraphInspection(self.graph_inspection()))
                    }
                    _ => self.profile_query(&c.payload, alsa_identity).ok().flatten(),
                }
            } else if c.payload.is_package() && error.is_some() {
                Some(QueryResult::ProfilePackageIssue(
                    crate::profile_control::ProfilePackageIssue {
                        reason: if error
                            .is_some_and(|e| e.message == "profile package ID already exists")
                        {
                            crate::profile_control::ProfilePackageReason::IdentityCollision
                        } else if error.is_some_and(|e| e.code == ErrorCode::ResourceBudgetExceeded)
                        {
                            crate::profile_control::ProfilePackageReason::ResourceLimit
                        } else {
                            crate::profile_control::ProfilePackageReason::InvalidObject
                        },
                        object: None,
                        filesystem_state: crate::profile_control::PackageFilesystemState::Unchanged,
                    },
                ))
            } else {
                None
            },
        }
    }
    fn log(&mut self, request_id: Option<RequestId>) {
        self.capture_renderer_events();
        if self.events.len() == self.limits.events {
            self.events.pop_front();
        }
        self.events.push_back(StateEvent {
            sequence: self.state.event_sequence,
            revision: self.state.revision,
            epochs: self.state.epochs,
            monotonic_ns: self.state.monotonic_ns,
            request_id,
            transport: self.state.transport,
            muted: self.state.muted,
            error: self.state.error,
        });
    }
    fn finish_pending(
        &mut self,
        status: ReceiptStatus,
        error: Option<EngineError>,
        activation_frame: Option<u64>,
    ) {
        self.local_boundary = None;
        if let Some(id) = self.state.operation.take()
            && let Some(prior) = self.transport_record.as_ref()
            && prior.0.request_id == id
        {
            let mut updated = (**prior).clone();
            let receipt = &mut updated.1;
            receipt.status = status;
            receipt.error = error;
            receipt.activation_frame = activation_frame;
            receipt.revision = self.state.revision;
            receipt.epochs = self.state.epochs;
            if status == ReceiptStatus::Applied
                && matches!(
                    updated.0.payload,
                    Command::NetworkGrantsReplace { .. } | Command::NetworkGrantsRevoke { .. }
                )
            {
                receipt.result = Some(QueryResult::Network(self.network_snapshot()));
            }
            if status == ReceiptStatus::Applied && updated.0.payload.is_renderer() {
                receipt.result = Some(QueryResult::Renderer(self.renderer_snapshot()));
            }
            let updated = Arc::new(updated);
            if let Some(slot) = self
                .receipts
                .iter_mut()
                .find(|slot| Arc::ptr_eq(slot, prior))
            {
                *slot = updated.clone();
            }
            self.transport_record = Some(updated);
        }
    }
    pub fn submit(&mut self, command: CommandEnvelope) -> Receipt {
        self.submit_with_commit(command, |_| Ok(()))
    }
    /// Publishes a staged mutation only after the durable commit succeeds.
    pub fn submit_with_commit(
        &mut self,
        command: CommandEnvelope,
        commit: impl FnOnce(&Session) -> Result<(), EngineError>,
    ) -> Receipt {
        self.submit_with_queue_expansion(command, |_| Err(STATE), commit)
    }
    /// Resolves a directory only after target, revision, and retry validation.
    pub fn submit_with_queue_expansion(
        &mut self,
        command: CommandEnvelope,
        expand: impl FnOnce(&str) -> Result<Vec<String>, EngineError>,
        commit: impl FnOnce(&Session) -> Result<(), EngineError>,
    ) -> Receipt {
        self.submit_with_graph_effects(
            command,
            self.network.admission_ns.max(self.state.monotonic_ns),
            expand,
            commit,
        )
    }
    /// Admits graph jobs through the same staged session and durable mutation hook.
    pub fn submit_with_graph_effects(
        &mut self,
        command: CommandEnvelope,
        now_ns: u64,
        expand: impl FnOnce(&str) -> Result<Vec<String>, EngineError>,
        commit: impl FnOnce(&Session) -> Result<(), EngineError>,
    ) -> Receipt {
        self.submit_with_network_effects(command, now_ns, expand, |_, _| Err(STATE), commit)
    }
    /// Validates staged network policy before committing any new authority.
    pub fn submit_with_network_effects(
        &mut self,
        command: CommandEnvelope,
        now_ns: u64,
        expand: impl FnOnce(&str) -> Result<Vec<String>, EngineError>,
        validate_network: impl FnOnce(&Session, &CommandEnvelope) -> Result<(), EngineError>,
        commit: impl FnOnce(&Session) -> Result<(), EngineError>,
    ) -> Receipt {
        self.submit_with_ingress(
            command,
            now_ns,
            RendererIngress::Local,
            expand,
            validate_network,
            commit,
        )
    }

    /// Uses the opening just confirmed on the owner's live native PCM for this request only.
    pub fn submit_with_checked_profile_opening(
        &mut self,
        command: CommandEnvelope,
        now_ns: u64,
        opening: Arc<crate::devices::OpenedOutputObservation>,
        commit: impl FnOnce(&Session) -> Result<(), EngineError>,
    ) -> Receipt {
        if !matches!(
            command.payload,
            Command::ProfilesBind { .. } | Command::ProfilesResolve { .. }
        ) {
            return self.receipt(&command, ReceiptStatus::Rejected, Some(STATE));
        }
        self.submit_with_ingress(
            command,
            now_ns,
            RendererIngress::CheckedProfile(opening),
            |_| Err(STATE),
            |_, _| Err(STATE),
            commit,
        )
    }

    fn submit_with_ingress(
        &mut self,
        command: CommandEnvelope,
        now_ns: u64,
        ingress: RendererIngress,
        expand: impl FnOnce(&str) -> Result<Vec<String>, EngineError>,
        validate_network: impl FnOnce(&Session, &CommandEnvelope) -> Result<(), EngineError>,
        commit: impl FnOnce(&Session) -> Result<(), EngineError>,
    ) -> Receipt {
        let observed_peer = match &ingress {
            RendererIngress::Peer(peer) => Some(*peer),
            _ => None,
        };
        let alsa_identity = match &ingress {
            RendererIngress::CheckedProfile(opened)
                if self.alsa_profile_opening(&command).as_ref() == Some(opened) =>
            {
                opened.negotiation.device_identity_sha256
            }
            _ => None,
        };
        let renderer_application = match ingress {
            RendererIngress::Graph(binding) => Some(binding),
            _ => None,
        };
        if let Err(error) = self.expire_network_authority(now_ns) {
            return self.receipt(&command, ReceiptStatus::Rejected, Some(error));
        }
        if let Err(error) = self.validate_renderer_ingress(&command, observed_peer, now_ns) {
            return self.receipt(&command, ReceiptStatus::Rejected, Some(error));
        }
        if let Some(binding) = &renderer_application {
            if let Err(error) = self.validate_renderer_graph_submission(&command, binding, now_ns) {
                return self.receipt(&command, ReceiptStatus::Rejected, Some(error));
            }
        } else if matches!(command.payload, Command::GraphCommit { .. })
            && self.renderer_ready_graph_binding().is_some()
        {
            return self.receipt(&command, ReceiptStatus::Rejected, Some(STALE));
        }
        self.expire_graph_work(now_ns);
        self.expire_profile_work(now_ns);
        self.expire_diagnostic_work(now_ns);
        self.expire_diagnostic_candidate(now_ns);
        if let Some(record) = self.diagnostic_record(&command.request_id) {
            return self.replay_graph_record(&command, record);
        }
        if let Some(record) = self.device_receipt(&command.request_id) {
            return self.replay_graph_record(&command, record);
        }
        if let Some(record) = self.profile_receipt(&command.request_id) {
            return self.replay_graph_record(&command, record);
        }
        if let Some(record) = self.live_graph_receipt(&command.request_id) {
            return self.replay_graph_record(&command, record);
        }
        if let Some(record) = self.transport_record.as_ref()
            && record.0.request_id == command.request_id
        {
            return self.replay_graph_record(&command, record);
        }
        if let Some(record) = self
            .receipts
            .iter()
            .find(|record| record.0.request_id == command.request_id)
        {
            return if record.0 == command {
                self.replay_receipt(&command, &record.1)
            } else {
                self.receipt(
                    &command,
                    ReceiptStatus::Rejected,
                    Some(EngineError::new(
                        ErrorCode::AssetInvalid,
                        "request ID reused for different content",
                    )),
                )
            };
        }
        if let Some(binding) = &renderer_application {
            // An accepted commit consumes Ready; exact retries use the retained receipt above.
            if let Err(error) = self.validate_renderer_graph_phase(&command, binding) {
                return self.receipt(&command, ReceiptStatus::Rejected, Some(error));
            }
        }
        // Do not retain structurally oversized intent, including rejected commands.
        if let Err(error) = command.validate_retained_storage() {
            return self.receipt(&command, ReceiptStatus::Rejected, Some(error));
        }
        let mut staged = self.clone();
        if renderer_application.is_none()
            && matches!(
                command.payload,
                Command::GraphPrepare { .. }
                    | Command::GraphValidate { .. }
                    | Command::ProfilesPrepare { .. }
            )
            && staged.renderer.continuation.is_some()
        {
            staged.renderer.continuation = None;
            staged.invalidate_graph_work(EngineError::new(
                ErrorCode::OperationCancelled,
                "local graph operation replaced renderer continuation",
            ));
        }
        let result = staged
            .apply_command(&command, now_ns, expand, alsa_identity)
            .and_then(|status| {
                if let Some(binding) = renderer_application {
                    staged.bind_renderer_graph_operation(binding, &command.payload)?;
                }
                Ok(status)
            });
        let receipt = match result {
            Ok(status) => {
                staged.expire_renderer_subscriptions(now_ns);
                staged.capture_renderer_events();
                let proposed = staged.profile_aware_receipt(&command, status, None, alsa_identity);
                if let Err(error) = self.validate_network_retention(&staged, &command) {
                    return self.receipt(&command, ReceiptStatus::Rejected, Some(error));
                }
                let renderer_play = matches!(
                    &command.payload,
                    Command::RendererRequest {
                        action: crate::renderer::RendererAction::Play { .. },
                        ..
                    }
                ) && self.network.active.as_ref().map(|s| &s.binding)
                    != staged.network.active.as_ref().map(|s| &s.binding);
                let effect_command = if renderer_play {
                    self.renderer_network_start(&command)
                } else {
                    None
                };
                if (command.payload.is_network() || renderer_play)
                    && !command.payload.is_query()
                    && let Err(error) =
                        validate_network(&staged, effect_command.as_ref().unwrap_or(&command))
                {
                    let rejected = self.receipt(&command, ReceiptStatus::Rejected, Some(error));
                    return self.retain_network_rejection(command, rejected);
                }
                if let Err(error) = self.validate_diagnostic_admission(&staged, &command, &proposed)
                {
                    return self.receipt(&command, ReceiptStatus::Rejected, Some(error));
                }
                if let Err(error) = staged.validate_profile_receipt_admission(&command, &proposed) {
                    return self.receipt(&command, ReceiptStatus::Rejected, Some(error));
                }
                let persisted = if staged.state.revision != self.state.revision
                    || command.payload.prepares_graph()
                    || command.payload.is_profile_save()
                    || command.payload.starts_diagnostic_work()
                    || matches!(
                        command.payload,
                        Command::DevicesList { .. }
                            | Command::DevicesInspect { .. }
                            | Command::DevicesEvidence { .. }
                    ) {
                    commit(&staged)
                } else {
                    Ok(())
                };
                match persisted {
                    Ok(()) => {
                        *self = staged;
                        proposed
                    }
                    Err(error) => {
                        let mut receipt =
                            self.receipt(&command, ReceiptStatus::Failed, Some(error));
                        if command.payload.starts_diagnostic_work() {
                            receipt.result = staged.refused_diagnostic_dispatch(now_ns);
                        }
                        receipt
                    }
                }
            }
            Err(error) => self.receipt(&command, ReceiptStatus::Rejected, Some(error)),
        };
        if self.validate_network_retention(self, &command).is_err() {
            return self.receipt(
                &command,
                ReceiptStatus::Rejected,
                Some(crate::network_source::BUDGET),
            );
        }
        if self
            .validate_diagnostic_admission(self, &command, &receipt)
            .is_err()
        {
            return self.receipt(
                &command,
                ReceiptStatus::Rejected,
                Some(crate::diagnostics::DIAGNOSTIC_BUDGET),
            );
        }
        if self
            .validate_profile_receipt_admission(&command, &receipt)
            .is_err()
        {
            if receipt.status == ReceiptStatus::Rejected {
                return receipt;
            }
            return self.receipt(
                &command,
                ReceiptStatus::Rejected,
                Some(crate::profile_control::BUDGET),
            );
        }
        if self.receipts.len() == self.limits.receipts {
            self.receipts.pop_front();
        }
        let mut retained = receipt.clone();
        if let Some(QueryResult::QueueCover(read)) = &mut retained.result {
            // Only live prepared media owns detail pixels. History shares just the thumbnail.
            read.cover = read.cover.as_ref().map(|cover| cover.for_read(false));
        }
        let record = Arc::new((command, retained));
        self.retain_diagnostic_observation(&record.0.payload);
        self.retain_diagnostic_record(record.clone());
        self.retain_graph_record(record.clone());
        self.retain_profile_receipt(record.clone());
        self.retain_device_record(record.clone());
        if receipt.status == ReceiptStatus::Accepted
            && self.state.operation.as_ref() == Some(&record.0.request_id)
        {
            self.transport_record = Some(record.clone());
        }
        self.receipts.push_back(record);
        receipt
    }
    fn apply_command(
        &mut self,
        command: &CommandEnvelope,
        now_ns: u64,
        expand: impl FnOnce(&str) -> Result<Vec<String>, EngineError>,
        alsa_identity: Option<crate::profiles::ProfileObjectHash>,
    ) -> Result<ReceiptStatus, EngineError> {
        command.validate()?;
        if command.zone_id != self.state.zone_id {
            return Err(STALE);
        }
        if command.payload.is_diagnostic_artifact()
            && (self.state.owner_id.is_none()
                || command.session_id.is_some() && command.session_id != self.state.session_id)
        {
            return Err(STALE);
        }
        if self.state.shutdown_requested
            && (command.payload.starts_diagnostic_work()
                || command.payload.is_profile_save()
                || command.payload.prepares_graph()
                || matches!(
                    command.payload,
                    Command::DevicesList { .. }
                        | Command::DevicesInspect { .. }
                        | Command::DevicesEvidence { .. }
                ))
        {
            return Err(EngineError::new(
                ErrorCode::SourceBusy,
                "owner shutdown has stopped job admission",
            ));
        }
        if let Command::SendspinCover { cover_id, .. } = command.payload {
            if command.owner_id.is_none()
                || command.session_id.is_none()
                || command.expected_revision.is_none()
            {
                return Err(STALE);
            }
            if !self
                .displaying_sendspin()
                .is_some_and(|c| c.cover.is_some() && c.cover_generation == cover_id)
            {
                return Err(EngineError::new(
                    ErrorCode::StaleRevision,
                    "refresh the displayed cover",
                ));
            }
        }
        if matches!(
            command.payload,
            Command::QueueCover { .. } | Command::SendspinCover { .. }
        ) {
            if command.owner_id.is_some() && command.owner_id != self.state.owner_id
                || command.session_id.is_some() && command.session_id != self.state.session_id
            {
                return Err(STALE);
            }
            if command
                .expected_revision
                .is_some_and(|revision| revision != self.state.revision)
            {
                return Err(EngineError::new(
                    ErrorCode::StaleRevision,
                    "refresh expected revision",
                ));
            }
        }
        if (command.payload.is_diagnostic() || command.payload.is_diagnostic_artifact())
            && command.owner_id.is_some()
            && command.owner_id != self.state.owner_id
        {
            return Err(STALE);
        }
        if !command.payload.is_query()
            && self.state.owner_id.is_some()
            && command.owner_id != self.state.owner_id
        {
            return Err(STALE);
        }
        if matches!(
            command.payload,
            Command::Mute { .. } | Command::VolumeSilence | Command::VolumeFactoryDefaults
        ) && command.session_id.is_some()
            && command.session_id != self.state.session_id
        {
            return Err(STALE);
        }
        if (matches!(command.payload, Command::SourceStageUri { .. })
            || matches!(
                command.payload,
                Command::NetworkGrantsReplace { .. }
                    | Command::NetworkGrantsRevoke { .. }
                    | Command::RendererGrantsReplace { .. }
                    | Command::RendererGrantsRevoke { .. }
                    | Command::RendererCallbackGrantsReplace { .. }
                    | Command::RendererCallbackGrantsRevoke { .. }
                    | Command::RendererSubscription { .. }
            ))
            && command.session_id.is_some()
            && command.session_id != self.state.session_id
        {
            return Err(STALE);
        }
        if !matches!(
            command.payload,
            Command::Start { .. }
                | Command::NetworkStartHttpFlac { .. }
                | Command::NetworkGet {}
                | Command::SendspinStart { .. }
                | Command::SendspinGet {}
                | Command::NetworkGrantsReplace { .. }
                | Command::NetworkGrantsRevoke { .. }
                | Command::Mute { .. }
                | Command::State
                | Command::SignalPathGet {}
                | Command::SignalPathStages {}
                | Command::MetricsGet {}
                | Command::FixedArmingGet {}
                | Command::EventsGet { .. }
                | Command::DiagnosticsPreview { .. }
                | Command::DiagnosticsExport { .. }
                | Command::DiagnosticsInspect { .. }
                | Command::DiagnosticsCancel { .. }
                | Command::Capabilities
                | Command::DevicesEvidenceCapabilities {}
                | Command::DevicesEvidence { .. }
                | Command::DevicesList { .. }
                | Command::DevicesInspect { .. }
                | Command::QueueGet { .. }
                | Command::QueueDisplay { .. }
                | Command::QueueCover { .. }
                | Command::SendspinCover { .. }
                | Command::SourcesGet { .. }
                | Command::RendererGet {}
                | Command::RendererGrantsReplace { .. }
                | Command::RendererGrantsRevoke { .. }
                | Command::RendererCallbackGrantsReplace { .. }
                | Command::RendererCallbackGrantsRevoke { .. }
                | Command::RendererSubscription { .. }
                | Command::RendererRequest { .. }
                | Command::SourceStageUri { .. }
                | Command::GraphInspect { .. }
                | Command::QueueAppend { .. }
                | Command::QueueAppendDirectory { .. }
                | Command::QueueRemove { .. }
                | Command::QueueMove { .. }
                | Command::QueueSelect { .. }
                | Command::OwnerShutdown
                | Command::OutputSelect { .. }
                | Command::OutputChoose { .. }
                | Command::OutputConsent { .. }
                | Command::VolumeSet { .. }
                | Command::VolumeSetGuarded { .. }
                | Command::VolumeSilence
                | Command::VolumeFactoryDefaults
                | Command::VolumeCaps { .. }
                | Command::FixedArm { .. }
        ) && !command.payload.is_profile()
            && !(matches!(command.payload, Command::Stop)
                && self.profile_worker_busy()
                && command.session_id == self.state.session_id)
            && (command.session_id.is_none() || command.session_id != self.state.session_id)
        {
            return Err(STALE);
        }
        if command.payload.starts_diagnostic_work() {
            return self.admit_diagnostic_artifact(command, now_ns);
        }
        if matches!(command.payload, Command::DiagnosticsCancel { .. }) {
            return self.apply_diagnostic_cancel(command);
        }
        if command.payload.is_query() {
            if let Command::EventsGet { cursor } = &command.payload {
                self.diagnostic_events(cursor.as_ref())?;
            }
            if let Command::DiagnosticsPreview { playback_test } = &command.payload {
                self.prepare_diagnostic_preview(
                    &command.request_id,
                    now_ns,
                    playback_test.as_deref(),
                )?;
            }
            self.diagnostic_query(&command.payload)?;
            if matches!(
                command.payload,
                Command::DevicesList { .. }
                    | Command::DevicesInspect { .. }
                    | Command::DevicesEvidence { .. }
            ) {
                return self.admit_device_query(command);
            }
            self.profile_query(&command.payload, alsa_identity)?;
            if let Command::QueueGet { offset, limit } | Command::QueueDisplay { offset, limit } =
                command.payload
            {
                self.queue.page(offset, limit)?;
            }
            return Ok(ReceiptStatus::Applied);
        }
        if matches!(command.payload, Command::OutputChoose { .. })
            && (command.owner_id.is_none()
                || command.session_id != self.state.session_id
                || self.state.shutdown_requested)
        {
            return Err(STALE);
        }
        let guarded_volume = if let Command::VolumeSetGuarded {
            observed,
            observed_revision,
            ..
        } = &command.payload
        {
            if command.owner_id.is_none()
                || command.session_id != self.state.session_id
                || command
                    .expected_revision
                    .is_none_or(|revision| revision > self.state.revision || *observed_revision > revision)
                // A repeated Silence leaves the boolean unchanged. Never rebase an old zero-based gesture.
                || observed.software_gain_zero && *observed_revision != self.state.revision
                || self.state.volume_observation().as_ref() != Some(observed.as_ref())
            {
                return Err(EngineError::new(
                    ErrorCode::StaleRevision,
                    "volume context changed; review the current output",
                ));
            }
            true
        } else {
            false
        };
        // Stop reduces output for the exact observed session even if another control advances its revision.
        let stopping_observed_session = matches!(command.payload, Command::Stop)
            && command.owner_id == self.state.owner_id
            && command.session_id.is_some()
            && command.session_id == self.state.session_id
            && command.expected_revision.is_some();
        if !matches!(
            command.payload,
            Command::Mute { muted: true } | Command::VolumeSilence
        ) && !stopping_observed_session
            && !guarded_volume
            && command.expected_revision != Some(self.state.revision)
        {
            return Err(EngineError::new(
                ErrorCode::StaleRevision,
                "refresh expected revision",
            ));
        }
        let plain_seek;
        let command = if let Command::SeekEntry { entry_id, position } = &command.payload {
            if self.state.source != Some(SourceKind::LocalFile)
                || self.state.active_entry_id.as_ref() != Some(entry_id)
                || self
                    .state
                    .observation
                    .local()
                    .is_none_or(|o| o.entry_id() != entry_id)
            {
                return Err(EngineError::new(
                    ErrorCode::StaleSession,
                    "the observed local track changed",
                ));
            }
            plain_seek = CommandEnvelope {
                payload: match position {
                    crate::control::LocalSeekPosition::PcmFrames(value) => Command::Seek {
                        position_frames: *value,
                    },
                    crate::control::LocalSeekPosition::DsdBits(value) => Command::SeekDsd {
                        position_bits: *value,
                    },
                },
                ..command.clone()
            };
            &plain_seek
        } else {
            command
        };
        if self.state.source == Some(SourceKind::Sendspin) {
            self.validate_sendspin_control(&command.payload)?;
        }
        if let Command::SourceStageUri { uri, metadata } = &command.payload {
            return self.stage_uri(command, uri, metadata);
        }
        if command.payload.is_renderer() {
            return self.apply_renderer_command(command, now_ns);
        }
        if command.payload.is_network() {
            return self.apply_network_command(command, now_ns);
        }
        if self.network.closing.is_some()
            && matches!(
                command.payload,
                Command::Start { .. }
                    | Command::SendspinStart { .. }
                    | Command::Resume
                    | Command::OutputSelect { .. }
                    | Command::OutputChoose { .. }
            )
        {
            return Err(EngineError::new(
                ErrorCode::SourceBusy,
                "network retirement awaits worker acknowledgement",
            ));
        }
        if let Command::SendspinStart {
            device_id,
            takeover,
            drift_correction,
            controller,
            listener_keep_muted,
        } = &command.payload
        {
            return self.apply_sendspin_start(
                command,
                device_id,
                *takeover,
                *drift_correction,
                *controller,
                *listener_keep_muted,
            );
        }
        if let Command::SendspinCommand {
            command: upstream,
            position_ms,
        } = command.payload
        {
            return self.apply_sendspin_command(command, upstream, position_ms);
        }
        if self.state.source == Some(SourceKind::HttpFlac) {
            self.validate_network_control(&command.payload, now_ns)?;
        }
        if self.current_sample_domain() == Some(SampleDomain::Dsd)
            && (command.payload.prepares_graph()
                || command.payload.activates_graph()
                || matches!(
                    command.payload,
                    Command::ProfilesPrepare { .. }
                        | Command::ProfilesApply { .. }
                        | Command::ProfilesBind { .. }
                        | Command::VolumeSilence
                ))
        {
            return Err(EngineError::new(
                ErrorCode::FidelityPolicyConflict,
                "DSD cannot apply PCM processing or profiles",
            ));
        }
        self.validate_graph_control(&command.payload)?;
        if matches!(command.payload, Command::Stop | Command::OwnerShutdown)
            && self.network.closing.is_some()
            && self.renderer.active.as_ref().is_some_and(|owner| {
                self.network
                    .active
                    .as_ref()
                    .is_some_and(|source| source.binding == owner.binding)
            })
        {
            return self.apply_renderer_local_safety(command);
        }
        if matches!(command.payload, Command::ProfilesApply { .. })
            && (command.session_id.is_none() || command.session_id != self.state.session_id)
        {
            return Err(STALE);
        }
        if matches!(command.payload, Command::ProfilesBind { .. }) {
            return self.apply_profile_bind(command, now_ns, alsa_identity);
        }
        if matches!(command.payload, Command::ProfilesPrepare { .. }) {
            return self.apply_profile_prepare(command, now_ns);
        }
        if command.payload.is_profile_save() {
            return self.apply_profile_save(command, now_ns);
        }
        if self.artifact_worker_busy()
            && matches!(
                command.payload,
                Command::GraphPrepare { .. }
                    | Command::GraphValidate { .. }
                    | Command::GraphCommit { .. }
                    | Command::ProfilesApply { .. }
                    | Command::Start { .. }
                    | Command::Resume
                    | Command::Seek { .. }
                    | Command::SeekDsd { .. }
            )
        {
            return Err(EngineError::new(
                ErrorCode::SourceBusy,
                "profile save owns the preparation slot",
            ));
        }
        if command.payload.prepares_graph() || command.payload.activates_graph() {
            if self.state.sample_domain() == SampleDomain::Dsd {
                return Err(EngineError::new(
                    ErrorCode::FidelityPolicyConflict,
                    "DSD cannot apply a PCM graph",
                ));
            }
            return self.apply_graph_command(command, now_ns);
        }
        self.validate_live_queue_edit(&command.payload)?;
        let dsd_source = self.current_sample_domain() == Some(SampleDomain::Dsd);
        let mut next = self.state.clone();
        next.revision = increment(next.revision)?;
        next.event_sequence = self.next_session_event_sequence(matches!(
            command.payload,
            Command::Stop | Command::OwnerShutdown
        ))?;
        let mut intent = self.playback_intent;
        let mut cancel_previous = false;
        let status = match &command.payload {
            Command::OutputChoose { output } if self.state.output.as_ref() == Some(output) => {
                if !self.local_playback_enabled {
                    return Err(STATE);
                }
                next.output_id = Some(output.device_id.clone());
                next.output_consented = true;
                ReceiptStatus::Applied
            }
            Command::OutputSelect { output } | Command::OutputChoose { output } => {
                if !self.local_playback_enabled {
                    return Err(STATE);
                }
                let choice = matches!(command.payload, Command::OutputChoose { .. });
                let active = self.state.session_id.is_some()
                    && !matches!(
                        self.state.transport,
                        TransportState::Idle | TransportState::Failed | TransportState::Suspended
                    );
                if active
                    && !(choice
                        && self.state.source == Some(SourceKind::LocalFile)
                        && self.state.observation.pcm().is_some()
                        && self.state.operation.is_none()
                        && matches!(
                            self.state.transport,
                            TransportState::Playing
                                | TransportState::Paused
                                | TransportState::Buffering
                        )
                        && !self.has_pcm_processing()
                        && self.state.configured_profile.is_none())
                {
                    return Err(EngineError::new(
                        ErrorCode::SourceBusy,
                        "stop the active session before changing the output",
                    ));
                }
                if choice
                    && (output.volume_mode != VolumeMode::Software
                        || output.fidelity != FidelityPolicy::CompatibleConversion)
                {
                    return Err(EngineError::new(
                        ErrorCode::SafetyPolicyBlocked,
                        "choose a software-volume listening output",
                    ));
                }
                output.validate()?;
                next.output_id = Some(output.device_id.clone());
                next.device_epoch = increment(next.device_epoch)?;
                next.output = Some(output.clone());
                Self::validate_software_zero(&next)?;
                next.configured_profile = None;
                next.volume_policy = next.local_volume_policy.clone();
                next.observation = Default::default();
                next.audible_position_frames = None;
                next.decoded_position_frames = 0;
                next.output_consented = choice;
                next.volume_policy.disarm();
                if choice {
                    next.software_gain_db = next
                        .software_gain_db
                        .min(self.factory_defaults_gain(&next)?);
                }
                if active {
                    if !next.muted {
                        Self::validate_local_unmute(&next)?;
                    }
                    next.epochs = next.epochs.next_stream()?;
                    next.transport = TransportState::Reconfiguring;
                    ReceiptStatus::Accepted
                } else {
                    next.muted = true;
                    ReceiptStatus::Applied
                }
            }
            Command::OutputConsent {
                device_id,
                profile_id,
            } => {
                let output = next.output.as_ref().ok_or(STATE)?;
                if &output.device_id != device_id || &output.profile_id != profile_id {
                    return Err(STALE);
                }
                // A restored output stays unidentified until this approval names it.
                next.output_id = Some(device_id.clone());
                next.output_consented = true;
                ReceiptStatus::Applied
            }
            Command::FixedArm {
                device_id,
                profile_id,
            } => {
                let output = next.output.as_ref().ok_or(STATE)?;
                if &output.device_id != device_id || &output.profile_id != profile_id {
                    return Err(STALE);
                }
                if !next.output_consented {
                    return Err(EngineError::new(
                        ErrorCode::SafetyPolicyBlocked,
                        "approve the current output before arming fixed gain",
                    ));
                }
                next.volume_policy.arm_fixed(OutputContext {
                    device_id: device_id.clone(),
                    profile_id: profile_id.clone(),
                });
                ReceiptStatus::Applied
            }
            Command::VolumeCaps {
                software_millidecibels,
                hardware_millidecibels,
            } => {
                next.local_volume_policy = VolumePolicy::new(
                    f64::from(*software_millidecibels) / 1000.0,
                    hardware_millidecibels.map(|value| f64::from(value) / 1000.0),
                )?;
                next.volume_policy = if let Some(reference) = &next.configured_profile {
                    self.profile_record(reference)?
                        .profile
                        .volume
                        .effective_policy(&next.local_volume_policy)?
                } else {
                    next.local_volume_policy.clone()
                };
                next.software_gain_db = next
                    .software_gain_db
                    .min(next.volume_policy.software_cap_db());
                next.muted = true;
                ReceiptStatus::Applied
            }
            Command::VolumeSet {
                millidecibels,
                ramp_frames,
            }
            | Command::VolumeSetGuarded {
                millidecibels,
                ramp_frames,
                ..
            } => {
                let gain = f64::from(*millidecibels) / 1000.0;
                if !(-120.0..=0.0).contains(&gain)
                    || gain > next.volume_policy.software_cap_db()
                    || *ramp_frames > 48000
                {
                    return Err(EngineError::new(
                        ErrorCode::SafetyPolicyBlocked,
                        "software gain or ramp exceeds the current cap",
                    ));
                }
                next.software_gain_db = gain;
                next.software_gain_zero = false;
                if let Some(active) = &self.graph.active {
                    active.validate_headroom(gain, next.volume_policy.software_cap_db())?;
                }
                next.gain_ramp_frames = *ramp_frames;
                if self.current_sample_domain() == Some(SampleDomain::Dsd) {
                    next.validate_dsd_passthrough()?;
                }
                if !next.muted {
                    Self::validate_local_unmute(&next)?;
                }
                ReceiptStatus::Applied
            }
            Command::VolumeSilence => {
                next.software_gain_zero = true;
                Self::validate_software_zero(&next)?;
                next.gain_ramp_frames = 0;
                ReceiptStatus::Applied
            }
            Command::VolumeFactoryDefaults => {
                next.software_gain_db = self.factory_defaults_gain(&next)?;
                next.software_gain_zero = false;
                next.gain_ramp_frames = 0;
                next.muted = true;
                if next
                    .output
                    .as_ref()
                    .is_some_and(|o| o.volume_mode == VolumeMode::Fixed)
                {
                    next.volume_policy.disarm();
                }
                ReceiptStatus::Applied
            }
            Command::QueueAppendDirectory { path } => {
                let paths = expand(path)?;
                if paths.len() > 256 || self.queue.entries().len().saturating_add(paths.len()) > 256
                {
                    return Err(EngineError::new(
                        ErrorCode::ResourceBudgetExceeded,
                        "directory exceeds queue capacity",
                    ));
                }
                for path in paths {
                    self.queue.append(path)?;
                }
                ReceiptStatus::Applied
            }
            Command::QueueAppend { path } => {
                self.queue.append(path.clone())?;
                ReceiptStatus::Applied
            }
            Command::QueueRemove { id } => {
                self.queue.remove(id)?;
                ReceiptStatus::Applied
            }
            Command::QueueMove { id, new_index } => {
                self.queue.move_entry(id, *new_index)?;
                ReceiptStatus::Applied
            }
            Command::QueueSelect { id } => {
                self.queue.select(id.clone())?;
                ReceiptStatus::Applied
            }
            Command::OwnerShutdown if next.owner_id.is_some() => {
                next.shutdown_requested = true;
                next.muted = true;
                next.transport = TransportState::Paused;
                next.epochs = next.epochs.next_stream()?;
                cancel_previous = true;
                if next.source == Some(SourceKind::HttpFlac) || dsd_source {
                    ReceiptStatus::Accepted
                } else {
                    ReceiptStatus::Applied
                }
            }
            Command::Start {
                source,
                device_id,
                takeover,
                seekable,
            } => {
                if *source == SourceKind::HttpFlac {
                    return Err(STATE);
                }
                if *source == SourceKind::LocalFile {
                    if !self.local_playback_enabled {
                        return Err(STATE);
                    }
                    Self::validate_software_zero(&next)?;
                    let output = self.state.output.as_ref().ok_or(EngineError::new(
                        ErrorCode::SafetyPolicyBlocked,
                        "select and approve an output before preparing playback",
                    ))?;
                    if !self.state.output_consented {
                        return Err(EngineError::new(
                            ErrorCode::SafetyPolicyBlocked,
                            "approve the selected output before opening it",
                        ));
                    }
                    if &output.device_id != device_id {
                        return Err(STALE);
                    }
                    let id = self
                        .queue
                        .selected()
                        .cloned()
                        .or_else(|| self.queue.entries().first().map(|entry| entry.id.clone()))
                        .ok_or(EngineError::new(
                            ErrorCode::AssetInvalid,
                            "select a nonempty local queue",
                        ))?;
                    self.queue.select(Some(id.clone()))?;
                    next.active_entry_id = Some(id);
                    next.reserved_next_entry_id = self
                        .queue
                        .entries()
                        .iter()
                        .position(|entry| Some(&entry.id) == next.active_entry_id.as_ref())
                        .and_then(|index| self.queue.entries().get(index + 1))
                        .map(|entry| entry.id.clone());
                    next.observation = Default::default();
                } else if self.state.owner_id.is_some() {
                    return Err(STATE);
                }
                if self.state.session_id.is_some() && !takeover {
                    return Err(EngineError::new(
                        ErrorCode::SourceBusy,
                        "explicit takeover required",
                    ));
                }
                next.session_id = Some(command.session_id.clone().ok_or(STALE)?);
                next.source = Some(*source);
                next.output_id = Some(device_id.clone());
                next.seekable = *seekable;
                next.epochs = next.epochs.next_session()?;
                next.transport = TransportState::Preparing;
                next.muted = true;
                next.audible_position_frames = if *source == SourceKind::LocalFile {
                    None
                } else {
                    Some(0)
                };
                next.decoded_position_frames = 0;
                next.error = None;
                intent = PlaybackIntent::Playing;
                cancel_previous = true;
                ReceiptStatus::Accepted
            }
            Command::Stop => {
                next.epochs = next.epochs.next_stream()?;
                next.muted = true;
                cancel_previous = true;
                if matches!(
                    next.source,
                    Some(SourceKind::LocalFile | SourceKind::HttpFlac)
                ) {
                    intent = PlaybackIntent::Paused;
                    next.transport = TransportState::Paused;
                    ReceiptStatus::Accepted
                } else {
                    next.transport = TransportState::Idle;
                    next.session_id = None;
                    next.source = None;
                    next.seekable = false;
                    next.active_entry_id = None;
                    next.reserved_next_entry_id = None;
                    ReceiptStatus::Applied
                }
            }
            // A Sendspin source cannot hold a stream, so Pause ends the session as Stop does.
            Command::Pause if next.source == Some(SourceKind::Sendspin) => {
                next.epochs = next.epochs.next_stream()?;
                next.muted = true;
                cancel_previous = true;
                next.transport = TransportState::Idle;
                next.session_id = None;
                next.source = None;
                next.seekable = false;
                ReceiptStatus::Applied
            }
            Command::Pause
                if matches!(
                    next.source,
                    Some(SourceKind::LocalFile | SourceKind::HttpFlac)
                ) && matches!(
                    next.transport,
                    TransportState::Preparing
                        | TransportState::Buffering
                        | TransportState::Playing
                        | TransportState::Paused
                        | TransportState::Reconfiguring
                ) =>
            {
                next.transport = TransportState::Paused;
                intent = PlaybackIntent::Paused;
                if next.observation.0.is_some() {
                    next.epochs = next.epochs.next_stream()?;
                    cancel_previous = true;
                    ReceiptStatus::Accepted
                } else {
                    ReceiptStatus::Applied
                }
            }
            Command::Pause if next.transport == TransportState::Playing => {
                next.transport = TransportState::Paused;
                intent = PlaybackIntent::Paused;
                ReceiptStatus::Applied
            }
            Command::Resume if next.transport == TransportState::Paused => {
                next.transport = if next.source == Some(SourceKind::LocalFile)
                    && next.observation.local().is_none()
                {
                    TransportState::Preparing
                } else {
                    TransportState::Buffering
                };
                intent = PlaybackIntent::Playing;
                ReceiptStatus::Accepted
            }
            Command::Seek { position_frames }
                if next.seekable
                    && self.current_sample_domain() == Some(SampleDomain::Pcm)
                    && matches!(
                        next.transport,
                        TransportState::Playing
                            | TransportState::Paused
                            | TransportState::Buffering
                    ) =>
            {
                if next.source == Some(SourceKind::LocalFile) {
                    let entry = self
                        .queue
                        .entries()
                        .iter()
                        .find(|entry| Some(&entry.id) == next.active_entry_id.as_ref())
                        .ok_or(STATE)?;
                    match entry.status {
                        crate::queue::PreparationStatus::Ready { total_frames, .. }
                            if *position_frames <= total_frames => {}
                        crate::queue::PreparationStatus::Ready { .. } => {
                            return Err(EngineError::new(
                                ErrorCode::AssetInvalid,
                                "seek exceeds the selected file's frame count",
                            ));
                        }
                        _ => return Err(STATE),
                    }
                }
                next.epochs = next.epochs.next_stream()?;
                next.transport = TransportState::Buffering;
                next.audible_position_frames = if next.source == Some(SourceKind::LocalFile) {
                    None
                } else {
                    Some(*position_frames)
                };
                next.decoded_position_frames = *position_frames;
                cancel_previous = true;
                ReceiptStatus::Accepted
            }
            Command::SeekDsd { position_bits }
                if next.seekable
                    && next.source == Some(SourceKind::LocalFile)
                    && matches!(
                        next.transport,
                        TransportState::Playing
                            | TransportState::Paused
                            | TransportState::Buffering
                    ) =>
            {
                let observation = next.observation.dsd().ok_or(STATE)?;
                if !position_bits.is_multiple_of(16)
                    || *position_bits > observation.total_source_bits
                {
                    return Err(EngineError::new(
                        ErrorCode::AssetInvalid,
                        "DSD seek must align to sixteen source bits within the entry",
                    ));
                }
                next.epochs = next.epochs.next_stream()?;
                next.transport = if matches!(intent, PlaybackIntent::Paused) {
                    TransportState::Paused
                } else {
                    TransportState::Buffering
                };
                next.audible_position_frames = None;
                next.decoded_position_frames = 0;
                cancel_previous = true;
                ReceiptStatus::Accepted
            }
            Command::Mute { muted } => {
                if !muted && self.local_playback_enabled {
                    match self.current_sample_domain() {
                        None => {
                            return Err(EngineError::new(
                                ErrorCode::SafetyPolicyBlocked,
                                "wait for local source-domain admission before unmuting",
                            ));
                        }
                        Some(SampleDomain::Dsd) => {
                            return Err(crate::dop::DSD_PLAYBACK_UNAVAILABLE);
                        }
                        Some(SampleDomain::Pcm) => {}
                    }
                    if next.source == Some(SourceKind::HttpFlac) && self.graph.active.is_none() {
                        return Err(EngineError::new(
                            ErrorCode::SafetyPolicyBlocked,
                            "activate an explicit network graph before unmuting",
                        ));
                    }
                    if next.source == Some(SourceKind::Sendspin) && !self.sendspin_prepared() {
                        return Err(EngineError::new(
                            ErrorCode::SafetyPolicyBlocked,
                            "wait for the Sendspin source to prepare before unmuting",
                        ));
                    }
                    self.validate_graph_unmute(&next)?;
                    Self::validate_local_unmute(&next)?;
                }
                next.muted = *muted;
                next.listener_muted = *muted;
                ReceiptStatus::Applied
            }
            _ => return Err(STATE),
        };
        if matches!(
            command.payload,
            Command::QueueAppend { .. }
                | Command::QueueAppendDirectory { .. }
                | Command::QueueMove { .. }
                | Command::QueueRemove { .. }
        ) && next.source == Some(SourceKind::LocalFile)
        {
            next.reserved_next_entry_id = self
                .queue
                .entries()
                .iter()
                .position(|entry| Some(&entry.id) == next.active_entry_id.as_ref())
                .and_then(|index| self.queue.entries().get(index + 1))
                .map(|entry| entry.id.clone());
        }
        let clear_active = matches!(
            command.payload,
            Command::Start { .. }
                | Command::Stop
                | Command::OwnerShutdown
                | Command::OutputSelect { .. }
        );
        if (self.graph.active.is_some() || next.sample_domain() == SampleDomain::Dsd)
            && next.muted
            && !self.state.muted
            && next.epochs == self.state.epochs
        {
            next.epochs = next.epochs.next_stream()?;
        }
        let invalidated =
            next.epochs != self.state.epochs || next.device_epoch != self.state.device_epoch;
        if clear_active {
            self.queue.covers = Default::default();
            self.local_boundary = None;
            self.local_admission = None;
        }
        if matches!(command.payload, Command::Stop | Command::OwnerShutdown) {
            if let Some(owner) = self.renderer.active.as_mut().filter(|o| {
                self.network
                    .active
                    .as_ref()
                    .is_some_and(|s| s.binding == o.binding)
            }) {
                Arc::make_mut(owner).retirement_request = Some(command.request_id.clone());
            } else if self.network.active.is_none()
                && let Some(owner) = self
                    .renderer
                    .closing
                    .as_mut()
                    .filter(|o| Some(&o.binding.session_id) == self.state.session_id.as_ref())
            {
                Arc::make_mut(owner).retirement_request = Some(command.request_id.clone());
            }
        }
        if self.network.active.is_some()
            && matches!(
                command.payload,
                Command::Start { .. } | Command::Stop | Command::OwnerShutdown
            )
        {
            self.close_network_at(self.state.epochs, None)?;
            if let Some(p) = next.observation.network_mut() {
                p.lifecycle = if next.error.is_some() {
                    crate::network_source::NetworkLifecycle::Failed
                } else {
                    crate::network_source::NetworkLifecycle::Retiring
                };
            }
        }
        if matches!(
            command.payload,
            Command::Start { .. } | Command::OutputSelect { .. }
        ) {
            next.observation = Default::default();
        }
        // A takeover ends the Sendspin session that held the output. The new state replaces it below.
        if matches!(command.payload, Command::Start { .. }) {
            self.release_sendspin();
        }
        self.state = next;
        if matches!(
            command.payload,
            Command::Mute { .. }
                | Command::VolumeSilence
                | Command::VolumeCaps { .. }
                | Command::VolumeFactoryDefaults
        ) && let Some(connection) = self.sendspin.connection.as_mut()
        {
            connection.unmute_on_prepare = false;
        }
        // Only a Sendspin session holds an open connection, so other pauses release nothing.
        if matches!(
            command.payload,
            Command::Stop | Command::Pause | Command::OwnerShutdown
        ) {
            self.release_sendspin();
        }
        self.cancel_profile_work();
        if self.state.shutdown_requested {
            self.cancel_artifact_work();
        }
        if invalidated || clear_active {
            self.invalidate_graph_work(EngineError::new(
                ErrorCode::OperationCancelled,
                "graph work superseded",
            ));
        }
        if clear_active {
            self.graph.active = None;
        }
        if cancel_previous {
            self.finish_pending(
                ReceiptStatus::Cancelled,
                Some(EngineError::new(
                    ErrorCode::OperationCancelled,
                    "operation superseded",
                )),
                None,
            );
        }
        if status == ReceiptStatus::Accepted {
            self.state.operation = Some(command.request_id.clone());
            self.local_boundary = match &command.payload {
                Command::Pause => Some(LocalBoundary::Pause),
                Command::Seek { .. } | Command::SeekDsd { .. } | Command::OutputChoose { .. } => {
                    Some(LocalBoundary::Seek)
                }
                Command::Stop => Some(LocalBoundary::Stop),
                Command::OwnerShutdown if dsd_source => Some(LocalBoundary::Stop),
                _ => None,
            };
        }
        self.playback_intent = intent;
        self.log(Some(command.request_id.clone()));
        Ok(status)
    }
    fn validate_local_unmute(state: &SessionSnapshot) -> Result<(), EngineError> {
        Self::validate_software_zero(state)?;
        let blocked = EngineError::new(
            ErrorCode::SafetyPolicyBlocked,
            "select and approve the current output before unmuting",
        );
        let output = state.output.as_ref().ok_or(blocked)?;
        if !state.output_consented {
            return Err(blocked);
        }
        if output.fidelity == FidelityPolicy::StrictPreservation && state.gain_ramp_frames != 0 {
            return Err(EngineError::new(
                ErrorCode::FidelityPolicyConflict,
                "strict unmute cannot apply a software gain ramp",
            ));
        }
        state.volume_policy.validate_unmute(
            &OutputContext {
                device_id: output.device_id.clone(),
                profile_id: output.profile_id.clone(),
            },
            output.volume_mode,
            state.sample_domain(),
            output.fidelity,
            state.software_gain_db,
            None,
        )?;
        if state.sample_domain() == SampleDomain::Dsd {
            state.validate_dsd_passthrough()?;
            return Err(crate::dop::DSD_PLAYBACK_UNAVAILABLE);
        }
        Ok(())
    }
    pub(super) fn validate_software_zero(state: &SessionSnapshot) -> Result<(), EngineError> {
        if !state.software_gain_zero {
            return Ok(());
        }
        let output = state.output.as_ref().ok_or(EngineError::new(
            ErrorCode::SafetyPolicyBlocked,
            "select a software output before selecting exact zero",
        ))?;
        state.volume_policy.validate_software_zero(
            output.volume_mode,
            state.sample_domain(),
            output.fidelity,
        )
    }
    /// Lists only presets whose complete mutation satisfies current output and graph policy.
    pub fn renderer_presets(&self) -> &'static [&'static str] {
        if self.factory_defaults_gain(&self.state).is_ok() {
            &["FactoryDefaults"]
        } else {
            &[]
        }
    }
    fn factory_defaults_gain(&self, state: &SessionSnapshot) -> Result<f64, EngineError> {
        if self.graph_activation().is_some() {
            return Err(EngineError::new(
                ErrorCode::SourceBusy,
                "graph activation owns the finite gain setting",
            ));
        }
        let output = state.output.as_ref().ok_or(STATE)?;
        let gain = match output.volume_mode {
            VolumeMode::Software => {
                state.volume_policy.validate_software_zero(
                    output.volume_mode,
                    state.sample_domain(),
                    output.fidelity,
                )?;
                (-40.0_f64).min(state.volume_policy.software_cap_db())
            }
            VolumeMode::Fixed => {
                state.volume_policy.validate_gain_constraints(
                    output.volume_mode,
                    state.sample_domain(),
                    output.fidelity,
                    state.software_gain_db,
                    None,
                )?;
                state.software_gain_db
            }
            VolumeMode::Hardware => {
                return Err(EngineError::new(
                    ErrorCode::CapabilityUnsupported,
                    "hardware presets require actual volume set and readback",
                ));
            }
        };
        if let Some(active) = &self.graph.active {
            active.validate_headroom(gain, state.volume_policy.software_cap_db())?;
        }
        Ok(gain)
    }
    fn validate_live_queue_edit(&self, command: &Command) -> Result<(), EngineError> {
        if self.state.source != Some(SourceKind::LocalFile)
            || self.state.session_id.is_none()
            || matches!(
                self.state.transport,
                TransportState::Idle | TransportState::Failed | TransportState::Suspended
            )
        {
            return Ok(());
        }
        let active = self.state.active_entry_id.as_ref().ok_or(STATE)?;
        let active_index = self
            .queue
            .entries()
            .iter()
            .position(|entry| &entry.id == active)
            .ok_or(STATE)?;
        let protected_index = self
            .state
            .reserved_next_entry_id
            .as_ref()
            .and_then(|id| {
                self.queue
                    .entries()
                    .iter()
                    .position(|entry| &entry.id == id)
            })
            .unwrap_or(active_index);
        let blocked = EngineError::new(
            ErrorCode::SourceBusy,
            "the active entry and reserved next entry cannot change during playback",
        );
        match command {
            Command::QueueRemove { id } | Command::QueueMove { id, .. } => {
                if self
                    .queue
                    .entries()
                    .iter()
                    .position(|entry| &entry.id == id)
                    .is_some_and(|index| index <= protected_index)
                {
                    return Err(blocked);
                }
                if matches!(command, Command::QueueMove { new_index, .. } if *new_index <= protected_index)
                {
                    return Err(blocked);
                }
            }
            Command::QueueSelect { id } if id.as_ref() != Some(active) => return Err(blocked),
            _ => {}
        }
        Ok(())
    }
    pub fn set_queue_preparation(
        &mut self,
        epochs: Epochs,
        id: &QueueEntryId,
        status: crate::queue::PreparationStatus,
    ) -> Result<(), EngineError> {
        self.set_queue_preparation_with_labels(epochs, id, status, None)
    }

    pub fn set_queue_preparation_with_labels(
        &mut self,
        epochs: Epochs,
        id: &QueueEntryId,
        status: crate::queue::PreparationStatus,
        labels: Option<Arc<crate::queue::LocalTrackLabels>>,
    ) -> Result<(), EngineError> {
        self.set_queue_preparation_with_cover(epochs, id, status, labels, None)
    }

    pub fn set_queue_preparation_with_cover(
        &mut self,
        epochs: Epochs,
        id: &QueueEntryId,
        status: crate::queue::PreparationStatus,
        labels: Option<Arc<crate::queue::LocalTrackLabels>>,
        cover: Option<Arc<crate::queue::TrackCover>>,
    ) -> Result<(), EngineError> {
        if epochs != self.state.epochs {
            return Err(STALE);
        }
        if self.defer_graph_readiness(id, status, &labels, &cover)? {
            return Ok(());
        }
        let sequence = self.next_session_event_sequence(false)?;
        self.queue.update_status(id, status)?;
        if matches!(status, crate::queue::PreparationStatus::Ready { .. }) {
            self.queue.set_labels(id, labels);
            self.queue
                .covers
                .set(self.state.active_entry_id.as_ref(), id, cover);
        }
        if self.state.source == Some(SourceKind::LocalFile)
            && self.state.active_entry_id.as_ref() == Some(id)
        {
            let domain = match status {
                crate::queue::PreparationStatus::Ready { .. } => Some(SampleDomain::Pcm),
                crate::queue::PreparationStatus::DsdReady { .. } => Some(SampleDomain::Dsd),
                _ => None,
            };
            self.local_admission = domain.map(|domain| LocalSourceAdmission {
                epochs,
                entry_id: id.clone(),
                domain,
            });
        }
        self.state.event_sequence = sequence;
        self.clear_deferred_graph_readiness(id);
        Ok(())
    }
    pub fn advance(&mut self, event: EngineEvent) -> Result<(), EngineError> {
        self.advance_event(
            event,
            "local playback failed; explicit recovery is required",
        )
    }

    /// Retain the worker's reason in the failed request while applying the normal safety transition.
    pub fn fail_local_playback(
        &mut self,
        epochs: Epochs,
        monotonic_ns: u64,
        error: EngineError,
    ) -> Result<(), EngineError> {
        self.advance_event(
            EngineEvent {
                epochs,
                monotonic_ns,
                kind: EngineEventKind::LocalFailed { code: error.code },
            },
            error.message,
        )
    }

    fn advance_event(
        &mut self,
        event: EngineEvent,
        failure_message: &'static str,
    ) -> Result<(), EngineError> {
        if matches!(
            self.state.source,
            Some(SourceKind::HttpFlac | SourceKind::Sendspin)
        ) {
            return Err(STALE);
        }
        if event.epochs != self.state.epochs {
            return Err(STALE);
        }
        match &event.kind {
            EngineEventKind::LocalPrepared { observation }
            | EngineEventKind::LocalProgress { observation }
            | EngineEventKind::LocalPaused { observation }
            | EngineEventKind::LocalCompleted { observation }
            | EngineEventKind::LocalStopped {
                observation: Some(observation),
            } => observation.validate(event.epochs)?,
            _ => {}
        }
        if event.monotonic_ns < self.state.monotonic_ns {
            return Err(EngineError::new(
                ErrorCode::AssetInvalid,
                "non-monotonic event time",
            ));
        }
        // The activation acknowledgement publishes reservation and playback together.
        if self.graph_activation().is_some()
            && matches!(event.kind, EngineEventKind::LocalReserved { .. })
        {
            return Ok(());
        }
        let mut next = self.state.clone();
        next.monotonic_ns = event.monotonic_ns;
        let failed_source = matches!(event.kind, EngineEventKind::LocalFailed { .. });
        let completed_source = matches!(event.kind, EngineEventKind::LocalCompleted { .. });
        let source_terminal = matches!(
            event.kind,
            EngineEventKind::LocalCompleted { .. }
                | EngineEventKind::LocalFailed { .. }
                | EngineEventKind::LocalStopped { .. }
        );
        let graph_request = source_terminal
            .then(|| self.graph_activation().map(|a| a.request_id))
            .flatten();
        let transport_request = self.state.operation.clone();
        let event_request = graph_request.clone().or(transport_request.clone());
        let second_request =
            transport_request.filter(|id| graph_request.as_ref().is_some_and(|g| g != id));
        let mut terminal_exhaustion = None;
        let mut next_counter = |value| match increment(value) {
            Ok(value) => Ok(value),
            Err(error) if source_terminal => {
                terminal_exhaustion = Some(error);
                Ok(value)
            }
            Err(error) => Err(error),
        };
        if !matches!(
            event.kind,
            EngineEventKind::Decoded { .. }
                | EngineEventKind::Consumed { .. }
                | EngineEventKind::LocalProgress { .. }
                | EngineEventKind::LocalReserved { .. }
        ) {
            next.revision = next_counter(next.revision)?;
        }
        next.event_sequence = if source_terminal {
            next_counter(next.event_sequence)?
        } else {
            self.next_session_event_sequence(matches!(
                event.kind,
                EngineEventKind::LocalFailed { .. }
                    | EngineEventKind::OutputFailed
                    | EngineEventKind::OutputReplaced { .. }
                    | EngineEventKind::Discontinuity
                    | EngineEventKind::Cancelled { .. }
                    | EngineEventKind::LocalStopped { .. }
                    | EngineEventKind::LocalCompleted { .. }
                    | EngineEventKind::Drained
            ))?
        };
        let first_sequence = next.event_sequence;
        let mut completion = None;
        let mut graph_completion_error = None;
        match event.kind {
            EngineEventKind::LocalCompleted { observation }
                if next.source == Some(SourceKind::LocalFile)
                    && next.session_id.is_some()
                    && next.transport.accepts_source_events() =>
            {
                let ended = EngineError::new(
                    ErrorCode::CapabilityUnsupported,
                    "source ended before requested transition",
                );
                graph_completion_error = Some(ended);
                let positioning = matches!(
                    self.local_boundary,
                    Some(LocalBoundary::Pause | LocalBoundary::Seek)
                );
                completion = Some((
                    if positioning {
                        ReceiptStatus::Failed
                    } else {
                        ReceiptStatus::Applied
                    },
                    positioning.then_some(ended),
                    None,
                ));
                next.decoded_position_frames = observation.decoded_pcm_frames();
                next.audible_position_frames = observation.audible_pcm_frames();
                next.observation = (observation).into();
                next.transport = TransportState::Idle;
                next.muted = true;
                next.session_id = None;
                next.source = None;
                next.seekable = false;
                next.active_entry_id = None;
                next.reserved_next_entry_id = None;
                next.epochs.stream = next_counter(next.epochs.stream)?;
            }
            EngineEventKind::LocalPrepared { observation }
                if next.source == Some(SourceKind::LocalFile) =>
            {
                next.audible_position_frames = observation.audible_pcm_frames();
                next.decoded_position_frames = observation.decoded_pcm_frames();
                next.observation = (observation).into();
                next.transport = if self.wants_playback() {
                    TransportState::Buffering
                } else {
                    TransportState::Paused
                };
                if !self.wants_playback() {
                    completion = Some((ReceiptStatus::Applied, None, None));
                }
            }
            EngineEventKind::LocalProgress { observation }
                if next.source == Some(SourceKind::LocalFile) =>
            {
                next.decoded_position_frames = observation.decoded_pcm_frames();
                next.audible_position_frames = observation.audible_pcm_frames();
                next.observation = (observation).into();
            }
            // The reopened output is another stream: its positions and counters start a new epoch.
            // The closed output's facts leave with the old one. Mute and level stay as they are.
            EngineEventKind::LocalReconfiguring
                if next.source == Some(SourceKind::LocalFile)
                    && matches!(
                        next.transport,
                        TransportState::Buffering | TransportState::Playing
                    ) =>
            {
                next.epochs = next.epochs.next_stream()?;
                next.decoded_position_frames = 0;
                next.audible_position_frames = None;
                next.observation = PlaybackState::default();
                next.transport = TransportState::Reconfiguring;
            }
            EngineEventKind::LocalReserved {
                active,
                next: reserved,
            } if next.source == Some(SourceKind::LocalFile) => {
                next.active_entry_id = Some(active);
                next.reserved_next_entry_id = reserved;
            }
            EngineEventKind::LocalPaused { observation }
                if next.source == Some(SourceKind::LocalFile) =>
            {
                next.active_entry_id = Some(observation.entry_id().clone());
                next.audible_position_frames = observation.audible_pcm_frames();
                next.decoded_position_frames = observation.decoded_pcm_frames();
                next.observation = (observation).into();
                next.transport = if self.wants_playback() {
                    TransportState::Buffering
                } else {
                    TransportState::Paused
                };
                completion = Some((ReceiptStatus::Applied, None, None));
            }
            EngineEventKind::LocalStopped { observation }
                if next.source == Some(SourceKind::LocalFile) =>
            {
                graph_completion_error = Some(EngineError::new(
                    ErrorCode::OperationCancelled,
                    "source stopped",
                ));
                if let Some(observation) = observation {
                    next.decoded_position_frames = observation.decoded_pcm_frames();
                    next.observation = (observation).into();
                }
                next.audible_position_frames = None;
                next.transport = TransportState::Idle;
                next.muted = true;
                next.session_id = None;
                next.source = None;
                next.seekable = false;
                next.active_entry_id = None;
                next.reserved_next_entry_id = None;
                completion = Some((ReceiptStatus::Applied, None, None));
            }
            EngineEventKind::LocalFailed { code } => {
                let error = EngineError::new(code, failure_message);
                graph_completion_error = Some(error);
                next.device_epoch = next_counter(next.device_epoch)?;
                next.audible_position_frames = None;
                if let Some(playback) = next.observation.pcm_mut() {
                    playback.consumed_frames = None;
                    playback.backend_delay_frames = None;
                    playback.audible_entry_id = None;
                    playback.audible_source_position_frames = None;
                }
                next.transport = TransportState::Failed;
                next.muted = true;
                next.output_consented = false;
                next.volume_policy.disarm();
                next.error = Some(code);
                next.epochs.stream = next_counter(next.epochs.stream)?;
                completion = Some((ReceiptStatus::Failed, Some(error), None));
            }
            EngineEventKind::Prepared
                if matches!(
                    next.transport,
                    TransportState::Preparing | TransportState::Reconfiguring
                ) =>
            {
                next.transport = TransportState::Buffering
            }
            EngineEventKind::Started { activation_frame }
                if next.transport == TransportState::Buffering =>
            {
                next.transport = self.playback_intent.transport();
                completion = Some((ReceiptStatus::Applied, None, Some(activation_frame)));
            }
            EngineEventKind::Decoded { position_frames }
                if next.session_id.is_some()
                    && next.transport.accepts_source_events()
                    && position_frames >= next.decoded_position_frames =>
            {
                next.decoded_position_frames = position_frames
            }
            EngineEventKind::Consumed { frames }
                if matches!(
                    next.transport,
                    TransportState::Playing | TransportState::Draining
                ) =>
            {
                let position = next
                    .audible_position_frames
                    .and_then(|position| position.checked_add(frames))
                    .ok_or(STATE)?;
                next.audible_position_frames = Some(position);
                if position > next.decoded_position_frames {
                    return Err(STATE);
                }
            }
            EngineEventKind::EndOfInput
                if next.transport == TransportState::Playing
                    || (next.source == Some(SourceKind::LocalFile)
                        && next.transport == TransportState::Buffering) =>
            {
                next.transport = TransportState::Draining
            }
            EngineEventKind::Drained if next.transport == TransportState::Draining => {
                if next.source == Some(SourceKind::LocalFile) && next.operation.is_some() {
                    completion = Some((ReceiptStatus::Applied, None, None));
                }
                next.transport = TransportState::Idle;
                next.muted = true;
                next.session_id = None;
                next.source = None;
                next.seekable = false;
                next.active_entry_id = None;
                next.reserved_next_entry_id = None;
                next.epochs = next.epochs.next_stream()?;
            }
            EngineEventKind::Discontinuity
                if next.session_id.is_some() && next.transport.accepts_source_events() =>
            {
                next.transport = TransportState::Reconfiguring;
                next.muted = true;
                next.epochs = next.epochs.next_stream()?;
                completion = Some((
                    ReceiptStatus::Cancelled,
                    Some(EngineError::new(
                        ErrorCode::OperationCancelled,
                        "stream discontinuity",
                    )),
                    None,
                ));
            }
            EngineEventKind::OutputReplaced { device_id } => {
                next.device_epoch = increment(next.device_epoch)?;
                next.transport = TransportState::Suspended;
                next.muted = true;
                next.output_id = Some(device_id);
                next.epochs = next.epochs.next_stream()?;
                completion = Some((ReceiptStatus::Cancelled, Some(OUTPUT), None));
            }
            EngineEventKind::OutputFailed => {
                next.device_epoch = increment(next.device_epoch)?;
                next.transport = TransportState::Failed;
                next.muted = true;
                next.error = Some(ErrorCode::OutputFault);
                next.epochs = next.epochs.next_stream()?;
                completion = Some((ReceiptStatus::Failed, Some(OUTPUT), None));
            }
            EngineEventKind::Cancelled { request_id }
                if next.operation.as_ref() == Some(&request_id) =>
            {
                next.transport = TransportState::Idle;
                next.muted = true;
                next.session_id = None;
                next.source = None;
                next.seekable = false;
                next.epochs = next.epochs.next_stream()?;
                completion = Some((
                    ReceiptStatus::Cancelled,
                    Some(EngineError::new(
                        ErrorCode::OperationCancelled,
                        "operation cancelled",
                    )),
                    None,
                ));
            }
            _ => return Err(STATE),
        }
        let second_sequence = if second_request.is_some() {
            let sequence = next_counter(first_sequence)?;
            (sequence > first_sequence).then_some(sequence)
        } else {
            None
        };
        if let Some(sequence) = second_sequence {
            next.event_sequence = sequence;
        }
        if source_terminal
            && [
                next.revision,
                next.event_sequence,
                next.device_epoch,
                next.epochs.session,
                next.epochs.stream,
            ]
            .contains(&u64::MAX)
        {
            terminal_exhaustion.get_or_insert(EngineError::new(
                ErrorCode::ResourceBudgetExceeded,
                "owner terminal counter exhausted",
            ));
        }
        if let Some(error) = terminal_exhaustion {
            next.error.get_or_insert(error.code);
            next.shutdown_requested = true;
            if completed_source {
                graph_completion_error = Some(error);
            }
        }
        let publish_event = first_sequence != self.state.event_sequence;
        let invalidated =
            next.epochs != self.state.epochs || next.device_epoch != self.state.device_epoch;
        let clear_active = matches!(
            next.transport,
            TransportState::Idle | TransportState::Failed | TransportState::Suspended
        );
        self.state = next;
        if failed_source && graph_request.is_some() {
            self.graph.recovery_required = true;
        }
        if invalidated || clear_active {
            let error = if let Some(error) = graph_completion_error {
                error
            } else if clear_active && self.state.error.is_some() {
                OUTPUT
            } else {
                EngineError::new(
                    ErrorCode::OperationCancelled,
                    "graph stream generation changed",
                )
            };
            self.invalidate_graph_work(error);
        }
        if clear_active {
            self.graph.active = None;
            self.local_boundary = None;
            self.local_admission = None;
            self.queue.covers = Default::default();
        }
        if let Some((status, error, activation)) = completion {
            self.finish_pending(status, error, activation);
        }
        if publish_event {
            self.state.event_sequence = first_sequence;
            self.log(event_request);
            if let Some(sequence) = second_sequence {
                self.state.event_sequence = sequence;
                self.log(second_request);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_non_graph_requests_keep_the_existing_replay_contract() {
        let mut session = Session::new(ZoneId::new("main").unwrap(), ControlLimits::default());
        let mut command = CommandEnvelope {
            schema_version: 1,
            owner_id: None,
            request_id: RequestId::new("invalid").unwrap(),
            zone_id: ZoneId::new("main").unwrap(),
            session_id: None,
            expected_revision: Some(0),
            payload: Command::QueueAppend {
                path: String::new(),
            },
        };
        assert_eq!(
            session.submit(command.clone()).status,
            ReceiptStatus::Rejected
        );
        command.payload = Command::Mute { muted: true };
        assert_eq!(session.submit(command).status, ReceiptStatus::Rejected);
        assert_eq!(session.state.revision, 0);
    }
    #[test]
    fn staging_shares_immutable_receipt_history() {
        let mut session = Session::new(ZoneId::new("main").unwrap(), ControlLimits::default());
        session.submit(CommandEnvelope {
            schema_version: 1,
            owner_id: None,
            request_id: RequestId::new("history").unwrap(),
            zone_id: ZoneId::new("main").unwrap(),
            session_id: None,
            expected_revision: None,
            payload: Command::State,
        });
        let staged = session.clone();
        assert!(std::ptr::eq(
            &session.receipts.front().unwrap().0,
            &staged.receipts.front().unwrap().0,
        ));
    }
    #[test]
    fn exhausted_revisions_do_not_partially_change_mute() {
        let mut session = Session::new(ZoneId::new("main").unwrap(), ControlLimits::default());
        session.state.revision = u64::MAX;
        let before = session.snapshot();
        let receipt = session.submit(CommandEnvelope {
            schema_version: 1,
            owner_id: None,
            request_id: RequestId::new("mute").unwrap(),
            zone_id: before.zone_id.clone(),
            session_id: None,
            expected_revision: Some(before.revision),
            payload: Command::Mute { muted: false },
        });
        assert_eq!(
            receipt.error.unwrap().code,
            ErrorCode::ResourceBudgetExceeded
        );
        assert_eq!(session.snapshot(), before);
    }
}
