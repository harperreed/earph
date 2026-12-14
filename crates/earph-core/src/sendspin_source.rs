// ABOUTME: Describes the Sendspin player source that the Engine playback worker owns.
// ABOUTME: Reports unqualified scheduling facts and submitted frames, never an audible position.
use crate::{
    ErrorCode,
    audio::PcmFormat,
    ids::Epochs,
    network_source::{DeclaredSourceFormat, SourceFormatFact, SourceFormatUnknown},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendspinTransportPhase {
    /// The output is open. The transport has not yet sent an available player state.
    Preparing,
    /// The server knows this player is available. No stream is active.
    AwaitingStream,
    /// A stream is active. Received audio goes to the output.
    Streaming,
    /// The server connection was lost after the server knew this player.
    /// The Host retries it, and this phase lasts until the server knows this player again.
    Reconnecting,
    /// The source released its output and cancelled its connection.
    Closed,
}

/// No physical measurement backs Sendspin timing, so this type has one value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SendspinTimingQualification {
    Unqualified,
}

/// What the latest scheduling decision did about drift between the server clock and the output clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SendspinTimingCorrection {
    /// Every frame passed unchanged.
    None,
    /// The output plays late, so the decision dropped frames.
    DropFrames,
    /// The output plays early, so the decision wrote a frame again.
    RepeatFrames,
}

/// Whether this source measures drift and whether it corrects it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SendspinDriftMode {
    /// No estimate runs: the output gives no usable held-frame report.
    Off,
    /// The estimate runs, and every frame passes unchanged. This is the default.
    Measuring,
    /// The session asked for correction, and the source drops or repeats frames beyond its band.
    Correcting,
}

