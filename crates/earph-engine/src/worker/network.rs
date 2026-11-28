// ABOUTME: Adapts admitted HTTP FLAC to the shared playback and streaming renderer.
// ABOUTME: Preserves immutable source identity and retains timed-out transport ownership.
use super::*;
use crate::{
    network_decode::{NetworkFlacWorker, Outcome, Ready, RenderPoll, WorkerError},
    network_source::{LiveBinding, binding},
};
use earph_core::{
    audio::{BlockHeader, TimeDomain},
    network_source::*,
    session::{OutputActivity, PlaybackLoad},
};
use std::time::Instant;

const DENIED: EngineError = EngineError::new(
    ErrorCode::AuthDenied,
    "network execution authority expired or changed",
);
fn worker_error(error: WorkerError) -> EngineError {
    EngineError::new(
        match error {
            WorkerError::Busy | WorkerError::CleanupTimeout => ErrorCode::SourceBusy,
            WorkerError::StaleBinding => ErrorCode::StaleSession,
            _ => ErrorCode::AssetInvalid,
        },
        "network FLAC worker failed",
    )
}
fn outcome_error(outcome: Option<Outcome>) -> Option<EngineError> {
    match outcome {
        Some(Outcome::DecodeFailed(error)) => Some(error),
        Some(Outcome::TransportFailed(_)) => Some(EngineError::new(
            ErrorCode::AssetInvalid,
            "network transport failed",
        )),
        Some(Outcome::Internal) => Some(EngineError::new(
            ErrorCode::InternalFault,
            "network decoder failed",
        )),
        Some(Outcome::Cancelled) => Some(EngineError::new(
            ErrorCode::OperationCancelled,
            "network source cancelled",
        )),
        _ => None,
    }
}
impl RenderPoll {
    pub(crate) fn check_authority(
        self,
        authority: Result<bool, EngineError>,
    ) -> Result<Self, EngineError> {
        // A busy publication fence may hide an earlier failure. Retry without authorizing output.
        if matches!(self, Self::Pending) {
            return Ok(Self::Pending);
        }
        if let Self::Terminal(outcome) = &self
            && let Some(error) = outcome_error(Some(*outcome))
        {
            return Err(error);
        }
        if authority? {
            Ok(self)
        } else {
            Ok(Self::Pending)
        }
    }
}

