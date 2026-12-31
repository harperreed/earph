// ABOUTME: Plays one Sendspin player connection into the worker's native output.
// ABOUTME: Anchors each stream to its server timestamps, keeps the output running through gaps and clears, and reports unqualified timing.
use super::*;
use crate::sendspin_schedule::{
    ANCHOR_PAD_LIMIT_US, ChunkFacts, Correction, Decision, DriftMode, LatencyAdmission,
    MonotonicClamp, Qualification, ReportStep, Scheduler, SilencePacer,
};
use earph_core::{
    audio::{ChannelLayout, PcmRepresentation},
    network_source::{SourceFormatFact, SourceFormatUnknown},
    sendspin_source::*,
};
use earph_network::sendspin::{
    DriverError, EventLease, Farewell, MonotonicDomain, PlayerObservation, PlayerPoll,
    SendspinHandle, SendspinObserver,
};
use earph_sendspin::{
    player::{
        PlayerBinding, PlayerError, PlayerEvent, PlayerState, RendererChunk, RendererTimeline,
        ServerPosition, StreamFormat, TimelineAction, TimelineLimits, Volume,
    },
    session::SessionEvent,
    timing::{TimingError, UsableMapping},
};
use std::sync::atomic::AtomicU64;

mod meter;

/// The declared player state, the timeline, and the scheduler use one constant external output delay.
/// No measurement of the path after the backend exists, so this delay is zero.
const OUTPUT_DELAY_MS: u32 = 0;
pub(super) const GRAPH_SOURCE_CHANGED: EngineError = EngineError::new(
    ErrorCode::StaleSession,
    "Sendspin stream changed before graph validation",
);
pub(crate) struct InstalledGraph {
    source_epochs: Epochs,
    format: PcmFormat,
    backend: Arc<earph_core::session::BackendObservation>,
    activation_frame: u64,
}

impl InstalledGraph {
    pub(crate) fn acknowledge(
        self,
        activation: GraphActivationRequest,
    ) -> SendspinGraphActivationAck {
        SendspinGraphActivationAck {
            request_id: activation.request_id,
            epochs: activation.epochs,
            source_epochs: self.source_epochs,
            graph_hash: activation.prepared.preview.graph_hash.clone(),
            format: self.format,
            backend: self.backend,
            activation_frame: self.activation_frame,
        }
    }
}

/// The server must send each chunk this far ahead of its timestamp. Admitted, not measured.
/// The declared lead adds the applied device latency of the opened output.
const REQUIRED_LEAD_TIME_MS: u64 = crate::sendspin_schedule::REQUIRED_LEAD_TIME_MS;
/// The server should keep this much audio queued at the player. Admitted, not measured.
const MIN_BUFFER_MS: u32 = crate::sendspin_schedule::MIN_BUFFER_MS;
const SAMPLE_RATE_HZ: u32 = 48000;
/// Idle silence keeps this many periods in the output, and at least `IDLE_DEPTH_MIN_MS`.
/// Core Audio starts after two accepted periods. Its hardware route fails when a callback finds less than one.
/// Admitted, not measured.
const IDLE_DEPTH_PERIODS: u32 = 3;
/// A shallower depth leaves a late worker tick too little margin. Admitted, not measured.
const IDLE_DEPTH_MIN_MS: u32 = 30;
/// A running output holds at most this much scheduled audio, and at least the idle depth.
/// The value trades two costs. A stalled worker starves the output after this long, and the audio due meanwhile is lost.
/// A full clear leaves this much old audio to play on, and the next audio needs a head start beyond it.
/// The server's head start is at least 200 ms plus the device latency, so 100 ms leaves 100 ms for a clear.
/// 30 ms lost frames on a loaded Mac. Admitted, not measured.
/// The bound applies only to an output that counts its queued frames from a cursor.
/// An ALSA delay can count frames behind the buffer, so the ALSA buffer is the bound there.
const SCHEDULED_DEPTH_MS: u32 = 100;
/// A scheduling fault means a timestamp or counter left the checked integer range.
const SCHEDULE: EngineError = EngineError::new(
    ErrorCode::AssetInvalid,
    "Sendspin schedule arithmetic exceeds its range",
);
/// An ALSA output reports a delay that can count frames behind its buffer, so the worker bounds no write to it.
/// Its buffer is the bound, and the declared lead time must cover a full buffer that plays on after a clear.
const LONG_BUFFER: EngineError = EngineError::new(
    ErrorCode::CapabilityUnsupported,
    concat!(
        "Sendspin needs an ALSA buffer no longer than its declared lead time of ",
        crate::sendspin_schedule::required_lead_time_ms!(),
        " ms"
    ),
);
const BUDGET: EngineError = EngineError::new(
    ErrorCode::ResourceBudgetExceeded,
    "Sendspin source preparation exceeds memory admission",
);

fn native_format(wire: StreamFormat) -> PcmFormat {
    let representation = if wire == StreamFormat::PCM24 {
        PcmRepresentation::Signed24
    } else {
        PcmRepresentation::Signed16
    };
    PcmFormat::new(SAMPLE_RATE_HZ, ChannelLayout::Stereo, representation)
        .expect("Sendspin has a nonzero sample rate")
}

fn player_error(error: PlayerError) -> EngineError {
    match error {
        PlayerError::LocalBudget => EngineError::new(
            ErrorCode::ResourceBudgetExceeded,
            "Sendspin audio exceeds the player timeline budget",
        ),
        PlayerError::BindingMismatch => EngineError::new(
            ErrorCode::StaleSession,
            "Sendspin event belongs to another connection",
        ),
        _ => EngineError::new(ErrorCode::AssetInvalid, "Sendspin player lifecycle failed"),
    }
}
/// The host samples progress independently of the ordered stream phase events.
pub(crate) struct SendspinProgress {
    pub(super) value: Mutex<SendspinSourceObservation>,
    pending: AtomicBool,
}

impl SendspinProgress {
    pub(crate) fn new(initial: SendspinSourceObservation) -> Self {
        Self {
            value: Mutex::new(initial),
            pending: AtomicBool::new(false),
        }
    }

    pub(crate) fn sample(&self) -> Option<SendspinSourceObservation> {
        let value = self.value.try_lock().ok()?;
        // An event may already carry a later phase or gain than this held snapshot.
        (!self.pending.load(Ordering::Acquire)).then_some(*value)
    }

    fn publish(&self, observation: SendspinSourceObservation) {
        if let Ok(mut value) = self.value.try_lock() {
            *value = observation;
            self.pending.store(false, Ordering::Release);
        } else {
            self.pending.store(true, Ordering::Release);
        }
    }

    pub(crate) fn last(&self) -> Option<SendspinSourceObservation> {
        self.value.lock().ok().map(|value| *value)
    }

    pub(crate) fn record_boundary(&self, observation: SendspinSourceObservation) {
        if let Ok(mut value) = self.value.lock() {
            *value = observation;
            self.pending.store(false, Ordering::Release);
        }
    }
}

fn transport_error(error: DriverError) -> EngineError {
    EngineError::new(
        match error {
            DriverError::Expired
            | DriverError::Authentication
            | DriverError::Admission
            | DriverError::Unpaired
            | DriverError::UpgradeRefused => ErrorCode::AuthDenied,
            DriverError::Budget => ErrorCode::ResourceBudgetExceeded,
            _ => ErrorCode::AssetInvalid,
        },
        "Sendspin player connection failed",
    )
}
/// Returns the gain target and ramp length that the session's mute and volume facts require.
fn gain_target(snapshot: &SessionSnapshot) -> (Option<f64>, u32) {
    let zero = snapshot.software_gain_zero;
    let gain = (!snapshot.muted && !zero).then_some(snapshot.software_gain_db);
    (gain, if zero { 0 } else { snapshot.gain_ramp_frames })
}
/// Reports a start that opened no output.
/// The server stage that a reconnect handed this start stays in the report, so the next attempt gets it again.
pub(super) fn refuse_start(
    epochs: Epochs,
    shared: &Arc<SendspinProgress>,
    error: EngineError,
    failure_stage: Option<earph_core::sendspin_source::SendspinFailureStage>,
    events: &SyncSender<Event>,
) {
    let mut observation = SendspinSourceObservation::new(SendspinTransportPhase::Closed, 0);
    observation.failure_stage = failure_stage;
    if let Some(handed) = shared.last() {
        (observation.server_volume, observation.server_muted) =
            (handed.server_volume, handed.server_muted);
    }
    let event = SendspinSourceEvent {
        epochs,
        observation,
        error: Some(error.code),
    };
    report_closed(shared, event, events, None);
}
/// Records the closed source for readers of the shared observation and of worker events.
fn report_closed(
    shared: &Arc<SendspinProgress>,
    event: SendspinSourceEvent,
    events: &SyncSender<Event>,
    cancel_after_report: Option<&SendspinHandle>,
) {
    shared.record_boundary(event.observation);
    if let Some(handle) = cancel_after_report {
        handle.cancel();
    }
    // A departed event reader needs no report.
    let _ = events.send(Event::Sendspin(event, shared.clone()));
}