/// Scheduling facts against the server timeline. Every error is `(write time + backend delay) - target`.
/// That delay includes an applied device latency.
/// These are client estimates. They describe no audible position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SendspinTiming {
    pub qualification: SendspinTimingQualification,
    pub correction: SendspinTimingCorrection,
    /// Whether the stream holds an anchor.
    /// A stream start, a full clear, a stream end, an output underrun, a long gap, and idle silence drop it.
    pub anchored: bool,
    /// Times a chunk took an anchor since this source started.
    pub anchors: u64,
    /// Output underruns that this source recovered from since it started.
    pub underruns: u64,
    /// The first error measured after the latest anchor.
    pub start_error_us: Option<i64>,
    pub last_error_us: Option<i64>,
    pub max_abs_error_us: u64,
    /// Whether the latest decision measured or corrected drift.
    pub drift_mode: SendspinDriftMode,
    /// Whether the session start asked for drift correction. It is off unless a start asks for it.
    pub correction_requested: bool,
    /// Why a requested correction stays off: `report_step_too_coarse`. `None` while it runs or was never requested.
    pub correction_refusal: Option<&'static str>,
    /// How far the output's held-frame report steps, in frames: its widest wander around the local clock.
    /// The estimate can move this far without drift, so every drift band grows by it.
    /// `None` means no measured step yet, or an output that reports no held frames.
    pub report_step_frames: Option<u64>,
    /// The drift in microseconds: the chunk errors averaged over 500 ms of audio, minus `drift_baseline_us`.
    /// A positive value means that the audio moved late since the anchor.
    /// Drift correction steers on this value, never on `last_error_us`.
    /// `None` means no baseline yet: no clocked chunk, or under 500 ms since the anchor.
    pub drift_error_us: Option<i64>,
    /// The mean chunk error of the first 500 ms after the latest anchor, in microseconds.
    /// It holds the anchor's own placement error and any constant bias of the report. Nothing steers on it.
    pub drift_baseline_us: Option<i64>,
    /// The largest drift in microseconds since this source started.
    pub max_abs_drift_error_us: u64,
    /// Frames that drift correction dropped since this source started, counted when the frame behind them
    /// reached the output. `dropped_frames` does not count them.
    pub correction_dropped_frames: u64,
    /// Frames that drift correction wrote a second time since this source started, counted as the output took them.
    pub correction_repeated_frames: u64,
    /// `modified` once drift correction dropped or repeated a frame of this source. It never returns.
    /// It says nothing about volume, mute, or the server's volume stage.
    pub correction_preservation: crate::session::PreservationState,
    /// Times the drift went beyond what soft correction recovers: 51 ms plus one report step.
    /// A measuring source acts on none of them.
    pub resync_conditions: u64,
    /// Times a correcting source anchored a chunk again for such a drift.
    /// That anchor drops late audio or inserts silence, and `anchors` counts it too.
    pub resyncs: u64,
    /// Zero-input frames that the scheduler placed before or between chunks.
    pub inserted_silence_frames: u64,
    /// Idle input frames that kept the output running while a stream had no audio due.
    /// An active filter may produce delayed audio during these frames.
    /// They grow with waiting time, so they stay apart from the scheduler's bounded silence.
    pub idle_silence_frames: u64,
    /// Received frames that arrived too late and never reached the output.
    pub dropped_frames: u64,
    /// Contiguous chunks that were due more than 20 ms before the output could play them.
    /// The output ran dry or fell behind. The chunk still plays, and the drift estimate ignores it
    /// until 500 ms of such chunks make it the new position.
    pub late_chunks: u64,
    /// Frames of output time that passed with nothing queued since this source started.
    /// Audio that was due in that time is lost, and no other counter holds it.
    /// `None` means that the output reports no such count: it fails instead, as an ALSA underrun does.
    pub starved_frames: Option<u64>,
    /// Scheduled frames that the output still held at the latest full clear.
    /// The output kept running, so these frames of the cleared audio played on.
    /// `None` means no full clear yet, or an output that reported no held frames.
    /// The device latency lies behind these frames and plays out as well.
    pub clear_held_frames: Option<u64>,
    /// The most frames that a full clear left to play on since this source started.
    pub max_clear_held_frames: u64,
    /// Measured scheduled frames dropped when a stream ends, participation ends, or precision changes.
    pub output_discarded_frames: u64,
    /// True once a discard could not measure the held scheduled frames. The count then gives a lower bound.
    pub output_discard_count_incomplete: bool,
    /// The head start of the first chunk after the latest stream start, clear, underrun, long gap, or idle silence.
    /// It is the chunk's local target minus the time the source first saw it. No output delay is subtracted.
    /// The schedule needs more than the backend delay, or it drops the difference as late.
    pub first_lead_us: Option<i64>,
    /// The smallest first lead since this source started.
    pub min_first_lead_us: Option<i64>,
    /// The time from the first sight of that chunk to its first scheduling decision.
    /// The source decides only on a running output, so this includes the output's start time.
    pub first_wait_us: Option<u64>,
    /// The longest first wait since this source started.
    pub max_first_wait_us: u64,
    /// Revision of the clock mapping that the last decision used.
    pub mapping_revision: Option<u64>,
    /// Whether the last decision knew the frames that the output held. Unknown frames count as zero.
    /// A backend without a delay report counts the accepted frames past its restart cursor.
    pub backend_delay_known: bool,
    /// The measurement boundary of the last known backend delay.
    /// It names the device latency when the scheduler adds that latency to the delay.
    pub backend_delay_basis: Option<&'static str>,
    /// The latency that the output device reports beyond the backend delay, in stream frames.
    /// `None` means unknown, and unknown latency counts as zero. It is a device report, not a measurement.
    pub device_latency_frames: Option<u64>,
    /// Whether the scheduler adds the reported device latency to the backend delay.
    /// It refuses a report above its limit, and it has nothing to add to an unknown latency.
    pub device_latency_applied: bool,
}
impl SendspinTiming {
    /// The timing of a source that has scheduled no chunk.
    pub const UNANCHORED: Self = Self {
        qualification: SendspinTimingQualification::Unqualified,
        correction: SendspinTimingCorrection::None,
        anchored: false,
        anchors: 0,
        underruns: 0,
        start_error_us: None,
        last_error_us: None,
        max_abs_error_us: 0,
        drift_mode: SendspinDriftMode::Off,
        correction_requested: false,
        correction_refusal: None,
        report_step_frames: None,
        drift_error_us: None,
        drift_baseline_us: None,
        max_abs_drift_error_us: 0,
        correction_dropped_frames: 0,
        correction_repeated_frames: 0,
        correction_preservation: crate::session::PreservationState::Unverified,
        resync_conditions: 0,
        resyncs: 0,
        inserted_silence_frames: 0,
        idle_silence_frames: 0,
        dropped_frames: 0,
        late_chunks: 0,
        starved_frames: None,
        clear_held_frames: None,
        max_clear_held_frames: 0,
        output_discarded_frames: 0,
        output_discard_count_incomplete: false,
        first_lead_us: None,
        min_first_lead_us: None,
        first_wait_us: None,
        max_first_wait_us: 0,
        mapping_revision: None,
        backend_delay_known: false,
        backend_delay_basis: None,
        device_latency_frames: None,
        device_latency_applied: false,
    };
}