/// Holds the facts read during one render step until the host builds its owned report.
pub(crate) struct NetworkProgress {
    binding: Arc<NetworkSourceBinding>,
    source_epochs: Epochs,
    event_epochs: Epochs,
    output_epochs: Epochs,
    graph_epoch: u64,
    device_epoch: u64,
    lifecycle: NetworkLifecycle,
    original_format: SourceFormatFact<DeclaredSourceFormat>,
    format: PcmFormat,
    output_format: PcmFormat,
    total_frames: Option<u64>,
    source_position_frames: u64,
    counters: Counters,
    input_peak: Option<f64>,
    output_peak: Option<f64>,
    modified: bool,
    backend: BackendObservation,
    output_activity: Option<OutputActivity>,
    load: PlaybackLoad,
    processing: Option<ProcessingProgress>,
    replacement_boundary: Option<Arc<NetworkReplacementBoundary>>,
}
impl NetworkProgress {
    fn into_observation(self) -> NetworkPlaybackObservation {
        NetworkPlaybackObservation {
            binding: (*self.binding).clone(),
            source_epochs: self.source_epochs,
            output_epochs: self.output_epochs,
            graph_epoch: self.graph_epoch,
            device_epoch: self.device_epoch,
            lifecycle: self.lifecycle,
            original_format: self.original_format,
            format: self.format,
            output_format: self.output_format,
            total_frames: self.total_frames,
            source_position_frames: self.source_position_frames,
            audible_source_position_frames: None,
            submitted_frames: self.counters.submitted,
            consumed_frames: self.counters.consumed,
            backend_delay_frames: self.counters.delay,
            consumption_basis: self.counters.basis,
            input_peak: self.input_peak,
            output_peak: self.output_peak,
            modified: self.modified,
            backend: Some(self.backend),
            output_activity: self.output_activity,
            load: self.load,
            processing: self.processing.map(ProcessingProgress::into_observation),
            replacement_boundary: self.replacement_boundary,
        }
    }
    pub(super) fn into_event(self) -> NetworkEvent {
        NetworkEvent {
            binding: (*self.binding).clone(),
            source_epochs: self.source_epochs,
            output_epochs: self.event_epochs,
            graph_epoch: self.graph_epoch,
            device_epoch: self.device_epoch,
            monotonic_ns: 0,
            kind: NetworkEventKind::Progress {
                observation: self.into_observation(),
            },
        }
    }
}
#[derive(Default)]
struct NetworkEvents {
    progress_ticket: Arc<()>,
}
impl NetworkEvents {
    fn publish_progress(
        &self,
        sender: &SyncSender<Event>,
        sample: impl FnOnce(Arc<()>) -> Event,
    ) -> Result<(), EngineError> {
        if self.progress_pending() {
            return Ok(());
        }
        match sender.try_send(sample(self.progress_ticket.clone())) {
            Ok(()) | Err(mpsc::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::TrySendError::Disconnected(_)) => Err(FAILED),
        }
    }
    fn progress_pending(&self) -> bool {
        // Only the worker creates tickets, and at most one delivery can hold another strong reference.
        Arc::strong_count(&self.progress_ticket) > 1
    }
}
pub(super) struct HttpSource {
    events: NetworkEvents,
    progress_binding: Arc<NetworkSourceBinding>,
    worker: NetworkFlacWorker,
    pub context: Arc<NetworkSourceContext>,
    live: LiveBinding,
    clock: Instant,
    cancel: Arc<AtomicBool>,
    ready: Option<Ready>,
}
impl HttpSource {
    pub fn start(
        context: Arc<NetworkSourceContext>,
        permit: earph_network::FetchPermit,
        live: LiveBinding,
        clock: Instant,
        cancel: Arc<AtomicBool>,
    ) -> Result<Self, (EngineError, Self)> {
        let mut source = Self {
            events: NetworkEvents::default(),
            progress_binding: Arc::new(context.binding.clone()),
            worker: NetworkFlacWorker::new(),
            context,
            live,
            clock,
            cancel,
            ready: None,
        };
        let current = match source.current() {
            Ok(current) => current,
            Err(error) => return Err((error, source)),
        };
        if let Err(error) = source.worker.start(permit, &current) {
            return Err((worker_error(error), source));
        }
        Ok(source)
    }
    fn check_lifetime(&self) -> Result<(), EngineError> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(EngineError::new(
                ErrorCode::OperationCancelled,
                "network source cancelled",
            ));
        }
        if self.clock.elapsed().as_nanos() >= u128::from(self.context.expires_monotonic_ns) {
            return Err(DENIED);
        }
        Ok(())
    }
    fn current(&self) -> Result<earph_network::SourceBinding, EngineError> {
        self.check_lifetime()?;
        let live = self.live.lock().map_err(|_| FAILED)?;
        let current = live
            .as_ref()
            .filter(|current| *current == &self.context.binding)
            .ok_or(DENIED)?;
        binding(current)
    }
    pub fn inspect(&mut self) -> Result<crate::network_decode::Observation, EngineError> {
        // Inspect the original job first so cancellation cannot overwrite a genuine failure.
        let bound = binding(&self.context.binding)?;
        let observation = self
            .worker
            .inspect(&bound)
            .map_err(worker_error)?
            .ok_or(FAILED)?;
        if let Some(error) = outcome_error(observation.outcome) {
            return Err(error);
        }
        self.current()?;
        if let Some(ready) = observation.ready {
            self.ready = Some(ready);
        }
        Ok(observation)
    }
    pub fn check(&mut self) -> Result<(), EngineError> {
        self.inspect().map(|_| ())
    }
    pub(super) fn retire_frame(&mut self, block: PcmBlock) -> Result<(), EngineError> {
        self.worker
            .retire_rendered_frame(block)
            .map_err(worker_error)
    }
    pub fn retire(&mut self) -> Result<(), EngineError> {
        self.worker.retire().map_err(worker_error)
    }
    pub fn cancellation(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }
    pub fn owns_job(&self) -> bool {
        self.worker.ownership() != crate::network_decode::Ownership::Idle
    }
    fn render_poll(&mut self, take_frame: bool) -> Result<RenderPoll, EngineError> {
        let live = match self.live.try_lock() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::WouldBlock) => None,
            Err(std::sync::TryLockError::Poisoned(_)) => return Err(FAILED),
        };
        let authorized = live
            .as_ref()
            .map(|guard| guard.as_ref() == Some(&self.context.binding));
        // Preserve decoder or transport failures even when the owner concurrently revokes authority.
        let take = take_frame && authorized == Some(true) && self.check_lifetime().is_ok();
        let read = self.worker.render_poll(take).map_err(worker_error)?;
        let authority = self.check_lifetime().and(match authorized {
            Some(true) => Ok(true),
            Some(false) => Err(DENIED),
            None => Ok(false),
        });
        read.check_authority(authority)
    }

    pub(super) fn poll(&mut self) -> Result<SourcePoll, EngineError> {
        let read = self.render_poll(true)?;
        if let RenderPoll::Active(Some(frame)) = read {
            let header = BlockHeader {
                epochs: self.context.source_epochs,
                sequence: frame.sequence(),
                frame_position: frame.frame_position(),
                frame_count: frame.frame_count(),
                format: frame.format(),
                time_domain: TimeDomain::HttpMediaFrames,
            };
            return Ok(SourcePoll::Block(PcmBlock::new(
                header,
                frame.into_samples(),
            )?));
        }
        Ok(if matches!(read, RenderPoll::Terminal(Outcome::Complete)) {
            SourcePoll::End
        } else {
            SourcePoll::Pending
        })
    }
}
pub(super) enum SourcePoll {
    Pending,
    Block(PcmBlock),
    End,
}
pub(super) enum Reader {
    Local {
        source: local_decode::LocalReader,
        format: PcmFormat,
        total_frames: u64,
    },
    Http(Box<HttpSource>),
}
impl Reader {
    pub fn format(&self) -> PcmFormat {
        match self {
            Self::Local { format, .. } => *format,
            Self::Http(source) => source.ready.expect("measured network readiness").format,
        }
    }
    pub fn total_frames(&self) -> Option<u64> {
        match self {
            Self::Local { total_frames, .. } => Some(*total_frames),
            Self::Http(source) => source.ready.and_then(|r| r.total_frames),
        }
    }
    pub fn begin_seek(&mut self, position: u64, epochs: Epochs) -> Result<(), EngineError> {
        match self {
            Self::Local { source, .. } => source.begin_seek(position, epochs),
            Self::Http(_) => Err(EngineError::new(
                ErrorCode::CapabilityUnsupported,
                "HTTP source is not seekable",
            )),
        }
    }
    pub fn render_ready(&mut self) -> Result<bool, EngineError> {
        match self {
            Self::Local { .. } => Ok(true),
            Self::Http(source) => Ok(!matches!(source.render_poll(false)?, RenderPoll::Pending)),
        }
    }
    pub fn check(&mut self) -> Result<(), EngineError> {
        match self {
            Self::Local { .. } => Ok(()),
            Self::Http(source) => source.check(),
        }
    }
}
pub(super) struct NetworkPreparation {
    pub settings: Settings,
    pub source: HttpSource,
}
pub(super) fn preparation_failed(
    settings: &Settings,
    context: &NetworkSourceContext,
    error: EngineError,
    events: &SyncSender<Event>,
) -> Result<(), EngineError> {
    emit(
        events,
        Event::Network(
            NetworkEvent {
                binding: context.binding.clone(),
                source_epochs: context.source_epochs,
                output_epochs: settings.snapshot.epochs,
                graph_epoch: settings.snapshot.graph_epoch,
                device_epoch: settings.snapshot.device_epoch,
                monotonic_ns: 0,
                kind: NetworkEventKind::Failed { code: error.code },
            },
            None,
        ),
    )
}
pub(super) fn retire_owned(
    playback: &mut Option<ActiveSource>,
    preparation: &mut Option<NetworkPreparation>,
    closing: &NetworkClosingSource,
) -> Result<NetworkRetirementAck, EngineError> {
    let ack = if let Some(current) = playback
        .as_mut()
        .and_then(ActiveSource::pcm_mut)
        .filter(|p| p.is_network())
    {
        current.retire_network(closing)?
    } else {
        if let Some(preparing) = preparation {
            if preparing.source.context.binding != closing.context.binding {
                return Err(FAILED);
            }
            preparing.source.retire()?;
        }
        NetworkRetirementAck {
            binding: closing.context.binding.clone(),
            source_epochs: closing.context.source_epochs,
            output_epochs: closing.output_epochs,
            graph_epoch: closing.graph_epoch,
            device_epoch: closing.device_epoch,
            observation: None,
        }
    };
    if playback
        .as_ref()
        .and_then(ActiveSource::pcm)
        .is_some_and(|p| p.is_network())
    {
        *playback = None;
    }
    *preparation = None;
    Ok(ack)
}
impl Playback {
    pub(super) fn is_network(&self) -> bool {
        matches!(self.current.file, Reader::Http(_))
    }
    pub(super) fn activate_network_graph(
        &mut self,
        settings: Settings,
        activation: GraphActivationRequest,
        mut pipeline: PreparedPipeline,
        graph_epoch: u64,
        events: &SyncSender<Event>,
    ) -> Result<(), EngineError> {
        self.current.file.check()?;
        if pipeline.stream_render().is_none() {
            return Err(EngineError::new(
                ErrorCode::FidelityPolicyConflict,
                "network graph requires streaming float processing",
            ));
        }
        let previous_output_epochs = self.native_epochs;
        let previous_output_format = self.native_period().header().format;
        self.begin_reposition(settings, None, events, false)?;
        let replacement_boundary = self
            .pipeline
            .as_ref()
            .and_then(|pipeline| pipeline.stream_render())
            .map(|stream| {
                let output = stream.output_positions();
                let discarded = output
                    .generated
                    .checked_sub(output.backend_origin)
                    .ok_or(FAILED)?;
                Ok::<_, EngineError>((discarded != 0).then(|| {
                    Arc::new(NetworkReplacementBoundary {
                        binding: self.network_context().binding.clone(),
                        source_epochs: self.network_context().source_epochs,
                        source_position_frames: self.source_position,
                        previous_output_epochs,
                        output_epochs: self.native_epochs,
                        previous_output_format,
                        discarded_output_frames: discarded,
                    })
                }))
            })
            .transpose()?
            .flatten();
        pipeline.reset(activation.epochs).map_err(render_error)?;
        let source_epochs = self.network_context().source_epochs;
        pipeline
            .stream_render_mut()
            .ok_or(FAILED)?
            .bind_source_epochs(source_epochs)?;
        self.current.file.check()?;
        self.pipeline = Some(pipeline.activate());
        self.installed_graph_epoch = graph_epoch;
        if let Some(boundary) = replacement_boundary {
            self.network_replacement_boundary = Some(boundary);
        }
        self.stream_position = 0;
        self.pending = false;
        self.started = false;
        self.saturation_count = 0;
        self.graph_peak = None;
        self.prequantization_peak = None;
        self.input_peak = None;
        self.output_peak = None;
        self.set_gain()?;
        let observation = self.observe_network(NetworkLifecycle::Ready)?;
        emit(
            events,
            Event::NetworkGraphActivated(NetworkGraphActivationAck {
                request_id: activation.request_id,
                epochs: activation.epochs,
                graph_hash: activation.prepared.preview.graph_hash.clone(),
                activation_frame: self.stream_position,
                observation,
            }),
        )
    }
    fn network_context(&self) -> &NetworkSourceContext {
        &self.http_source().context
    }
    pub(super) fn http_cancel(&self) {
        self.http_source().cancel.store(true, Ordering::Release);
    }
    fn http_source(&self) -> &HttpSource {
        match &self.current.file {
            Reader::Http(source) => source,
            Reader::Local { .. } => unreachable!("network source context"),
        }
    }
    pub(super) fn emit_network(
        &self,
        events: &SyncSender<Event>,
        kind: NetworkEventKind,
    ) -> Result<(), EngineError> {
        let context = self.network_context();
        emit(
            events,
            Event::Network(
                NetworkEvent {
                    binding: context.binding.clone(),
                    source_epochs: context.source_epochs,
                    output_epochs: if matches!(kind, NetworkEventKind::Failed { .. }) {
                        self.native_epochs
                    } else {
                        self.epochs()
                    },
                    graph_epoch: self.installed_graph_epoch,
                    device_epoch: self.settings.snapshot.device_epoch,
                    monotonic_ns: 0,
                    kind,
                },
                None,
            ),
        )
    }
    pub(super) fn observe_network(
        &mut self,
        lifecycle: NetworkLifecycle,
    ) -> Result<NetworkPlaybackObservation, EngineError> {
        let progress = self.refresh_network_counters()?;
        Ok(self.network_observation(progress, lifecycle))
    }
    fn refresh_network_counters(&mut self) -> Result<Counters, EngineError> {
        let progress = self.output.progress()?;
        if let Some(stream) = self.pipeline.as_mut().and_then(|p| p.stream_render_mut()) {
            stream.observe(progress.submitted, restart_cursor(progress)?)?;
        }
        self.last_counters = progress;
        self.last_counter_epochs = self.native_epochs;
        Ok(progress)
    }
    pub(super) fn network_observation(
        &self,
        counters: Counters,
        lifecycle: NetworkLifecycle,
    ) -> NetworkPlaybackObservation {
        self.network_sample(counters, lifecycle).into_observation()
    }
    fn network_sample(&self, counters: Counters, lifecycle: NetworkLifecycle) -> NetworkProgress {
        NetworkProgress {
            binding: self.http_source().progress_binding.clone(),
            event_epochs: self.epochs(),
            source_epochs: self.network_context().source_epochs,
            output_epochs: self.native_epochs,
            graph_epoch: self.installed_graph_epoch,
            device_epoch: self.settings.snapshot.device_epoch,
            lifecycle,
            original_format: self.declared_format,
            format: self.format(),
            output_format: self.native_period().header().format,
            total_frames: self.current.file.total_frames(),
            source_position_frames: self.source_position,
            counters,
            input_peak: self.input_peak,
            output_peak: self.output_peak,
            modified: self.modified || self.backend.preservation == PreservationState::Modified,
            backend: self.backend.clone(),
            output_activity: self.output.activity(),
            load: self.load.report(self.output.underruns(), &counters),
            processing: self.processing_progress(),
            replacement_boundary: self.network_replacement_boundary.clone(),
        }
    }
    pub(super) fn network_paused(&mut self, events: &SyncSender<Event>) -> Result<(), EngineError> {
        let observation = self.observe_network(NetworkLifecycle::Paused)?;
        self.emit_network(events, NetworkEventKind::Paused { observation })
    }
    pub(super) fn network_progress(
        &mut self,
        events: &SyncSender<Event>,
    ) -> Result<(), EngineError> {
        // Keep the native and DSP positions current even when the host still owns a previous sample.
        let counters = self.refresh_network_counters()?;
        let lifecycle = if self.started {
            NetworkLifecycle::Playing
        } else {
            NetworkLifecycle::Ready
        };
        self.http_source()
            .events
            .publish_progress(events, |ticket| {
                Event::NetworkProgress(self.network_sample(counters, lifecycle), ticket)
            })
    }
    pub(super) fn retire_network(
        &mut self,
        closing: &NetworkClosingSource,
    ) -> Result<NetworkRetirementAck, EngineError> {
        if self.network_context().binding != closing.context.binding {
            return Err(FAILED);
        }
        let actual = self.execution_fence();
        let coherent = self.last_counter_epochs == self.native_epochs
            && self.epochs() == self.native_epochs
            && self
                .pipeline
                .as_ref()
                .and_then(|p| p.stream_render())
                .is_none_or(|stream| stream.control_epochs() == self.native_epochs);
        let mut observation = coherent.then(|| {
            self.network_observation(self.network_terminal_counters(), NetworkLifecycle::Retiring)
        });
        // Stop output before waiting for decoder or transport retirement.
        self.output.stop()?;
        if let Reader::Http(source) = &mut self.current.file {
            source.retire()?;
        }
        if let Some(observation) = &mut observation {
            observation.output_activity = self.output.activity();
        }
        Ok(NetworkRetirementAck {
            binding: actual.binding,
            source_epochs: actual.source_epochs,
            output_epochs: actual.output_epochs,
            graph_epoch: actual.graph_epoch,
            device_epoch: actual.device_epoch,
            observation,
        })
    }
    pub(super) fn execution_fence(&self) -> NetworkExecutionFence {
        let context = self.network_context();
        NetworkExecutionFence {
            binding: context.binding.clone(),
            source_epochs: context.source_epochs,
            output_epochs: self.native_epochs,
            graph_epoch: self.installed_graph_epoch,
            device_epoch: self.settings.snapshot.device_epoch,
        }
    }
    pub(super) fn network_terminal_counters(&self) -> Counters {
        let mut counters = self.last_counters;
        if counters.submitted != self.stream_position {
            // Native acceptance survives cancellation even when the next progress read cannot run.
            counters.submitted = self.stream_position;
            counters.consumed = None;
            counters.restart_cursor = None;
            counters.delay = None;
        }
        counters
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use earph_core::{
        control::{Command, CommandEnvelope, ControlLimits, QueryResult, ReceiptStatus},
        ids::{OwnerId, RequestId, SessionId, ZoneId},
        session::Session,
    };

    fn progress_event(frame: u64) -> NetworkEvent {
        use earph_core::audio::{ChannelLayout, PcmRepresentation};
        use earph_core::ids::StagedMediaId;
        let binding = NetworkSourceBinding {
            owner_id: OwnerId::new("owner").unwrap(),
            session_id: SessionId::new("source").unwrap(),
            media_id: StagedMediaId::new("staged-1").unwrap(),
            source_generation: 1,
            grant_generation: 1,
        };
        let epochs = Epochs::default().next_session().unwrap();
        let format =
            PcmFormat::new(48000, ChannelLayout::Stereo, PcmRepresentation::Signed16).unwrap();
        let observation = NetworkPlaybackObservation {
            binding: binding.clone(),
            source_epochs: epochs,
            output_epochs: epochs,
            graph_epoch: 1,
            device_epoch: 1,
            lifecycle: NetworkLifecycle::Playing,
            original_format: SourceFormatFact::unknown(SourceFormatUnknown::NotDeclared),
            format,
            output_format: format,
            total_frames: None,
            source_position_frames: frame,
            audible_source_position_frames: None,
            submitted_frames: frame,
            consumed_frames: None,
            backend_delay_frames: None,
            consumption_basis: "submitted",
            input_peak: None,
            output_peak: None,
            modified: false,
            backend: None,
            output_activity: None,
            load: earph_core::session::PlaybackLoad::unsupported(),
            processing: None,
            replacement_boundary: None,
        };
        observation.validate().unwrap();
        NetworkEvent {
            binding,
            source_epochs: epochs,
            output_epochs: epochs,
            graph_epoch: 1,
            device_epoch: 1,
            monotonic_ns: 0,
            kind: NetworkEventKind::Progress { observation },
        }
    }

    #[test]
    fn held_renderer_observer_leaves_room_for_ordered_lifecycle() {
        let (events, received) = mpsc::sync_channel(2);
        let (done, finished) = mpsc::sync_channel(1);
        let producer = thread::spawn(move || {
            let publisher = NetworkEvents::default();
            for frame in 1..=64 {
                publisher.publish_progress(&events, |ticket| {
                    Event::Network(progress_event(frame), Some(ticket))
                })?;
            }
            let mut terminal = progress_event(64);
            terminal.kind = NetworkEventKind::Failed {
                code: ErrorCode::OperationCancelled,
            };
            emit(&events, Event::Network(terminal, None))?;
            done.send(()).unwrap();
            Ok::<_, EngineError>(())
        });
        let completed = finished.recv_timeout(Duration::from_secs(2));
        let observed: Vec<_> = received.try_iter().collect();
        drop(received);
        let result = producer.join().unwrap();
        assert!(
            completed.is_ok(),
            "held observer blocked the renderer or its cancellation outcome"
        );
        result.unwrap();
        assert!(matches!(&observed[..],[
            Event::Network(NetworkEvent{kind:NetworkEventKind::Progress{observation},..},Some(_)),
            Event::Network(NetworkEvent{kind:NetworkEventKind::Failed{code:ErrorCode::OperationCancelled},..},None)
        ] if observation.submitted_frames==1));
    }

    #[test]
    fn renderer_reports_fresh_progress_after_a_full_lifecycle_queue_drains() {
        let (events, received) = mpsc::sync_channel(1);
        let publisher = NetworkEvents::default();
        let mut started = progress_event(0);
        started.kind = NetworkEventKind::Started {
            activation_frame: 0,
        };
        emit(&events, Event::Network(started, None)).unwrap();
        publisher
            .publish_progress(&events, |ticket| {
                Event::Network(progress_event(1), Some(ticket))
            })
            .unwrap();
        assert!(matches!(
            received.try_recv(),
            Ok(Event::Network(
                NetworkEvent {
                    kind: NetworkEventKind::Started { .. },
                    ..
                },
                None
            ))
        ));
        publisher
            .publish_progress(&events, |ticket| {
                Event::Network(progress_event(2), Some(ticket))
            })
            .unwrap();
        assert!(
            matches!(received.try_recv(),Ok(Event::Network(NetworkEvent{kind:NetworkEventKind::Progress{observation},..},Some(_))) if observation.submitted_frames==2)
        );
        drop(received);
        assert_eq!(
            publisher.publish_progress(&events, |ticket| Event::Network(
                progress_event(3),
                Some(ticket)
            )),
            Err(FAILED)
        );
    }

    #[test]
    fn cancelled_unstarted_source_releases_context_without_a_retirement_request() {
        let mut session = Session::new_owner(
            ZoneId::new("main").unwrap(),
            OwnerId::new("idle-source-owner").unwrap(),
            ControlLimits::default(),
        );
        let command = |session: &Session, id: &str, payload: Command| CommandEnvelope {
            schema_version: 1,
            request_id: RequestId::new(id).unwrap(),
            zone_id: ZoneId::new("main").unwrap(),
            owner_id: session.snapshot().owner_id,
            session_id: None,
            expected_revision: Some(session.snapshot().revision),
            payload,
        };
        let staged = command(
            &session,
            "stage-idle-source",
            Command::SourceStageUri {
                uri: "http://unused.test/never-opened.flac".into(),
                metadata: String::new(),
            },
        );
        assert_eq!(session.submit(staged).status, ReceiptStatus::Applied);
        let query = command(&session, "get-idle-source", Command::SourcesGet {});
        let Some(QueryResult::Sources(staging)) = session.submit(query).result else {
            panic!("missing real staged descriptor")
        };
        let descriptor = session
            .staged_uri_descriptor(&staging.staged.unwrap().media_id, staging.generation)
            .unwrap();
        let source_epochs = Epochs::default().next_session().unwrap();
        let binding_record = NetworkSourceBinding {
            owner_id: session.snapshot().owner_id.clone().unwrap(),
            session_id: SessionId::new("idle-source-session").unwrap(),
            media_id: descriptor.media_id().clone(),
            source_generation: 1,
            grant_generation: 1,
        };
        let grants = Arc::new(NetworkGrantDocument {
            origins: vec![NetworkOriginGrant {
                origin: "http://unused.test".into(),
                pins: vec!["192.168.1.2".parse().unwrap()],
                roots_der: vec![],
            }],
        });
        let context = Arc::new(NetworkSourceContext {
            binding: binding_record,
            source_epochs,
            descriptor,
            grants: grants.clone(),
            expires_monotonic_ns: 60_000_000_000,
        });
        let bound = binding(&context.binding).unwrap();
        let origin = earph_network::OriginGrant::from_document(
            grants,
            0,
            context.binding.owner_id.clone(),
            1,
            Instant::now() + Duration::from_secs(60),
        )
        .unwrap();
        let permit = earph_network::FetchPermit::new(
            earph_network::CheckedUrl::new(context.descriptor.uri()).unwrap(),
            bound.clone(),
            &bound,
            vec![origin],
            Instant::now(),
        )
        .unwrap();
        let weak = Arc::downgrade(&context);
        let mut snapshot = session.snapshot();
        snapshot.session_id = Some(context.binding.session_id.clone());
        snapshot.source = Some(SourceKind::HttpFlac);
        snapshot.epochs = source_epochs;
        let mut worker = Worker::spawn();
        worker
            .send(Action::StartNetwork {
                settings: Settings {
                    pcm_processing: false,
                    snapshot,
                    playing: true,
                },
                context,
                permit,
                live: Arc::new(Mutex::new(None)),
                clock: Instant::now(),
                cancel: Arc::new(AtomicBool::new(true)),
            })
            .unwrap();
        let event = worker.events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(
            event,
            Event::Network(
                NetworkEvent {
                    kind: NetworkEventKind::Failed {
                        code: ErrorCode::OperationCancelled
                    },
                    ..
                },
                None
            )
        ));
        let deadline = Instant::now() + Duration::from_secs(1);
        while weak.upgrade().is_some() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        assert!(
            weak.upgrade().is_none(),
            "an Idle failed start must not retain unreachable authority while waiting for a nonexistent retirement"
        );
    }
}