/// Reduces ordered transport events into timeline state and the availability declaration.
/// It owns no transport and no output, so tests drive it with plain player events.
struct Reducer {
    binding: PlayerBinding,
    timeline: RendererTimeline,
    /// The activation generation whose available state the transport accepted for sending.
    declared: Option<u64>,
    /// The activation generation whose available state reached the socket.
    available: Option<u64>,
    server_now: MonotonicClamp,
}
impl Reducer {
    fn new(binding: PlayerBinding, limits: TimelineLimits) -> Result<Self, EngineError> {
        Ok(Self {
            binding,
            timeline: RendererTimeline::prepare(binding, limits).map_err(player_error)?,
            declared: None,
            available: None,
            server_now: MonotonicClamp::default(),
        })
    }
    fn activated(&mut self, participating: bool) -> Result<(), EngineError> {
        self.timeline
            .set_participation(participating, participating)
            .map_err(player_error)
    }
    /// A partial clear cannot retract audio before `written`, which already left for the output.
    fn player(
        &mut self,
        event: PlayerEvent<'_>,
        accept_audio: bool,
        written: Option<ServerPosition>,
    ) -> Result<TimelineAction, EngineError> {
        self.timeline
            .apply(event, self.binding, accept_audio, written)
            .map_err(player_error)
    }
    /// The timeline rejects a regressing clock, so a later mapping revision cannot step back.
    fn advance(&mut self, server_us: i64) -> Result<(), EngineError> {
        let now = ServerPosition::new(self.server_now.clamp(server_us), 0).map_err(player_error)?;
        self.timeline
            .advance_server_time(now, OUTPUT_DELAY_MS)
            .map_err(player_error)
    }
    /// Returns the activation generation that still needs an available declaration.
    fn undeclared(&self, player: Option<PlayerObservation>) -> Option<u64> {
        player
            .filter(|player| player.participating)
            .map(|player| player.activation_generation)
            .filter(|generation| self.declared != Some(*generation))
    }
    /// A closing transport revokes participation before it reports its end.
    /// Only a new activation generation returns an available player to `Preparing`.
    fn phase(&mut self, player: Option<PlayerObservation>) -> SendspinTransportPhase {
        let generation = player.map(|player| player.activation_generation);
        if player
            .is_some_and(|player| player.participating && player.state_sent && player.available)
        {
            self.available = generation;
        }
        if self.timeline.stream_active() {
            SendspinTransportPhase::Streaming
        } else if generation.is_some() && self.available == generation {
            SendspinTransportPhase::AwaitingStream
        } else {
            SendspinTransportPhase::Preparing
        }
    }
}

enum PeriodInput {
    Closed,
    Pending,
    Ready {
        mapping: Option<UsableMapping>,
        player: Option<PlayerObservation>,
    },
}

/// What the frames in the period are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Span {
    /// Samples of the held chunk.
    Audio,
    /// Silence that the scheduler placed before or between chunks.
    Silence,
    /// The held chunk's next frame, written again to correct drift.
    Repeat,
    /// Silence that keeps the output running while no audio is due.
    Idle,
}

/// The worker borrows samples from this lease until the last frame leaves for output.
struct Held {
    lease: RendererChunk,
    /// The index of the first frame that has not left for the output period.
    offset: usize,
    /// Whether the scheduler decided to write the samples from `offset` on.
    scheduled: bool,
    #[cfg(all(test, target_os = "linux"))]
    last_wait: Option<super::sendspin_tests::AnchorWait>,
}

/// The flags that the worker handle shares with a source.
pub(super) struct Flags {
    pub initial_format: StreamFormat,
    /// Ends the source without a queued action.
    pub cancel: Arc<AtomicBool>,
    /// Set once the owner shuts down.
    pub shutting_down: Arc<AtomicBool>,
    /// Whether the session start asked for drift correction. Without it this source only measures drift.
    pub correct_drift: bool,
}

pub(super) trait PlaybackClock {
    fn now_us(&self) -> Result<i64, EngineError>;
}

impl PlaybackClock for MonotonicDomain {
    fn now_us(&self) -> Result<i64, EngineError> {
        Ok(self.sample().map_err(transport_error)?.microseconds())
    }
}