/// The local operation that failed before the player became available.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendspinFailureStage {
    CredentialLoad,
    CredentialLoadTimeout,
    OutputPrepare,
}

/// Why a server connection, or an attempt to open one, ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendspinConnectionEnd {
    /// A later stream selected PCM precision outside the installed filter's input contract.
    FilterFormatChanged,
    /// The server sent a WebSocket Close. A server that stops and a server that drops this player both do that.
    PeerClosed,
    /// The socket failed or ended without a WebSocket Close.
    Lost,
    /// No TCP connection opened.
    ConnectFailed,
    /// The WebSocket upgrade failed, or an HTTP status other than 401 and 403 answered it.
    UpgradeFailed,
    /// The server stopped answering within a transport deadline.
    Deadline,
    /// The server sent `server/unpair`: it dropped its pairing with this player. The Host never retries this end.
    Unpaired,
    /// HTTP 401 or 403 answered the WebSocket upgrade. The Host never retries this end.
    UpgradeRefused,
}

/// Quantizer observations for the active graph since its latest reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SendspinProcessingObservation {
    pub graph_epoch: u64,
    pub saturation_count: u64,
}

pub const SENDSPIN_METER_BANDS: usize = 40;

/// Stereo output over the last complete 50 ms window, in whole dBFS with a -120 dB floor.
/// Bands report mean channel power at log-spaced centers from 20 Hz through 20 kHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendspinMeter {
    #[serde(with = "bands")]
    pub bands_dbfs: [i8; SENDSPIN_METER_BANDS],
    pub rms_dbfs: [i8; 2],
    pub peak_dbfs: [i8; 2],
}

// Serde's fixed array implementations stop at 32 elements.
mod bands {
    use super::SENDSPIN_METER_BANDS;
    use serde::{Serialize, de};
    type Bands = [i8; SENDSPIN_METER_BANDS];

    pub fn serialize<S: serde::Serializer>(
        bands: &Bands,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        bands.as_slice().serialize(serializer)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Bands, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = Bands;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{SENDSPIN_METER_BANDS} spectrum bands")
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Bands, A::Error> {
                let mut bands = [0; SENDSPIN_METER_BANDS];
                for (i, band) in bands.iter_mut().enumerate() {
                    *band = seq
                        .next_element()?
                        .ok_or_else(|| de::Error::invalid_length(i, &self))?;
                }
                Ok(bands)
            }
        }
        deserializer.deserialize_tuple(SENDSPIN_METER_BANDS, Visitor)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SendspinSourceObservation {
    pub phase: SendspinTransportPhase,
    /// Frames the output accepted since this source started, including inserted and idle silence.
    /// This is no audible position.
    pub submitted_frames: u64,
    /// Times the Host restored a lost server connection since this session started.
    /// Each reconnect starts a new source, so the other facts count from that reconnect.
    pub reconnects: u64,
    /// Connection attempts that the Host began since the server last knew this player.
    /// Zero while that connection holds.
    pub reconnect_attempts: u64,
    /// Why the latest connection or attempt of this session ended. `None` while none ended.
    /// A restored connection keeps the value.
    /// `None` also stands for an end without a name here, such as a protocol violation or a failed
    /// credential load. The session error then tells the reason, and no earlier end stays in its place.
    pub last_end: Option<SendspinConnectionEnd>,
    /// The WebSocket close code or the HTTP status that came with that end.
    pub last_end_code: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_stage: Option<SendspinFailureStage>,
    /// The volume that the server set for this source, from 0 to 100.
    /// It only attenuates behind Earph's own volume: 100 changes nothing, and 0 is silence.
    /// Each session starts at 100, and a reconnect keeps the value.
    pub server_volume: u8,
    /// Whether the server muted this source. Earph's own mute is separate, and no server command changes it.
    pub server_muted: bool,
    /// The transport commands that the server takes upstream now. A source reports none;
    /// the Host runtime writes them for a live connection.
    pub upstream: crate::sendspin_control::SendspinUpstream,
    /// The format that the server declared for its source. Sendspin declares none.
    pub original_format: SourceFormatFact<DeclaredSourceFormat>,
    /// The format that the active stream's start message named. Unknown while no stream is active.
    pub received_format: SourceFormatFact<PcmFormat>,
    /// The format that the open output takes. Unknown while this source holds no output.
    pub output_format: SourceFormatFact<PcmFormat>,
    /// Device identity from the opened Core Audio stream. Only the owner uses this profile fence.
    #[serde(skip)]
    pub output_identity_sha256: Option<crate::profiles::ProfileObjectHash>,
    /// Known transport, decoded PCM, timeline, output and source-period capacity.
    #[serde(skip)]
    pub retained_audio_bytes: Option<std::num::NonZeroU64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub processing: Option<SendspinProcessingObservation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meter: Option<SendspinMeter>,
    pub timing: SendspinTiming,
}
impl SendspinSourceObservation {
    pub fn new(phase: SendspinTransportPhase, submitted_frames: u64) -> Self {
        Self {
            phase,
            submitted_frames,
            reconnects: 0,
            reconnect_attempts: 0,
            last_end: None,
            last_end_code: None,
            failure_stage: None,
            server_volume: 100,
            server_muted: false,
            upstream: Default::default(),
            original_format: SourceFormatFact::unknown(SourceFormatUnknown::NotDeclared),
            received_format: SourceFormatFact::unknown(SourceFormatUnknown::NoStream),
            output_format: SourceFormatFact::unknown(SourceFormatUnknown::NoOutput),
            output_identity_sha256: None,
            retained_audio_bytes: None,
            processing: None,
            meter: None,
            timing: SendspinTiming::UNANCHORED,
        }
    }
}

/// Reports a phase change, a refused control, or the reason the source closed.
/// An error with an open phase means the source refused a control and still runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SendspinSourceEvent {
    pub epochs: Epochs,
    pub observation: SendspinSourceObservation,
    pub error: Option<ErrorCode>,
}