pub(super) struct SendspinPlayback<C: PlaybackClock = MonotonicDomain> {
    settings: Settings,
    handle: SendspinHandle,
    observer: SendspinObserver,
    /// Transport payload, decoded PCM and the fixed timeline queues.
    source_bytes: u64,
    clock: C,
    flags: Flags,
    state: PlayerState,
    reducer: Reducer,
    output: Box<dyn Output>,
    backend: Result<Arc<earph_core::session::BackendObservation>, EngineError>,
    /// A stream restart or replacement output invalidates every outstanding preview.
    graph_generation: Arc<AtomicU64>,
    pipeline: Option<PreparedPipeline>,
    filter_format_changed: bool,
    processing: Option<SendspinProcessingObservation>,
    connection_epochs: Epochs,
    period: PcmBlock,
    /// The frame range of `period` that the output has not accepted yet.
    pending: Option<(usize, usize)>,
    /// What `period` holds.
    span: Span,
    held: Option<Held>,
    scheduler: Scheduler,
    /// Where the last scheduled chunk ends on the server timeline.
    previous_end: Option<ServerPosition>,
    /// Scheduled silence frames that precede the held chunk's samples.
    silence: u64,
    /// Times the held chunk's next frame is still written before the chunk itself, to correct drift.
    repeat: u64,
    /// Frames that drift correction skipped at the start of the held chunk.
    /// They count once the frame behind them reaches the output.
    pending_drop: u64,
    /// Frames that drift correction dropped, and frames that the output took a second time.
    correction_dropped_frames: u64,
    correction_repeated_frames: u64,
    /// How far the output's held-frame report steps.
    report_step: ReportStep,
    /// Whether the output accepted frames since it was last prepared.
    /// ALSA fails a delay query on an output that holds none.
    primed: bool,
    /// The value of `submitted_frames` when the output last accepted a scheduled frame.
    /// Every frame accepted since then is idle silence.
    scheduled_until: u64,
    /// Scheduled frames that the output accepted since the last idle silence before them.
    scheduled_run: u64,
    /// A running output that counts its queued frames holds at most this many frames of scheduled audio.
    scheduled_depth: u64,
    /// Frames of output time that passed with nothing queued, summed over every output of this source.
    starved_frames: Option<u64>,
    /// The starved count of the current output at its last report.
    starved_seen: u64,
    /// Scheduled frames that the output still held at the latest full clear. They played on.
    clear_held_frames: Option<u64>,
    max_clear_held_frames: u64,
    /// Measured scheduled frames that the output discarded across discontinuities.
    output_discarded_frames: u64,
    output_discard_count_incomplete: bool,
    delay_basis: Option<&'static str>,
    /// Decides when a live stream without due audio owes the output idle silence.
    pacer: SilencePacer,
    /// Idle silence must fit before this time, or it makes the waiting head chunk late.
    idle_before: Option<i64>,
    /// Idle silence frames that the output accepted.
    idle_silence_frames: u64,
    /// Output underruns that this source recovered from.
    underruns: u64,
    gain: GainRamp,
    /// The server's volume and mute. This stage only attenuates behind `gain`, which holds Earph's own level.
    stage: crate::sendspin_volume::ServerStage,
    sequence: u64,
    submitted_frames: u64,
    shared: Arc<SendspinProgress>,
    meter: meter::Meter,
    published: SendspinSourceObservation,
    events: SyncSender<Event>,
}
impl<C: PlaybackClock> SendspinPlayback<C> {
    /// Opens the initial output before the server selects a stream format.
    pub(super) fn start(
        settings: Settings,
        handle: SendspinHandle,
        clock: C,
        binding: PlayerBinding,
        shared: Arc<SendspinProgress>,
        flags: Flags,
        events: &SyncSender<Event>,
    ) -> Option<Self> {
        let epochs = settings.snapshot.epochs;
        let prepared = Self::prepare(
            settings,
            handle,
            clock,
            binding,
            (shared.clone(), flags),
            events,
        );
        match prepared {
            Ok(source) => Some(source),
            Err(error) => {
                let stage = (error.code == ErrorCode::DeviceUnavailable)
                    .then_some(earph_core::sendspin_source::SendspinFailureStage::OutputPrepare);
                refuse_start(epochs, &shared, error, stage, events);
                None
            }
        }
    }
    fn prepare(
        settings: Settings,
        handle: SendspinHandle,
        clock: C,
        binding: PlayerBinding,
        (shared, flags): (Arc<SendspinProgress>, Flags),
        events: &SyncSender<Event>,
    ) -> Result<Self, EngineError> {
        let epochs = settings.snapshot.epochs;
        let config = settings.snapshot.output.as_ref().ok_or(FAILED)?;
        let limit = crate::sendspin_schedule::unbounded_buffer_limit_frames(SAMPLE_RATE_HZ);
        if config.backend == earph_core::control::OutputBackend::Alsa
            && u64::from(config.buffer_frames) > limit
        {
            return Err(LONG_BUFFER);
        }
        let format = native_format(flags.initial_format);
        let limits = TimelineLimits::default();
        // Every fallible step precedes the source, whose drop reports a clean close.
        let mut gain = GainRamp::new(format)?;
        let (target, ramp) = gain_target(&settings.snapshot);
        gain.set_target(target, ramp)?;
        // A session starts at full volume. A reconnect hands its stage on in the shared observation.
        let (volume, muted) = shared
            .last()
            .map_or((100, false), |seen| (seen.server_volume, seen.server_muted));
        let volume = Volume::new(volume).map_err(player_error)?;
        let stage = crate::sendspin_volume::ServerStage::new(format, volume, muted)?;
        let mut scheduler = Scheduler::new(SAMPLE_RATE_HZ).map_err(|_| SCHEDULE)?;
        scheduler.set_drift_correction(flags.correct_drift);
        let depth = (config.period_frames.saturating_mul(IDLE_DEPTH_PERIODS))
            .max(SAMPLE_RATE_HZ / 1000 * IDLE_DEPTH_MIN_MS)
            .min(config.buffer_frames);
        let scheduled_depth = depth.max(SAMPLE_RATE_HZ / 1000 * SCHEDULED_DEPTH_MS);
        let pacer = SilencePacer::new(SAMPLE_RATE_HZ, depth.into()).map_err(|_| SCHEDULE)?;
        let output = output::open(config, format, epochs)?;
        #[cfg(all(test, target_os = "linux"))]
        let output = super::sendspin_tests::underrun_seam(output);
        // The schedule writes each chunk earlier by the applied device latency,
        // so the server must send it that much earlier.
        let state = Self::player_state(&*output, 0, &stage)?;
        let observer = handle.observer();
        // The renderer retains both wire precisions in four-byte slots.
        let decoded = limits.decoded_frames() * size_of::<[i16; 2]>();
        let source_bytes = observer
            .transport_payload_limit()
            .checked_add(decoded)
            .and_then(|n| n.checked_add(RendererTimeline::metadata_capacity_bytes(limits)))
            .ok_or(BUDGET)? as u64;
        let retained_audio_bytes = Self::retained_audio_bytes(
            source_bytes,
            output.audio_storage_bytes()?,
            format,
            config.period_frames.into(),
        )?;
        let retained = settings
            .snapshot
            .profile_storage_bytes
            .checked_add(retained_audio_bytes.get())
            .ok_or(BUDGET)?;
        MemoryBudget::default().admit(usize::try_from(retained).map_err(|_| BUDGET)?)?;
        let reducer = Reducer::new(binding, limits)?;
        let period = PcmBlock::prepare(
            format,
            config.period_frames as usize,
            epochs,
            MemoryBudget::default(),
        )?;
        let published = SendspinSourceObservation {
            retained_audio_bytes: Some(retained_audio_bytes),
            output_format: SourceFormatFact::known(format),
            server_volume: stage.volume().get(),
            server_muted: stage.muted(),
            ..SendspinSourceObservation::new(SendspinTransportPhase::Preparing, 0)
        };
        shared.record_boundary(published);
        let event = SendspinSourceEvent {
            epochs,
            observation: published,
            error: None,
        };
        emit(events, Event::Sendspin(event, shared.clone()))?;
        Ok(Self {
            observer,
            source_bytes,
            handle,
            clock,
            flags,
            state,
            reducer,
            backend: output.observation().map(Arc::new),
            graph_generation: Arc::new(AtomicU64::new(0)),
            pipeline: None,
            filter_format_changed: false,
            processing: None,
            connection_epochs: epochs,
            output,
            period,
            pending: None,
            span: Span::Audio,
            held: None,
            scheduler,
            previous_end: None,
            silence: 0,
            repeat: 0,
            pending_drop: 0,
            correction_dropped_frames: 0,
            correction_repeated_frames: 0,
            report_step: ReportStep::default(),
            primed: false,
            scheduled_until: 0,
            scheduled_run: 0,
            scheduled_depth: scheduled_depth.into(),
            starved_frames: None,
            starved_seen: 0,
            clear_held_frames: None,
            max_clear_held_frames: 0,
            output_discarded_frames: 0,
            output_discard_count_incomplete: false,
            delay_basis: None,
            pacer,
            idle_before: None,
            idle_silence_frames: 0,
            underruns: 0,
            gain,
            stage,
            sequence: 0,
            submitted_frames: 0,
            shared,
            meter: meter::Meter::new(),
            published,
            events: events.clone(),
            settings,
        })
    }
    fn retained_audio_bytes(
        source_bytes: u64,
        native_bytes: u64,
        format: PcmFormat,
        period_frames: u64,
    ) -> Result<std::num::NonZeroU64, EngineError> {
        let period = format.storage_bytes(period_frames)? as u64;
        source_bytes
            .checked_add(native_bytes)
            .and_then(|n| n.checked_add(period))
            .and_then(std::num::NonZeroU64::new)
            .ok_or(BUDGET)
    }

    fn refresh_backend(&mut self) -> Result<(), EngineError> {
        self.backend = self.output.observation().map(Arc::new);
        self.published.retained_audio_bytes = Some(Self::retained_audio_bytes(
            self.source_bytes,
            self.output.audio_storage_bytes()?,
            self.period.header().format,
            self.period.capacity_frames() as u64,
        )?);
        Ok(())
    }

    fn event(&self, error: Option<ErrorCode>) -> SendspinSourceEvent {
        SendspinSourceEvent {
            epochs: self.connection_epochs,
            observation: self.published,
            error,
        }
    }
    fn invalidate_graph_input(&self) {
        // The playback worker owns the only writer. Saturation permanently refuses further previews.
        let generation = self.graph_generation.load(Ordering::Relaxed);
        self.graph_generation
            .store(generation.saturating_add(1), Ordering::Release);
    }

    /// Snapshot the observed stream and opened client only on an explicit local validation.
    pub(super) fn graph_input(
        &self,
        source: &Arc<AtomicBool>,
    ) -> Result<crate::graph::SendspinGraphInput, EngineError> {
        if !Arc::ptr_eq(source, &self.flags.cancel)
            || source.load(Ordering::Acquire)
            || self.reducer.timeline.format().is_none()
            || !self.reducer.timeline.stream_active()
        {
            return Err(GRAPH_SOURCE_CHANGED);
        }
        let generation = self.graph_generation.load(Ordering::Acquire);
        if generation == u64::MAX {
            return Err(GRAPH_SOURCE_CHANGED);
        }
        let format = self.period.header().format;
        Ok(crate::graph::SendspinGraphInput {
            format,
            backend: self.backend.clone()?,
            generation: self.graph_generation.clone(),
            observed_generation: generation,
            source_bytes: self.source_bytes,
            max_processing_delay_frames: self
                .device_latency()
                .0
                .max_processing_delay_frames(SAMPLE_RATE_HZ),
        })
    }

    fn set_gain(&mut self) -> Result<(), EngineError> {
        let (gain, ramp) = gain_target(&self.settings.snapshot);
        if let Some(render) = self
            .pipeline
            .as_mut()
            .and_then(PreparedPipeline::render_mut)
        {
            render.set_gain_target(gain, ramp).map_err(render_error)?;
        } else {
            self.gain.set_target(gain, ramp)?;
        }
        if gain.is_none()
            && ramp == 0
            && let Some((offset, _)) = self.pending
        {
            silence_period_suffix(&mut self.period, offset)?;
        }
        Ok(())
    }
    /// Mute always applies. Other settings apply only within this source's session epoch.
    pub(super) fn apply_settings(
        &mut self,
        mut settings: Settings,
        returned: &SyncSender<Settings>,
    ) -> Result<(), EngineError> {
        if settings.snapshot.epochs.session == self.settings.snapshot.epochs.session {
            // The opened output keeps its epochs until this source closes.
            settings.snapshot.epochs = self.settings.snapshot.epochs;
            std::mem::swap(&mut self.settings, &mut settings);
        } else if settings.snapshot.muted {
            self.settings.snapshot.muted = true;
        }
        if let Err(undelivered) = returned.try_send(settings) {
            let _ = self.close(Some(FAILED));
            drop(undelivered);
            return Err(FAILED);
        }
        self.set_gain()
    }
    /// Refuses controls that this source cannot honor. Returns every other action unchanged.
    pub(super) fn refuse(&self, action: Action) -> Option<Action> {
        let event = match action {
            Action::Seek { .. } | Action::SeekDsd { .. } => Event::Sendspin(
                self.event(Some(ErrorCode::CapabilityUnsupported)),
                self.shared.clone(),
            ),
            action => return Some(action),
        };
        let _ = self.events.send(event);
        None
    }
    pub(super) fn activate_graph(
        &mut self,
        mut settings: Settings,
        activation: GraphActivationRequest,
        pipeline: PreparedPipeline,
    ) -> Result<(), EngineError> {
        let result = self.install_graph(&mut settings, &activation, pipeline);
        let failure = result.as_ref().err().copied();
        if let Some(error) = failure {
            let _ = self.close(Some(error));
        }
        if let Err(undelivered) = self.events.send(Event::SendspinGraphFinished {
            _settings: settings,
            activation,
            result,
        }) {
            if failure.is_none() {
                let _ = self.close(Some(FAILED));
            }
            drop(undelivered);
            return Err(FAILED);
        }
        Ok(())
    }

    fn install_graph(
        &mut self,
        settings: &mut Settings,
        activation: &GraphActivationRequest,
        mut pipeline: PreparedPipeline,
    ) -> Result<InstalledGraph, EngineError> {
        let binding = pipeline.binding();
        let preview = pipeline.preview();
        if self.flags.cancel.load(Ordering::Acquire)
            || !pipeline.matches_sendspin(&self.graph_generation)
            || self.settings.snapshot.epochs.session != binding.epochs.session
            || self.settings.snapshot.owner_id.as_ref() != Some(&binding.owner_id)
            || self.settings.snapshot.session_id.as_ref() != Some(&binding.session_id)
            || self.settings.snapshot.device_epoch != binding.device_epoch
            || binding != &activation.previous_binding
            || settings.snapshot.epochs != activation.epochs
            || !settings.snapshot.muted
            || self.reducer.timeline.format().is_none()
            || preview.graph_hash != activation.prepared.preview.graph_hash
            || preview.source_format != self.period.header().format
            || preview.native_output_format != preview.source_format
            || preview.backend.as_ref() != self.backend.as_ref().ok().map(Arc::as_ref)
            || pipeline.render().is_none()
        {
            return Err(GRAPH_SOURCE_CHANGED);
        }
        let frames = preview
            .timing
            .latency_frames()
            .ok_or(GRAPH_SOURCE_CHANGED)?;
        let state = Self::player_state(&*self.output, frames, &self.stage)?;
        let ack = InstalledGraph {
            source_epochs: self.connection_epochs,
            format: preview.source_format,
            backend: self.backend.clone()?,
            activation_frame: self.submitted_frames,
        };
        let graph_epoch = settings.snapshot.graph_epoch.checked_add(1).ok_or(BUDGET)?;
        pipeline.reset(activation.epochs).map_err(render_error)?;
        // The native client and the server connection keep their original epochs.
        // A partially written period belongs to the old graph. Silence its remaining frames.
        if let Some((offset, _)) = self.pending {
            silence_period_suffix(&mut self.period, offset)?;
        }
        std::mem::swap(&mut self.settings, settings);
        self.pipeline = Some(pipeline.activate());
        self.processing = Some(SendspinProcessingObservation {
            graph_epoch,
            saturation_count: 0,
        });
        self.set_gain()?;
        self.state = state;
        self.reducer.declared = None;
        self.scheduler.set_processing_delay(frames);
        self.previous_end = None;
        if let Some(held) = &mut self.held {
            held.scheduled = false;
        }
        self.silence = 0;
        self.repeat = 0;
        Ok(ack)
    }

    fn player_state(
        output: &dyn Output,
        processing_delay_frames: u64,
        stage: &crate::sendspin_volume::ServerStage,
    ) -> Result<PlayerState, EngineError> {
        let latency = output.device_latency().map(|device| device.frames);
        let delay_ms = processing_delay_frames
            .checked_mul(1000)
            .ok_or(BUDGET)?
            .div_ceil(u64::from(SAMPLE_RATE_HZ));
        let lead = LatencyAdmission::new(SAMPLE_RATE_HZ, latency)
            .lead_time_ms()
            .checked_add(delay_ms)
            .ok_or(BUDGET)?;
        let floor = MIN_BUFFER_MS
            .checked_add(u32::try_from(lead).map_err(|_| BUDGET)?)
            .ok_or(BUDGET)?;
        Ok(
            PlayerState::new(OUTPUT_DELAY_MS, REQUIRED_LEAD_TIME_MS + lead, floor)
                .map_err(player_error)?
                .with_volume(stage.volume(), stage.muted()),
        )
    }

    /// Drops filter history after a discontinuity without changing the connection epoch.
    fn reset_filter(&mut self) -> Result<(), EngineError> {
        self.meter.reset();
        if let Some(render) = self
            .pipeline
            .as_mut()
            .and_then(PreparedPipeline::render_mut)
        {
            let epochs = render.graph().epochs().next_stream()?;
            render.reset(epochs).map_err(render_error)?;
            if let Some(processing) = &mut self.processing {
                processing.saturation_count = 0;
            }
            let (gain, ramp) = gain_target(&self.settings.snapshot);
            render.set_gain_target(gain, ramp).map_err(render_error)?;
        }
        Ok(())
    }

    /// Quantize a graph period once and keep it available for partial native writes.
    fn process_filter(&mut self, frames: usize) -> Result<(), EngineError> {
        let render = self
            .pipeline
            .as_mut()
            .and_then(PreparedPipeline::render_mut)
            .ok_or(FAILED)?;
        let header = self.period.header();
        self.period.set_span(
            render.graph().epochs(),
            header.sequence,
            header.frame_position,
            frames as u64,
        )?;
        let report = render
            .process(&self.period, 0, frames)
            .map_err(render_error)?;
        let processing = self.processing.as_mut().ok_or(FAILED)?;
        processing.saturation_count = processing
            .saturation_count
            .saturating_add(report.saturation_count);
        for index in 0..frames * 2 {
            let sample = render.period().integer_sample(index).ok_or(FAILED)?;
            self.period.set_integer_sample(index, sample)?;
        }
        self.period.set_span(
            header.epochs,
            header.sequence,
            header.frame_position,
            frames as u64,
        )
    }