/// Confirms a muted filter switch at a native submission boundary.
pub struct SendspinGraphActivationAck {
    pub request_id: crate::ids::RequestId,
    pub epochs: Epochs,
    pub source_epochs: Epochs,
    pub graph_hash: String,
    pub activation_frame: u64,
    pub format: PcmFormat,
    pub backend: std::sync::Arc<crate::session::BackendObservation>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn observation_reports_unqualified_uncorrected_timing_and_no_audible_position() {
        let mut observation =
            SendspinSourceObservation::new(SendspinTransportPhase::AwaitingStream, 48000);
        // The drift facts stand apart: one `json!` call holds no more keys.
        let mut value = serde_json::to_value(observation).unwrap();
        let timing = value["timing"].as_object_mut().unwrap();
        let drift: serde_json::Map<String, serde_json::Value> = [
            "drift_mode",
            "correction_requested",
            "correction_refusal",
            "report_step_frames",
            "drift_error_us",
            "drift_baseline_us",
            "max_abs_drift_error_us",
            "correction_dropped_frames",
            "correction_repeated_frames",
            "correction_preservation",
            "resync_conditions",
            "resyncs",
        ]
        .into_iter()
        .map(|key| (key.to_owned(), timing.remove(key).expect(key)))
        .collect();
        assert_eq!(
            serde_json::Value::Object(drift),
            serde_json::json!({
                "drift_mode": "off",
                "correction_requested": false,
                "correction_refusal": null,
                "report_step_frames": null,
                "drift_error_us": null,
                "drift_baseline_us": null,
                "max_abs_drift_error_us": 0,
                "correction_dropped_frames": 0,
                "correction_repeated_frames": 0,
                "correction_preservation": "unverified",
                "resync_conditions": 0,
                "resyncs": 0,
            })
        );
        assert_eq!(
            value,
            serde_json::json!({
                "phase": "awaiting_stream",
                "submitted_frames": 48000,
                "reconnects": 0,
                "reconnect_attempts": 0,
                "last_end": null,
                "last_end_code": null,
                "server_volume": 100,
                "server_muted": false,
                "upstream": {"controller": false, "commands": [], "seek_max_ms": null, "sent": 0,
                    "unsent": 0, "malformed_offers": 0},
                "original_format": {"format": null, "unknown_reason": "not_declared"},
                "received_format": {"format": null, "unknown_reason": "no_stream"},
                "output_format": {"format": null, "unknown_reason": "no_output"},
                "timing": {
                    "qualification": "unqualified",
                    "correction": "none",
                    "anchored": false,
                    "anchors": 0,
                    "underruns": 0,
                    "start_error_us": null,
                    "last_error_us": null,
                    "max_abs_error_us": 0,
                    "inserted_silence_frames": 0,
                    "idle_silence_frames": 0,
                    "dropped_frames": 0,
                    "late_chunks": 0,
                    "starved_frames": null,
                    "clear_held_frames": null,
                    "max_clear_held_frames": 0,
                    "output_discarded_frames": 0,
                    "output_discard_count_incomplete": false,
                    "first_lead_us": null,
                    "min_first_lead_us": null,
                    "first_wait_us": null,
                    "max_first_wait_us": 0,
                    "mapping_revision": null,
                    "backend_delay_known": false,
                    "backend_delay_basis": null,
                    "device_latency_frames": null,
                    "device_latency_applied": false,
                },
            })
        );
        observation.timing = SendspinTiming {
            anchored: true,
            anchors: 2,
            underruns: 1,
            start_error_us: Some(-40),
            last_error_us: Some(125),
            max_abs_error_us: 125,
            correction: SendspinTimingCorrection::DropFrames,
            drift_mode: SendspinDriftMode::Correcting,
            correction_requested: true,
            correction_refusal: Some("report_step_too_coarse"),
            report_step_frames: Some(64),
            drift_error_us: Some(-310),
            drift_baseline_us: Some(650),
            max_abs_drift_error_us: 620,
            correction_dropped_frames: 14,
            correction_repeated_frames: 9,
            correction_preservation: crate::session::PreservationState::Modified,
            resync_conditions: 2,
            resyncs: 1,
            late_chunks: 3,
            starved_frames: Some(128),
            clear_held_frames: Some(1440),
            max_clear_held_frames: 1500,
            output_discarded_frames: 37,
            first_lead_us: Some(360_000),
            min_first_lead_us: Some(-12_000),
            first_wait_us: Some(410_000),
            max_first_wait_us: 410_000,
            mapping_revision: Some(3),
            backend_delay_known: true,
            backend_delay_basis: Some("alsa_client_estimate"),
            device_latency_frames: Some(9600),
            device_latency_applied: true,
            ..SendspinTiming::UNANCHORED
        };
        let format = PcmFormat::new(
            48000,
            crate::audio::ChannelLayout::Stereo,
            crate::audio::PcmRepresentation::Signed16,
        )
        .unwrap();
        observation.received_format = SourceFormatFact::known(format);
        observation.reconnect_attempts = 4;
        observation.last_end = Some(SendspinConnectionEnd::UpgradeFailed);
        observation.last_end_code = Some(503);
        let value = serde_json::to_value(observation).unwrap();
        // A received format never fills in the undeclared original or the closed output.
        assert_eq!(
            value["received_format"],
            serde_json::json!({"format": format, "unknown_reason": null})
        );
        assert!(value["original_format"]["format"].is_null());
        assert!(value["output_format"]["format"].is_null());
        assert_eq!(value["reconnect_attempts"], 4);
        assert_eq!(value["last_end"], "upgrade_failed");
        assert_eq!(value["last_end_code"], 503);
        let timing = &value["timing"];
        assert_eq!(timing["anchors"], 2);
        assert_eq!(timing["underruns"], 1);
        assert_eq!(timing["start_error_us"], -40);
        assert_eq!(timing["last_error_us"], 125);
        assert_eq!(timing["correction"], "drop_frames");
        assert_eq!(timing["drift_mode"], "correcting");
        assert_eq!(timing["correction_requested"], true);
        assert_eq!(timing["correction_refusal"], "report_step_too_coarse");
        assert_eq!(timing["report_step_frames"], 64);
        assert_eq!(timing["drift_baseline_us"], 650);
        assert_eq!(timing["correction_preservation"], "modified");
        assert_eq!(timing["resync_conditions"], 2);
        assert_eq!(timing["drift_error_us"], -310);
        assert_eq!(timing["max_abs_drift_error_us"], 620);
        assert_eq!(timing["correction_dropped_frames"], 14);
        assert_eq!(timing["correction_repeated_frames"], 9);
        assert_eq!(timing["resyncs"], 1);
        assert_eq!(timing["late_chunks"], 3);
        assert_eq!(timing["starved_frames"], 128);
        assert_eq!(timing["clear_held_frames"], 1440);
        assert_eq!(timing["max_clear_held_frames"], 1500);
        assert_eq!(timing["output_discarded_frames"], 37);
        assert_eq!(timing["first_lead_us"], 360_000);
        assert_eq!(timing["min_first_lead_us"], -12_000);
        assert_eq!(timing["first_wait_us"], 410_000);
        assert_eq!(timing["max_first_wait_us"], 410_000);
        assert_eq!(timing["mapping_revision"], 3);
        assert_eq!(timing["backend_delay_basis"], "alsa_client_estimate");
        assert_eq!(timing["device_latency_frames"], 9600);
        assert_eq!(timing["device_latency_applied"], true);
    }
}