    /// Stops the output, cancels the connection, and reports the closed source once.
    /// A close without an error is local: a stop, a pause, a takeover by another source, or a shutdown.
    /// The server then learns the reason from a goodbye.
    pub(super) fn close(&mut self, error: Option<EngineError>) -> Result<(), EngineError> {
        if self.published.phase == SendspinTransportPhase::Closed {
            return Ok(());
        }
        self.invalidate_graph_input();
        // Network sends the goodbye on its own thread. The output stops here without a wait for it.
        // A source that failed gives no reason: none of the specification's reasons would be true.
        let filter_close = self.filter_format_changed
            && error.is_some_and(|failure| failure.code == ErrorCode::FormatUnsupported);
        match error {
            None if self.flags.shutting_down.load(Ordering::Acquire) => {
                self.handle.leave(Farewell::Shutdown)
            }
            None => self.handle.leave(Farewell::UserRequest),
            // Preserve the measured stop outcome before Network can report a local cancellation.
            Some(_) if filter_close => {}
            Some(_) => self.handle.cancel(),
        }
        let stopped = self.output.stop();
        // A closed source holds no anchor. Its cumulative timing facts stay readable.
        self.scheduler.reset();
        self.published = self.observed(SendspinTransportPhase::Closed);
        if filter_close && stopped.is_ok() {
            self.published.last_end = Some(SendspinConnectionEnd::FilterFormatChanged);
        }
        let event = self.event(stopped.err().or(error).map(|error| error.code));
        report_closed(
            &self.shared,
            event,
            &self.events,
            filter_close.then_some(&self.handle),
        );
        stopped
    }
    /// Returns what the schedule does with the latency that the output device reports,
    /// and the delay basis that names an applied latency.
    /// A reopened output reads its device again, so this asks the output each time.
    fn device_latency(&self) -> (LatencyAdmission, Option<&'static str>) {
        let reported = self.output.device_latency();
        let admission = LatencyAdmission::new(SAMPLE_RATE_HZ, reported.map(|device| device.frames));
        let basis = reported
            .filter(|_| admission.applied())
            .map(|device| device.basis);
        (admission, basis)
    }
    fn observed(&self, phase: SendspinTransportPhase) -> SendspinSourceObservation {
        let facts = self.scheduler.snapshot();
        let (latency, _) = self.device_latency();
        SendspinSourceObservation {
            phase,
            submitted_frames: self.submitted_frames,
            // One source serves one connection. The Host runtime writes the reconnect facts.
            reconnects: 0,
            reconnect_attempts: 0,
            last_end: None,
            last_end_code: None,
            failure_stage: None,
            server_volume: self.stage.volume().get(),
            server_muted: self.stage.muted(),
            upstream: Default::default(),
            // Sendspin declares no original format, and nothing stands in for it.
            original_format: SourceFormatFact::unknown(SourceFormatUnknown::NotDeclared),
            received_format: SourceFormatFact::from_option(
                self.reducer.timeline.format().map(native_format),
                SourceFormatUnknown::NoStream,
            ),
            retained_audio_bytes: self.published.retained_audio_bytes,
            output_identity_sha256: self
                .backend
                .as_ref()
                .ok()
                .and_then(|b| b.core_audio_identity()),
            output_format: if phase == SendspinTransportPhase::Closed {
                SourceFormatFact::unknown(SourceFormatUnknown::NoOutput)
            } else {
                SourceFormatFact::known(self.period.header().format)
            },
            processing: self
                .processing
                .filter(|_| phase == SendspinTransportPhase::Streaming),
            meter: self
                .meter
                .reading
                .filter(|_| phase == SendspinTransportPhase::Streaming),
            timing: SendspinTiming {
                qualification: match facts.qualification {
                    Qualification::Unqualified => SendspinTimingQualification::Unqualified,
                },
                correction: match facts.correction {
                    Correction::None => SendspinTimingCorrection::None,
                    Correction::DropFrames => SendspinTimingCorrection::DropFrames,
                    Correction::RepeatFrames => SendspinTimingCorrection::RepeatFrames,
                },
                anchored: facts.anchored,
                anchors: facts.anchors,
                underruns: self.underruns,
                start_error_us: facts.start_error_us,
                last_error_us: facts.last_error_us,
                max_abs_error_us: facts.max_abs_error_us,
                drift_mode: match facts.drift_mode {
                    DriftMode::Off => SendspinDriftMode::Off,
                    DriftMode::Measuring => SendspinDriftMode::Measuring,
                    DriftMode::Correcting => SendspinDriftMode::Correcting,
                },
                correction_requested: self.flags.correct_drift,
                correction_refusal: facts.correction_refusal,
                report_step_frames: self.report_step.frames(),
                drift_error_us: facts.drift_error_us,
                drift_baseline_us: facts.drift_baseline_us,
                max_abs_drift_error_us: facts.max_abs_drift_error_us,
                correction_dropped_frames: self.correction_dropped_frames,
                correction_repeated_frames: self.correction_repeated_frames,
                // The counts never fall, so this state never returns to unverified.
                correction_preservation: if self.correction_dropped_frames
                    + self.correction_repeated_frames
                    > 0
                {
                    earph_core::session::PreservationState::Modified
                } else {
                    earph_core::session::PreservationState::Unverified
                },
                resync_conditions: facts.resync_conditions,
                resyncs: facts.resyncs,
                inserted_silence_frames: facts.inserted_silence_frames,
                idle_silence_frames: self.idle_silence_frames,
                dropped_frames: facts.dropped_frames,
                late_chunks: facts.late_chunks,
                starved_frames: self.starved_frames,
                clear_held_frames: self.clear_held_frames,
                max_clear_held_frames: self.max_clear_held_frames,
                output_discarded_frames: self.output_discarded_frames,
                output_discard_count_incomplete: self.output_discard_count_incomplete,
                first_lead_us: facts.first_lead_us,
                min_first_lead_us: facts.min_first_lead_us,
                first_wait_us: facts.first_wait_us,
                max_first_wait_us: facts.max_first_wait_us,
                mapping_revision: facts.mapping_revision,
                backend_delay_known: facts.delay_known,
                backend_delay_basis: self.delay_basis,
                device_latency_frames: latency.reported_frames(),
                device_latency_applied: latency.applied(),
            },
        }
    }
    /// Runs one bounded tick. Returns true when the connection ended without a fault.
    pub(super) fn step(&mut self) -> Result<bool, EngineError> {
        // A closed source reports nothing more. A set flag ends the source like a stop.
        if self.published.phase == SendspinTransportPhase::Closed
            || self.flags.cancel.load(Ordering::Acquire)
        {
            return Ok(true);
        }
        let (mapping, player) = match self.poll_inputs()? {
            PeriodInput::Closed => return Ok(true),
            PeriodInput::Pending => {
                // Give the producer time to release its state, then return to worker control.
                thread::sleep(Duration::from_millis(1));
                return Ok(false);
            }
            PeriodInput::Ready { mapping, player } => (mapping, player),
        };
        if self.flags.cancel.load(Ordering::Acquire) {
            return Ok(true);
        }
        if let Some(mapping) = mapping {
            self.advance(mapping)?;
            if let Some(generation) = self.reducer.undeclared(player)
                && self
                    .handle
                    .try_player_state(generation, mapping, self.state, true)
                    .is_ok()
            {
                self.reducer.declared = Some(generation);
            }
        }
        let busy = match self.write(mapping) {
            Ok(busy) => busy,
            // An underrun fails an output call. The recovered output has audio to schedule.
            Err(error) => self.recover(error).map(|()| true)?,
        };
        self.publish(player)?;
        if !busy {
            // This sleep also bounds a scheduled wait, so the next tick drains events on time.
            // It is shorter than the anchor pad window, which absorbs the late wake as silence.
            thread::sleep(Duration::from_millis(1));
        }
        Ok(false)
    }
    fn poll_inputs(&mut self) -> Result<PeriodInput, EngineError> {
        let mut period = self.observer.player_period();
        loop {
            if self.flags.cancel.load(Ordering::Acquire) {
                return Ok(PeriodInput::Closed);
            }
            match period.poll() {
                Ok(PlayerPoll::Event(lease)) => self.apply_event(lease)?,
                Ok(PlayerPoll::Ready { mapping, player }) => {
                    return Ok(PeriodInput::Ready { mapping, player });
                }
                Err(DriverError::PeerClosed | DriverError::Cancelled) => {
                    return Ok(PeriodInput::Closed);
                }
                Err(DriverError::Busy) => return Ok(PeriodInput::Pending),
                Err(error) => return Err(transport_error(error)),
            }
        }
    }
    fn apply_event(&mut self, lease: EventLease) -> Result<(), EngineError> {
        let streaming = self.reducer.timeline.stream_active();
        match lease.event() {
            SessionEvent::Activated(notice) => self.reducer.activated(
                notice.roles.iter().any(|role| role == "player@v1")
                    && notice.activities == ["playback"],
            )?,
            // The transport returned an unsent player state. Declare it again.
            SessionEvent::Unsent(_) => self.reducer.declared = None,
            _ => {}
        }
        // A change ramps only inside contiguous audio. Otherwise the next audio starts at the new level.
        let flowing = self.scheduler.snapshot().anchored;
        if let Some(command) = lease.player_command()
            && self.stage.apply(command, flowing)?
        {
            // The specification wants a state report after every change.
            self.state = self
                .state
                .with_volume(self.stage.volume(), self.stage.muted());
            self.reducer.declared = None;
        }
        if let Some(event) = lease.player_event() {
            let full_clear = matches!(
                event,
                PlayerEvent::Clear {
                    from_timestamp_us: None,
                    ..
                }
            );
            let written = self.written_until()?;
            let available = lease.player_available();
            match self.reducer.player(event, available, written)? {
                TimelineAction::Started => {
                    self.invalidate_graph_input();
                    self.unanchor();
                    let format = native_format(self.reducer.timeline.format().ok_or(FAILED)?);
                    if format == self.period.header().format {
                        self.reset_filter()?;
                    } else {
                        self.change_format(format)?;
                    }
                }
                // A full clear cannot retract the audio that the output already holds.
                TimelineAction::Cleared(_) if full_clear => self.halt(false)?,
                TimelineAction::Cleared(_) => self.retract(written)?,
                _ => {}
            }
        }
        // A stream end or a lost player role stops the stream. Neither drains audio.
        // Both release the output: nothing feeds it between streams.
        if streaming && !self.reducer.timeline.stream_active() {
            self.invalidate_graph_input();
            self.halt(true)?;
        }
        Ok(())
    }
    fn change_format(&mut self, format: PcmFormat) -> Result<(), EngineError> {
        if self.pipeline.is_some() {
            self.filter_format_changed = true;
            return Err(EngineError::new(
                ErrorCode::FormatUnsupported,
                "Sendspin stream precision differs from the active graph input",
            ));
        }
        self.pending = None;
        self.release()?;
        self.reducer
            .timeline
            .discard_buffered_audio()
            .map_err(player_error)?;
        let held = self.held_scheduled_frames().ok().flatten();
        self.record_output_discard(held);
        let period_frames = self.period.capacity_frames();
        let old_format = self.period.header().format;
        let old_native = self.output.audio_storage_bytes()?;
        let old_staging =
            Self::retained_audio_bytes(0, old_native, old_format, period_frames as u64)?;
        // The stopped backend still owns its staging while both output periods overlap.
        let admit = |native_bytes| -> Result<_, EngineError> {
            let retained = Self::retained_audio_bytes(
                self.source_bytes,
                native_bytes,
                format,
                period_frames as u64,
            )?;
            let peak = self
                .settings
                .snapshot
                .profile_storage_bytes
                .checked_add(retained.get())
                .and_then(|bytes| bytes.checked_add(old_staging.get()))
                .ok_or(BUDGET)?;
            MemoryBudget::default().admit(usize::try_from(peak).map_err(|_| BUDGET)?)?;
            Ok(retained)
        };
        let config = self.settings.snapshot.output.as_ref().ok_or(FAILED)?;
        let estimate =
            crate::graph::replacement_staging_bytes(config, old_native, old_format, format)
                .ok_or(BUDGET)?;
        admit(estimate)?;
        self.output.stop()?;
        if self.flags.cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut output = output::open_replacing(
            config,
            format,
            self.connection_epochs,
            Some(self.output.as_ref()),
        )?;
        if self.flags.cancel.load(Ordering::Acquire) {
            return output.stop();
        }
        #[cfg(all(test, target_os = "linux"))]
        let output = super::sendspin_tests::underrun_seam(output);
        let retained = admit(output.audio_storage_bytes()?)?;
        let period = PcmBlock::prepare(
            format,
            period_frames,
            self.connection_epochs,
            MemoryBudget::default(),
        )?;
        let stage = crate::sendspin_volume::ServerStage::new(
            format,
            self.stage.volume(),
            self.stage.muted(),
        )?;
        let state = Self::player_state(output.as_ref(), 0, &stage)?;
        self.gain.set_representation(format.representation())?;
        self.backend = output.observation().map(Arc::new);
        self.output = output;
        self.period = period;
        self.meter.reset();
        self.stage = stage;
        if self.state != state {
            self.state = state;
            self.reducer.declared = None;
        }
        self.published.retained_audio_bytes = Some(retained);
        self.primed = false;
        self.scheduled_run = 0;
        self.scheduled_until = self.submitted_frames;
        self.starved_seen = 0;
        self.report_step = ReportStep::default();
        self.delay_basis = None;
        self.pacer.reset();
        Ok(())
    }
    /// Keeps the timeline's server clock current, or its wire budget never drains.
    fn advance(&mut self, mapping: UsableMapping) -> Result<(), EngineError> {
        let now = self.clock.now_us()?;
        match mapping.map_client_time(now, now, self.reducer.binding.clock()) {
            Ok(server) => self.reducer.advance(server.time_us),
            Err(TimingError::BindingMismatch) => Err(player_error(PlayerError::BindingMismatch)),
            // The transport ends a connection whose estimate expired; skip this tick.
            Err(_) => Ok(()),
        }
    }
    /// Returns where the audio that left the timeline for the output ends on the server timeline.
    fn written_until(&self) -> Result<Option<ServerPosition>, EngineError> {
        match &self.held {
            Some(held) if held.scheduled => held
                .lease
                .position()
                .add_frames(held.offset)
                .map(Some)
                .map_err(player_error),
            _ => Ok(self.previous_end),
        }
    }
    /// Drops the held chunk when a partial clear discarded it.
    /// The replacement audio then continues from `written`, so the anchor stays.
    /// Scheduled silence still owed lies before `written`, so it stays owed.
    fn retract(&mut self, written: Option<ServerPosition>) -> Result<(), EngineError> {
        if self
            .held
            .as_ref()
            .is_some_and(|held| !self.reducer.timeline.is_current(&held.lease))
        {
            self.release()?;
            self.previous_end = written;
        }
        Ok(())
    }
    /// Drops the audio that has not reached the output, and makes the next chunk anchor again.
    /// A full clear keeps the output running, because a restart costs more than the server's head start.
    /// The audio that the output already holds then plays out, and idle silence follows it.
    /// The next anchor counts those held frames as its delay.
    /// `release` stops the output instead and drops what it holds: nothing feeds it between streams.
    fn halt(&mut self, release: bool) -> Result<(), EngineError> {
        self.reset_filter()?;
        self.pending = None;
        self.release()?;
        self.unanchor();
        // A failed query gives no fact. The next write meets the same failure and recovers or ends the source.
        let held = self.held_scheduled_frames().ok().flatten();
        if !release {
            self.clear_held_frames = held;
            self.max_clear_held_frames = self.max_clear_held_frames.max(held.unwrap_or(0));
            return Ok(());
        }
        if !self.primed {
            // A prepared output that accepted no frame holds nothing to drop.
            return Ok(());
        }
        self.record_output_discard(held);
        match self.output.discard(self.connection_epochs) {
            Ok(()) => {
                self.refresh_backend()?;
                self.primed = false;
                self.pacer.reset();
                // A reopened output counts its starved frames from zero.
                self.starved_seen = 0;
                Ok(())
            }
            // A starved output underran before this halt. Its recovery prepares it again.
            Err(error) => self.recover(error),
        }
    }
    fn record_output_discard(&mut self, held: Option<u64>) {
        match held {
            Some(frames) => self.output_discarded_frames += frames,
            None => self.output_discard_count_incomplete = true,
        }
    }
    /// Returns the scheduled frames that the output still holds.
    /// The idle silence behind them and the idle silence before them do not count.
    /// Scheduled frames before that earlier idle silence do not count either; they have nearly played out.
    /// `None` means no fact: only a running output reports what it holds.
    fn held_scheduled_frames(&mut self) -> Result<Option<u64>, EngineError> {
        if !self.primed {
            return Ok(Some(0));
        }
        if !self.output.is_running() {
            return Ok(None);
        }
        let idle_tail = self.submitted_frames - self.scheduled_until;
        Ok(self
            .held_frames()?
            .map(|held| held.saturating_sub(idle_tail).min(self.scheduled_run)))
    }
    /// Returns how many scheduled frames a running output takes before it holds its depth.
    /// More would only wait there, and a full clear would leave all of it to play on.
    /// `None` means no bound: the output does not run yet, or it counts no queued frames from a cursor.
    /// A backend delay can count frames behind the buffer, and a bound on it could starve the device.
    fn room(&mut self) -> Result<Option<usize>, EngineError> {
        if !self.output.is_running() {
            return Ok(None);
        }
        let counters = self.progress()?;
        let (None, Some(cursor)) = (counters.delay, counters.restart_cursor) else {
            return Ok(None);
        };
        let held = counters.submitted.saturating_sub(cursor);
        let room = self.scheduled_depth.saturating_sub(held);
        Ok(Some(usize::try_from(room).unwrap_or(usize::MAX)))
    }
    /// Reprepares the output after an underrun and makes the unwritten audio anchor again.
    /// Idle silence keeps a running output fed, so only a stalled worker starves it.
    /// Every other failure returns unchanged. Gain and session settings stay as they are.
    fn recover(&mut self, error: EngineError) -> Result<(), EngineError> {
        // Only an output that accepted frames can underrun. This bound also ends a repeating fault.
        self.invalidate_graph_input();
        self.reset_filter()?;
        if !self.primed || !self.output.recover(self.connection_epochs)? {
            return Err(error);
        }
        self.refresh_backend()?;
        self.primed = false;
        self.pacer.reset();
        self.underruns += 1;
        let unwritten = self.pending.take().map_or(0, |(offset, end)| end - offset);
        if let Some(held) = self.held.as_mut() {
            if self.span == Span::Audio {
                // The held chunk takes back the samples that the output never accepted.
                held.offset -= unwritten;
            }
            // A chunk without samples left stays scheduled, so the scheduler releases it.
            held.scheduled = held.offset == held.lease.frames();
        }
        self.unanchor();
        Ok(())
    }
    /// Makes the next chunk anchor to its own timestamp.
    fn unanchor(&mut self) {
        self.scheduler.reset();
        self.previous_end = None;
        self.silence = 0;
        // The audio breaks off here, so a server ramp must not wait for the next audio.
        self.stage.settle();
        self.repeat = 0;
    }
    fn release(&mut self) -> Result<(), EngineError> {
        let Some(held) = self.held.take() else {
            return Ok(());
        };
        // No frame of a chunk that leaves here with skipped frames reached the output, so none counts.
        self.pending_drop = 0;
        self.reducer
            .timeline
            .release_chunk(held.lease)
            .map_err(player_error)
    }
    /// Returns the frames that the output still holds, or `None` when the backend reports no fact.
    /// A backend without a delay report counts the accepted frames past its restart cursor.
    /// That cursor is callback delivery or a queue clock, never an audible position.
    /// The device latency lies behind these frames, so the idle pacer never sees it.
    fn held_frames(&mut self) -> Result<Option<u64>, EngineError> {
        if !self.primed {
            // An output that accepted no frame holds none.
            return Ok(Some(0));
        }
        let counters = self.progress()?;
        let held = counters.delay.or_else(|| {
            let cursor = counters.restart_cursor?;
            Some(counters.submitted.saturating_sub(cursor))
        });
        if let Some(starved) = counters.starved {
            // A reopened output counts from zero again.
            let before = if starved < self.starved_seen {
                0
            } else {
                self.starved_seen
            };
            self.starved_frames = Some(self.starved_frames.unwrap_or(0) + (starved - before));
            self.starved_seen = starved;
        }
        if held.is_some() {
            // The scheduler's delay includes an applied device latency, and the basis says so.
            let (_, latency_basis) = self.device_latency();
            self.delay_basis = Some(latency_basis.unwrap_or(counters.basis));
        }
        Ok(held)
    }
    /// Reads the output's counters, and lets the report step measure the position that they give.
    /// Every read counts, so the step covers the reads that the scheduler decides on.
    fn progress(&mut self) -> Result<output::Counters, EngineError> {
        let counters = self.output.progress()?;
        let held = counters.delay.or_else(|| {
            let cursor = counters.restart_cursor?;
            Some(counters.submitted.saturating_sub(cursor))
        });
        if let Some(held) = held {
            self.report_step
                .sample(counters.submitted.saturating_sub(held));
        }
        Ok(counters)
    }
    /// Asks the scheduler what to do with the unscheduled head chunk.
    /// Returns `None` while no usable clock mapping places the chunk.
    fn decide(&mut self, mapping: Option<UsableMapping>) -> Result<Option<Decision>, EngineError> {
        let (Some(mapping), Some(held)) = (mapping, self.held.as_ref()) else {
            return Ok(None);
        };
        // After an underrun the held chunk continues from its first unwritten frame.
        let position = held
            .lease
            .position()
            .add_frames(held.offset)
            .map_err(player_error)?;
        let frames = (held.lease.frames() - held.offset) as u64;
        let now_us = self.clock.now_us()?;
        let target = match mapping.port_target(
            position.microseconds_floor(),
            OUTPUT_DELAY_MS,
            now_us,
            self.reducer.binding.clock(),
        ) {
            Ok(target) => target,
            Err(TimingError::BindingMismatch) => {
                return Err(player_error(PlayerError::BindingMismatch));
            }
            // The transport ends a connection whose estimate expired; hold the chunk this tick.
            Err(_) => return Ok(None),
        };
        if !self.scheduler.snapshot().anchored {
            // The first sight records the head start that the server gave, before any wait for the output.
            self.scheduler.sight(target.time_us, now_us);
            // An anchor needs a running output. A device that still starts delays every frame behind it.
            // Idle silence starts the output meanwhile.
            if !self.output.is_running() {
                return Ok(None);
            }
        }
        // Whole frames between the previous chunk and this one. An overlap counts as no gap.
        let gap_ticks = self
            .previous_end
            .map_or(0, |end| position.ticks() - end.ticks());
        // The device reports its latency behind the frames that the output holds.
        let (latency, _) = self.device_latency();
        let held_frames = self.held_frames()?;
        let facts = ChunkFacts {
            target_us: target.time_us,
            mapping_revision: target.mapping_revision,
            frames,
            now_us,
            delay_frames: latency.delay_frames(held_frames),
            gap_frames: u64::try_from(gap_ticks / ServerPosition::TICKS_PER_FRAME).unwrap_or(0),
            // Only an output that holds frames gives a delay that measures drift.
            report_step_frames: held_frames
                .filter(|held| *held > 0)
                .and(self.report_step.frames()),
        };
        let decision = self.scheduler.decide(facts).map_err(|_| SCHEDULE)?;
        #[cfg(all(test, target_os = "linux"))]
        if let Some(held) = self.held.as_mut() {
            super::sendspin_tests::record_anchor(
                &mut held.last_wait,
                position.microseconds_floor(),
                facts,
                decision,
                self.scheduler.snapshot().correction,
            );
        }
        if let Decision::Wait { until_us } = decision {
            // The wait ends one pad window before the target. Idle silence may use half of that window.
            // A smaller allowance starves the output: its draining delay then keeps the wait open.
            self.idle_before = Some(until_us.saturating_add(ANCHOR_PAD_LIMIT_US / 2));
        }
        Ok(Some(decision))
    }
    /// Takes and schedules chunks until one has samples or silence to write.
    /// Returns false while the head chunk waits for its target or no chunk is queued.
    fn schedule(&mut self, mapping: Option<UsableMapping>) -> Result<bool, EngineError> {
        loop {
            if self.held.as_ref().is_some_and(|held| {
                (held.scheduled && held.offset == held.lease.frames())
                    || !self.reducer.timeline.is_current(&held.lease)
            }) {
                self.release()?;
            }
            if self.held.is_none() {
                let Some(lease) = self.reducer.timeline.take_chunk() else {
                    return Ok(false);
                };
                self.held = Some(Held {
                    lease,
                    offset: 0,
                    scheduled: false,
                    #[cfg(all(test, target_os = "linux"))]
                    last_wait: None,
                });
            }
            if self.held.as_ref().is_some_and(|held| held.scheduled) {
                return Ok(true);
            }
            match self.decide(mapping)? {
                None | Some(Decision::Wait { .. }) => return Ok(false),
                Some(Decision::DropChunk) => self.release()?,
                Some(Decision::Write {
                    prepend_silence_frames,
                    skip_frames,
                    repeat_frames,
                }) => {
                    let held = self.held.as_mut().ok_or(FAILED)?;
                    held.offset += usize::try_from(skip_frames).map_err(|_| SCHEDULE)?;
                    held.scheduled = true;
                    self.previous_end = Some(held.lease.end_position());
                    self.silence = prepend_silence_frames;
                    self.repeat = repeat_frames;
                    // An anchor skips late frames, and the scheduler counts those itself.
                    let corrects = self.scheduler.snapshot().correction == Correction::DropFrames;
                    self.pending_drop = if corrects { skip_frames } else { 0 };
                    if self.silence > 0 {
                        return Ok(true);
                    }
                }
            }
        }
    }
    /// Moves the next span of scheduled silence or received samples through gain into the period.
    /// Falls back to idle silence when the scheduler has neither.
    /// Returns false while a running output already holds its depth.
    fn fill(&mut self, mapping: Option<UsableMapping>) -> Result<bool, EngineError> {
        self.idle_before = None;
        if self.silence == 0 && !self.schedule(mapping)? {
            if self.primed && self.scheduled_until == self.submitted_frames {
                // No scheduled frame follows now, and the last accepted frame was scheduled.
                // An output that stages whole buffers holds a shorter tail back until more frames arrive.
                // Idle silence arrives only when the output runs low, behind the point that a queue has rendered.
                // The tail never played then, and no counter moved. So it leaves with its audio.
                self.output.flush()?;
            }
            return self.idle();
        }
        let capacity = match self.room()? {
            // The output holds its depth. The scheduled frames wait here, where a clear can still drop them.
            Some(0) => return Ok(false),
            Some(room) => self.period.capacity_frames().min(room),
            None => self.period.capacity_frames(),
        };
        self.span = if self.silence > 0 {
            Span::Silence
        } else if self.repeat > 0 {
            Span::Repeat
        } else {
            Span::Audio
        };
        let frames = if self.span == Span::Silence {
            let frames = usize::try_from(self.silence).map_or(capacity, |left| left.min(capacity));
            for index in 0..frames * 2 {
                self.period.set_integer_sample(index, 0)?;
            }
            self.silence -= frames as u64;
            frames
        } else if self.span == Span::Repeat {
            let held = self.held.as_ref().ok_or(FAILED)?;
            let frame = self
                .reducer
                .timeline
                .frames_i32(&held.lease, held.offset..held.offset + 1)
                .map_err(player_error)?
                .next()
                .ok_or(FAILED)?;
            let frames = usize::try_from(self.repeat).map_or(capacity, |left| left.min(capacity));
            for index in 0..frames * 2 {
                self.period
                    .set_integer_sample(index, i64::from(frame[index % 2]))?;
            }
            self.repeat -= frames as u64;
            frames
        } else {
            let held = self.held.as_mut().ok_or(FAILED)?;
            let frames = (held.lease.frames() - held.offset).min(capacity);
            let span = self
                .reducer
                .timeline
                .frames_i32(&held.lease, held.offset..held.offset + frames)
                .map_err(player_error)?;
            for (index, sample) in span.flatten().enumerate() {
                self.period.set_integer_sample(index, i64::from(sample))?;
            }
            held.offset += frames;
            frames
        };
        self.period.set_span(
            self.connection_epochs,
            self.sequence,
            self.submitted_frames,
            frames as u64,
        )?;
        self.sequence += 1;
        // Scheduled silence passes the gain too, so a ramp advances with it.
        if self.pipeline.is_some() {
            self.process_filter(frames)?;
        } else {
            self.gain.process(&mut self.period)?;
        }
        // The server stage comes second and only attenuates, so the output never exceeds Earph's level.
        self.stage.process(&mut self.period)?;
        self.pending = Some((0, frames));
        Ok(true)
    }
    /// Puts idle silence into the period when a live stream has no audio due and the output runs low.
    /// A stream end suspends the output, so nothing feeds it between streams.
    /// The direct path keeps its gain ramp for scheduled audio. A graph can emit delayed audio here.
    fn idle(&mut self) -> Result<bool, EngineError> {
        if !self.reducer.timeline.stream_active() {
            return Ok(false);
        }
        let now_us = self.clock.now_us()?;
        // Only a running output plays frames, so only its report corrects the estimate.
        if self.output.is_running()
            && let Some(held) = self.held_frames()?
        {
            self.pacer.correct(now_us, held);
        }
        let capacity = self.period.capacity_frames();
        let anchored = self.scheduler.snapshot().anchored;
        let owed = self.pacer.owed(now_us, self.idle_before, anchored);
        let frames = usize::try_from(owed).map_or(capacity, |owed| owed.min(capacity));
        if frames == 0 {
            return Ok(false);
        }
        // Idle silence ends contiguous playback, so the next chunk anchors again.
        if anchored {
            self.unanchor();
        }
        for index in 0..frames * 2 {
            self.period.set_integer_sample(index, 0)?;
        }
        self.period.set_span(
            self.connection_epochs,
            self.sequence,
            self.submitted_frames,
            frames as u64,
        )?;
        self.sequence += 1;
        if self.pipeline.is_some() {
            self.process_filter(frames)?;
            self.stage.process(&mut self.period)?;
        }
        self.span = Span::Idle;
        self.pending = Some((0, frames));
        Ok(true)
    }
    /// Writes at most one span. Returns false when the output needs neither audio nor idle silence now.
    fn write(&mut self, mapping: Option<UsableMapping>) -> Result<bool, EngineError> {
        if self.pending.is_none() && !self.fill(mapping)? {
            return Ok(false);
        }
        let (offset, end) = self.pending.ok_or(FAILED)?;
        match self.output.write(&self.period, offset, end - offset)? {
            Some(frames) => {
                self.submitted_frames += frames as u64;
                self.primed = true;
                let now_us = self.clock.now_us()?;
                self.pacer.accepted(now_us, frames as u64);
                self.meter.accept(&self.period, offset, frames);
                match self.span {
                    Span::Repeat => self.correction_repeated_frames += frames as u64,
                    // The chunk's audio now follows the audio before it, without the skipped frames.
                    Span::Audio => {
                        self.correction_dropped_frames += std::mem::take(&mut self.pending_drop)
                    }
                    Span::Silence | Span::Idle => {}
                }
                if self.span == Span::Idle {
                    self.idle_silence_frames += frames as u64;
                } else {
                    if self.scheduled_until != self.submitted_frames - frames as u64 {
                        // Idle silence came before these frames, so they start a new run.
                        self.scheduled_run = 0;
                    }
                    self.scheduled_run += frames as u64;
                    self.scheduled_until = self.submitted_frames;
                }
                self.pending = (offset + frames < end).then_some((offset + frames, end));
            }
            None => self.output.wait()?,
        }
        Ok(true)
    }
    fn publish(&mut self, player: Option<PlayerObservation>) -> Result<(), EngineError> {
        let phase = self.reducer.phase(player);
        let observation = self.observed(phase);
        if observation == self.published && !self.shared.pending.load(Ordering::Relaxed) {
            return Ok(());
        }
        let changed = observation.phase != self.published.phase;
        self.published = observation;
        self.shared.publish(observation);
        if changed {
            emit(
                &self.events,
                Event::Sendspin(self.event(None), self.shared.clone()),
            )?;
        }
        Ok(())
    }
}
/// Every exit path, including worker shutdown, reports the closed source.
impl<C: PlaybackClock> Drop for SendspinPlayback<C> {
    fn drop(&mut self) {
        let _ = self.close(None);
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "sendspin_drift_fixture.rs"]
pub(super) mod drift_fixture;

#[cfg(test)]
mod tests {
    use super::*;
    use earph_sendspin::{
        PlayerAudioFrame, message::ReceiveStamp, player::StreamFormat, timing::Binding,
    };

    #[test]
    fn a_missed_phase_snapshot_cannot_restore_old_server_gain() {
        let initial = SendspinSourceObservation::new(SendspinTransportPhase::AwaitingStream, 0);
        let shared = SendspinProgress::new(initial);
        let stream = SendspinSourceObservation {
            phase: SendspinTransportPhase::Streaming,
            server_muted: true,
            ..initial
        };
        let held = shared.value.lock().unwrap();
        shared.publish(stream);
        drop(held);
        assert!(shared.sample().is_none());
        shared.publish(stream);
        assert_eq!(shared.sample(), Some(stream));
    }

    fn reducer() -> Reducer {
        Reducer::new(
            PlayerBinding::new(Binding::new([3; 32], 1, 1), 1, 1),
            TimelineLimits::default(),
        )
        .unwrap()
    }
    fn stamp(microseconds: i64) -> ReceiveStamp {
        ReceiveStamp::new(microseconds).unwrap()
    }
    fn start(arrival: i64) -> PlayerEvent<'static> {
        PlayerEvent::Start {
            server_transmitted_us: 1000,
            format: StreamFormat::PCM,
            arrival: stamp(arrival),
        }
    }
    fn audio(payload: &[u8], arrival: i64) -> PlayerEvent<'_> {
        PlayerEvent::Audio {
            frame: PlayerAudioFrame {
                server_timestamp_us: 2000,
                send_ahead_us: 0,
                payload,
            },
            arrival: stamp(arrival),
        }
    }
    fn player(generation: u64, participating: bool, sent: bool) -> Option<PlayerObservation> {
        Some(PlayerObservation {
            activation_generation: generation,
            participating,
            state_sent: sent,
            available: sent,
        })
    }

    #[test]
    fn activation_start_audio_and_end_drive_the_timeline_in_order() {
        let mut reducer = reducer();
        assert_eq!(
            reducer.player(start(1), true, None).unwrap(),
            TimelineAction::Discarded,
            "an inactive player role discards lifecycle events"
        );
        reducer.activated(true).unwrap();
        assert_eq!(
            reducer.player(start(2), true, None).unwrap(),
            TimelineAction::Started
        );
        assert_eq!(
            reducer.phase(player(1, true, true)),
            SendspinTransportPhase::Streaming
        );
        let payload = [1, 0, 2, 0, 3, 0, 4, 0];
        assert_eq!(
            reducer.player(audio(&payload, 3), true, None).unwrap(),
            TimelineAction::Queued
        );
        let chunk = reducer.timeline.take_chunk().unwrap();
        assert!(
            reducer
                .timeline
                .frames(&chunk, 0..2)
                .unwrap()
                .copied()
                .eq([[1, 2], [3, 4]])
        );
        reducer.timeline.release_chunk(chunk).unwrap();
        reducer.player(audio(&payload, 4), true, None).unwrap_err();
        let later = PlayerAudioFrame {
            server_timestamp_us: 3000,
            send_ahead_us: 0,
            payload: &payload,
        };
        let later = PlayerEvent::Audio {
            frame: later,
            arrival: stamp(5),
        };
        assert_eq!(
            reducer.player(later, true, None).unwrap(),
            TimelineAction::Queued
        );
        let end = PlayerEvent::End { arrival: stamp(6) };
        assert_eq!(
            reducer.player(end, true, None).unwrap(),
            TimelineAction::Ended
        );
        assert!(
            reducer.timeline.take_chunk().is_none(),
            "a stream end discards queued audio"
        );
        assert_eq!(
            reducer.phase(player(1, true, true)),
            SendspinTransportPhase::AwaitingStream
        );
    }
    #[test]
    fn unavailable_delivery_and_deactivation_keep_audio_from_the_output() {
        let mut reducer = reducer();
        reducer.activated(true).unwrap();
        reducer.player(start(1), true, None).unwrap();
        let payload = [1, 0, 2, 0];
        assert_eq!(
            reducer.player(audio(&payload, 2), false, None).unwrap(),
            TimelineAction::Discarded
        );
        assert!(reducer.timeline.take_chunk().is_none());
        reducer.activated(false).unwrap();
        assert!(!reducer.timeline.stream_active());
        assert_eq!(
            reducer.phase(player(2, false, false)),
            SendspinTransportPhase::Preparing
        );
    }
    #[test]
    fn availability_is_declared_once_for_each_participating_activation() {
        let mut reducer = reducer();
        assert_eq!(reducer.undeclared(None), None);
        assert_eq!(reducer.undeclared(player(1, false, false)), None);
        assert_eq!(reducer.undeclared(player(1, true, false)), Some(1));
        assert_eq!(
            reducer.phase(player(1, true, false)),
            SendspinTransportPhase::Preparing,
            "an accepted declaration is not yet a sent state"
        );
        reducer.declared = Some(1);
        assert_eq!(reducer.undeclared(player(1, true, true)), None);
        assert_eq!(
            reducer.phase(player(1, true, true)),
            SendspinTransportPhase::AwaitingStream
        );
        assert_eq!(
            reducer.phase(player(1, false, false)),
            SendspinTransportPhase::AwaitingStream,
            "a closing transport revokes participation without a new activation"
        );
        assert_eq!(
            reducer.undeclared(player(2, true, false)),
            Some(2),
            "a new activation generation needs a fresh declaration"
        );
        assert_eq!(
            reducer.phase(player(2, true, false)),
            SendspinTransportPhase::Preparing
        );
    }
    #[test]
    fn the_long_buffer_refusal_names_the_declared_lead_time() {
        let lead = format!("lead time of {REQUIRED_LEAD_TIME_MS} ms");
        assert!(
            LONG_BUFFER.message.ends_with(&lead),
            "{}",
            LONG_BUFFER.message
        );
    }
    #[test]
    fn server_time_never_regresses_across_mapping_revisions() {
        let mut reducer = reducer();
        reducer.advance(5000).unwrap();
        // The timeline refuses a lower time, so this success proves the clamp.
        reducer.advance(4000).unwrap();
        assert_eq!(reducer.server_now.clamp(0), 5000);
        reducer.advance(6000).unwrap();
        assert_eq!(reducer.server_now.clamp(0), 6000);
    }
}
