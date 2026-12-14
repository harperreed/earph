// ABOUTME: Admits the Sendspin player session and reduces its fenced source events.
// ABOUTME: Lets the server move transport inside the user's session and nothing else.
use super::*;
use crate::{
    sendspin_control::{
        ActiveConnection, SendspinConnection, SendspinSnapshot, SendspinUpstream,
        SendspinUpstreamCommand, SendspinUpstreamRequest, UPSTREAM_QUEUE,
    },
    sendspin_source::{SendspinSourceEvent, SendspinSourceObservation, SendspinTransportPhase},
};

const BUSY: EngineError = EngineError::new(
    ErrorCode::SourceBusy,
    "wait for the earlier Sendspin connection to disconnect",
);

fn supports_graph(
    graph: &crate::graph::GraphDocument,
    processing: crate::graph::GraphProcessingRequest,
) -> bool {
    matches!(
        processing,
        crate::graph::GraphProcessingRequest::Float64 { .. }
    ) && graph
        .nodes
        .iter()
        .all(|node| !matches!(node.kind, crate::graph::NodeKind::Src { .. }))
}

impl Session {
    /// Records that this owner was launched with a Sendspin server configuration.
    pub fn enable_sendspin(&mut self) {
        self.sendspin.configured = true;
    }
    /// Records that the Host latched an uncertain credential outcome.
    /// This is a diagnostic fact, so it changes no revision.
    pub fn require_sendspin_credential_recovery(&mut self) {
        self.sendspin.credential_recovery_required = true;
    }
    pub fn sendspin_snapshot(&self) -> SendspinSnapshot {
        self.sendspin.snapshot()
    }
    /// Returns the input of the saved filter that must be installed before this player can unmute.
    pub fn sendspin_filter_format(&self) -> Result<Option<PcmFormat>, EngineError> {
        let Some(intent) = &self.graph.configured else {
            return Ok(None);
        };
        if let Some(reference) = &self.state.configured_profile
            && let Some(target) = self
                .profile_record(reference)?
                .profile
                .output
                .exact_pcm_target
        {
            return Ok(Some(target));
        }
        let precision = match intent.processing {
            crate::graph::GraphProcessingRequest::Float64 {
                output_representation,
                ..
            } => output_representation.unwrap_or(PcmRepresentation::Signed16),
            _ => {
                return Err(EngineError::new(
                    ErrorCode::FormatUnsupported,
                    "Sendspin filter requires floating-point processing",
                ));
            }
        };
        let port = intent
            .graph
            .nodes
            .iter()
            .find(|node| node.id == intent.graph.output)
            .ok_or(EngineError::new(
                ErrorCode::FormatUnsupported,
                "Sendspin filter has no output port",
            ))?
            .format;
        PcmFormat::new(port.sample_rate_hz, port.channels, precision).map(Some)
    }
    /// Returns the connection that the current session owns.
    pub fn sendspin_connection(&self) -> Option<SendspinConnection> {
        self.sendspin
            .connection
            .as_ref()
            .filter(|connection| connection.open)
            .map(|connection| connection.fence)
    }
    pub(super) fn displaying_sendspin(&self) -> Option<&crate::sendspin_control::ActiveConnection> {
        self.sendspin.connection.as_ref().filter(|c| {
            c.open
                && self.state.source == Some(SourceKind::Sendspin)
                && c.observation.is_some_and(|o| {
                    matches!(
                        o.phase,
                        SendspinTransportPhase::Streaming | SendspinTransportPhase::AwaitingStream
                    )
                })
        })
    }
    pub fn sendspin_cover(&self) -> Option<std::sync::Arc<crate::queue::TrackCover>> {
        self.displaying_sendspin()?.cover.clone()
    }
    /// Publishes the current screen only for the connection that supplied it.
    pub fn observe_sendspin_display(
        &mut self,
        fence: SendspinConnection,
        track: Option<crate::sendspin_control::SendspinNowPlaying>,
        cover: Option<std::sync::Arc<crate::queue::TrackCover>>,
    ) {
        let Some(c) = self
            .sendspin
            .connection
            .as_mut()
            .filter(|c| c.open && c.fence == fence)
        else {
            return;
        };
        let track_retired = c.track.as_ref().is_some_and(|old| {
            track.as_ref().is_none_or(|next| {
                old.title != next.title || old.artist != next.artist || old.album != next.album
            })
        });
        let same_cover = match (&c.cover, &cover) {
            (Some(old), Some(next)) => Arc::ptr_eq(old, next),
            (None, None) => true,
            _ => false,
        };
        let cover_retired = c.cover.is_some() && !same_cover;
        c.track = track;
        if !same_cover {
            c.cover = cover.and_then(|image| {
                c.cover_generation = c.cover_generation.checked_add(1)?;
                Some(image)
            });
        }
        if track_retired || cover_retired {
            self.retire_display_reads(track_retired, cover_retired);
        }
    }

    /// Keep each request ID for collision checks and drop only reads carrying retired media.
    fn retire_display_reads(&mut self, track: bool, cover: bool) {
        for record in &mut self.receipts {
            let retired = match &record.1.result {
                Some(QueryResult::State(state)) => {
                    track && state.sendspin_now_playing.is_some()
                        || cover && state.sendspin_cover_id.is_some()
                }
                Some(QueryResult::SendspinCover(_)) => cover,
                _ => false,
            };
            if retired {
                let receipt = &mut Arc::make_mut(record).1;
                receipt.result = None;
                receipt.status = ReceiptStatus::Rejected;
                receipt.error = Some(EngineError::new(
                    ErrorCode::StaleRevision,
                    "refresh the current track display",
                ));
            }
        }
    }
    fn clear_sendspin_display(&mut self) {
        if let Some(fence) = self.sendspin_connection() {
            self.observe_sendspin_display(fence, None, None);
        }
    }
    /// Returns the generation of a released connection that the Host must still retire.
    pub fn retiring_sendspin_connection(&self) -> Option<u64> {
        self.sendspin
            .connection
            .as_ref()
            .filter(|connection| !connection.open)
            .map(|connection| connection.fence.generation)
    }
    pub(super) fn sendspin_prepared(&self) -> bool {
        self.sendspin
            .connection
            .as_ref()
            .is_some_and(|connection| connection.open && connection.prepared)
    }
    /// This source cannot hold a stream. Pause stays a safety control and ends the session.
    pub(super) fn validate_sendspin_control(&self, command: &Command) -> Result<(), EngineError> {
        match command {
            Command::Resume | Command::Seek { .. } | Command::SeekDsd { .. } => {
                Err(EngineError::new(
                    ErrorCode::CapabilityUnsupported,
                    "sessions.resume and sessions.seek act on local playback; send sources.sendspin.command to the Sendspin server",
                ))
            }
            Command::GraphValidate { graph, processing }
            | Command::GraphPrepare { graph, processing } => {
                if !supports_graph(graph, *processing) {
                    return Err(EngineError::new(
                        ErrorCode::FidelityPolicyConflict,
                        "Sendspin requires a same-rate floating-point PCM graph",
                    ));
                }
                Ok(())
            }
            Command::GraphCommit { .. }
            | Command::ProfilesPrepare { .. }
            | Command::ProfilesApply { .. } => Ok(()),
            command if command.prepares_graph() || command.activates_graph() => {
                Err(EngineError::new(
                    ErrorCode::FidelityPolicyConflict,
                    "Sendspin cannot apply this graph operation",
                ))
            }
            _ => Ok(()),
        }
    }
    pub(super) fn apply_sendspin_start(
        &mut self,
        command: &CommandEnvelope,
        device_id: &DeviceId,
        takeover: bool,
        drift_correction: bool,
        controller: bool,
        listener_keep_muted: Option<bool>,
    ) -> Result<ReceiptStatus, EngineError> {
        if !self.sendspin.configured
            || !self.local_playback_enabled
            || self.state.shutdown_requested
        {
            return Err(EngineError::new(
                ErrorCode::CapabilityUnsupported,
                "this owner has no Sendspin server configuration",
            ));
        }
        Self::validate_software_zero(&self.state)?;
        let output = self.state.output.as_ref().ok_or(EngineError::new(
            ErrorCode::SafetyPolicyBlocked,
            "select and approve an output before starting Sendspin",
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
        // Drift correction drops and repeats frames, which a strict policy forbids.
        if drift_correction && output.fidelity == FidelityPolicy::StrictPreservation {
            return Err(EngineError::new(
                ErrorCode::FidelityPolicyConflict,
                "strict preservation cannot correct Sendspin drift, which drops and repeats frames",
            ));
        }
        // One server serves this source, and a retiring connection still owns its workers.
        if self.sendspin.connection.is_some() {
            return Err(BUSY);
        }
        if self.artifact_worker_busy() {
            return Err(EngineError::new(
                ErrorCode::SourceBusy,
                "profile save owns the preparation slot",
            ));
        }
        if self.state.session_id.is_some() && !takeover {
            return Err(EngineError::new(
                ErrorCode::SourceBusy,
                "explicit takeover required",
            ));
        }
        if self
            .graph
            .configured
            .as_ref()
            .is_some_and(|intent| !supports_graph(&intent.graph, intent.processing))
        {
            return Err(EngineError::new(
                ErrorCode::FidelityPolicyConflict,
                "Sendspin requires compatible same-rate processing",
            ));
        }
        let outgoing_renderer = self
            .network
            .active
            .as_ref()
            .is_some_and(|source| self.renderer_owns_active_source(&source.binding));
        if (self.state.source.is_some() && self.graph.configured.is_some())
            || (self.graph.active.is_some()
                && !outgoing_renderer
                && self.state.source != Some(SourceKind::Sendspin))
        {
            return Err(EngineError::new(
                ErrorCode::FidelityPolicyConflict,
                "stop the current source before joining Sendspin with this filter",
            ));
        }
        let session_id = command.session_id.clone().ok_or(STALE)?;
        let generation = increment(self.sendspin.generation)?;
        let mut next = self.state.clone();
        next.revision = increment(next.revision)?;
        next.event_sequence = self.next_session_event_sequence(false)?;
        next.epochs = next.epochs.next_session()?;
        // A takeover retires an outgoing network source under the epochs that it played in.
        self.close_network_at(self.state.epochs, None)?;
        self.graph.active = None;
        next.session_id = Some(session_id.clone());
        next.source = Some(SourceKind::Sendspin);
        next.output_id = Some(device_id.clone());
        next.seekable = false;
        next.transport = TransportState::Preparing;
        next.muted = true;
        next.listener_muted |= listener_keep_muted == Some(true);
        next.audible_position_frames = None;
        next.decoded_position_frames = 0;
        next.error = None;
        next.active_entry_id = None;
        next.reserved_next_entry_id = None;
        next.observation = Default::default();
        self.state = next;
        self.sendspin.generation = generation;
        self.sendspin.error = None;
        self.sendspin.connection = Some(ActiveConnection {
            track: None,
            cover: None,
            cover_generation: 0,
            fence: SendspinConnection {
                generation,
                epochs: self.state.epochs,
                drift_correction,
                controller,
            },
            session_id,
            open: true,
            prepared: false,
            unmute_on_prepare: listener_keep_muted == Some(false)
                && !self.state.listener_muted
                && !self.state.software_gain_zero,
            observation: None,
            upstream: Default::default(),
        });
        self.local_boundary = None;
        self.local_admission = None;
        self.cancel_profile_work();
        self.invalidate_graph_work(EngineError::new(
            ErrorCode::OperationCancelled,
            "graph work superseded",
        ));
        self.finish_pending(
            ReceiptStatus::Cancelled,
            Some(EngineError::new(
                ErrorCode::OperationCancelled,
                "operation superseded",
            )),
            None,
        );
        self.state.operation = Some(command.request_id.clone());
        self.playback_intent = PlaybackIntent::Playing;
        self.log(Some(command.request_id.clone()));
        Ok(ReceiptStatus::Accepted)
    }
    /// Admits one transport command for the server that owns the queue of the Sendspin session.
    /// It changes no transport state and never touches the local queue: the server answers with its stream.
    /// Only a Sendspin session sends upstream, and only a command that the server's latest state offers.
    pub(super) fn apply_sendspin_command(
        &mut self,
        command: &CommandEnvelope,
        upstream: SendspinUpstreamCommand,
        position_ms: Option<u64>,
    ) -> Result<ReceiptStatus, EngineError> {
        const UNSUPPORTED: ErrorCode = ErrorCode::CapabilityUnsupported;
        let connection = self
            .sendspin
            .connection
            .as_ref()
            .filter(|connection| connection.open)
            .filter(|_| self.state.source == Some(SourceKind::Sendspin))
            .ok_or(EngineError::new(
                UNSUPPORTED,
                "no Sendspin session is active; an upstream command reaches only its server",
            ))?;
        if !connection.fence.controller {
            return Err(EngineError::new(
                UNSUPPORTED,
                "this Sendspin session declared no controller role; start it with controller: true",
            ));
        }
        if (upstream == SendspinUpstreamCommand::Seek) != position_ms.is_some() {
            return Err(EngineError::new(
                ErrorCode::AssetInvalid,
                "a seek needs position_ms, and no other upstream command takes it",
            ));
        }
        let offer = connection
            .observation
            .map(|observation| observation.upstream)
            .unwrap_or_default();
        if !offer.commands.contains(upstream) {
            return Err(EngineError::new(
                UNSUPPORTED,
                "the Sendspin server does not offer this command now",
            ));
        }
        if position_ms > offer.seek_max_ms {
            return Err(EngineError::new(
                UNSUPPORTED,
                "the position lies beyond the seek range that the Sendspin server offers",
            ));
        }
        if connection.upstream.len() >= UPSTREAM_QUEUE {
            return Err(EngineError::new(
                ErrorCode::SourceBusy,
                "earlier upstream commands still wait for the Sendspin connection",
            ));
        }
        let revision = increment(self.state.revision)?;
        let event_sequence = self.next_session_event_sequence(false)?;
        let request = SendspinUpstreamRequest {
            command: upstream,
            position_ms,
        };
        if let Some(connection) = &mut self.sendspin.connection {
            connection.upstream.push_back(request);
        }
        self.state.revision = revision;
        self.state.event_sequence = event_sequence;
        self.log(Some(command.request_id.clone()));
        Ok(ReceiptStatus::Applied)
    }
    /// Hands the Host runtime the next admitted upstream command of the connection that the session owns.
    pub fn take_sendspin_upstream(&mut self, generation: u64) -> Option<SendspinUpstreamRequest> {
        self.sendspin
            .connection
            .as_mut()
            .filter(|connection| connection.open && connection.fence.generation == generation)?
            .upstream
            .pop_front()
    }
    /// Ends session ownership after a stop, a pause, or an owner shutdown.
    /// The Host retires the workers.
    pub(super) fn release_sendspin(&mut self) {
        self.clear_sendspin_display();
        let Some(connection) = self
            .sendspin
            .connection
            .as_mut()
            .filter(|connection| connection.open)
        else {
            return;
        };
        connection.open = false;
        self.graph.active = None;
        // A command that has not left never reaches the server of an ended session.
        connection.upstream.clear();
        if let Some(observation) = &mut connection.observation {
            // Core refuses the worker's closed observation once this session ends,
            // so Core drops the anchor here as the worker does when it closes.
            observation.phase = SendspinTransportPhase::Closed;
            observation.meter = None;
            observation.upstream = SendspinUpstream {
                controller: connection.fence.controller,
                ..Default::default()
            };
            observation.timing.anchored = false;
            observation.timing.start_error_us = None;
            observation.timing.correction = crate::sendspin_source::SendspinTimingCorrection::None;
            self.state.observation = (*observation).into();
        }
        // A shutdown keeps other sessions. This source loses its connection now.
        if self.state.source == Some(SourceKind::Sendspin) {
            self.state.transport = TransportState::Idle;
            self.state.session_id = None;
            self.state.source = None;
            self.state.seekable = false;
        }
    }
    /// Applies one event from the playback worker's Sendspin source.
    /// The generation and epochs must name the connection that the current session owns.
    pub fn advance_sendspin(
        &mut self,
        generation: u64,
        event: SendspinSourceEvent,
        now_ns: u64,
    ) -> Result<(), EngineError> {
        self.advance_sendspin_for_output(generation, event, now_ns)
            .map(drop)
    }
    /// Returns true when first preparation authorizes audible worker settings.
    pub fn advance_sendspin_for_output(
        &mut self,
        generation: u64,
        event: SendspinSourceEvent,
        now_ns: u64,
    ) -> Result<bool, EngineError> {
        let (fence, was_prepared, unmute_on_prepare) = self
            .sendspin
            .connection
            .as_ref()
            .filter(|connection| connection.open)
            .map(|connection| {
                (
                    connection.fence,
                    connection.prepared,
                    connection.unmute_on_prepare,
                )
            })
            .ok_or(STALE)?;
        if fence.generation != generation
            || fence.epochs != event.epochs
            || self.state.source != Some(SourceKind::Sendspin)
            || self.state.epochs.session != event.epochs.session
            || now_ns < self.state.monotonic_ns
        {
            return Err(STALE);
        }
        let mut observation = event.observation;
        observation.upstream.controller = fence.controller;
        let mut next = self.state.clone();
        next.monotonic_ns = now_ns;
        next.observation = observation.into();
        if observation.phase != SendspinTransportPhase::Closed {
            // The source refused a control and still runs.
            if event.error.is_some() {
                return Ok(false);
            }
            let available = matches!(
                observation.phase,
                SendspinTransportPhase::AwaitingStream | SendspinTransportPhase::Streaming
            );
            let prepared = was_prepared || available;
            let unmute = available
                && !was_prepared
                && unmute_on_prepare
                && observation.reconnects == 0
                && !next.listener_muted
                && !next.software_gain_zero
                && self.validate_graph_unmute(&next).is_ok()
                && Self::validate_local_unmute(&next).is_ok();
            if unmute {
                next.muted = false;
            }
            if observation.phase == SendspinTransportPhase::Reconnecting
                && self.graph.active.is_some()
            {
                self.graph.active = None;
                next.muted = true;
            }
            next.transport = match observation.phase {
                SendspinTransportPhase::Streaming => TransportState::Playing,
                _ if prepared => TransportState::Buffering,
                _ => TransportState::Preparing,
            };
            // A controller that follows revisions must see a changed offer.
            let changed = next.transport != self.state.transport
                || prepared != was_prepared
                || self.sendspin_offer_changes(&observation);
            if changed {
                next.revision = increment(next.revision)?;
                next.event_sequence = self.next_session_event_sequence(false)?;
            }
            self.state = next;
            self.adopt_sendspin(observation, true, prepared);
            if (prepared || observation.phase == SendspinTransportPhase::Reconnecting)
                && let Some(connection) = self.sendspin.connection.as_mut()
            {
                connection.unmute_on_prepare = false;
            }
            if prepared && !was_prepared {
                self.finish_pending(ReceiptStatus::Applied, None, None);
            }
            if changed {
                self.log(None);
            }
            return Ok(unmute);
        }
        // A terminal event must settle even when a counter is exhausted.
        next.revision = next.revision.saturating_add(1);
        next.event_sequence = next.event_sequence.saturating_add(1);
        next.epochs.stream = next.epochs.stream.saturating_add(1);
        next.muted = true;
        next.session_id = None;
        next.source = None;
        next.seekable = false;
        let (status, error) = match event.error {
            Some(code) => {
                next.transport = TransportState::Failed;
                next.error = Some(code);
                if code == ErrorCode::OutputFault {
                    next.output_consented = false;
                    next.volume_policy.disarm();
                }
                (
                    ReceiptStatus::Failed,
                    EngineError::new(
                        code,
                        "Sendspin source failed; explicit recovery is required",
                    ),
                )
            }
            None => {
                next.transport = TransportState::Idle;
                (
                    ReceiptStatus::Cancelled,
                    EngineError::new(ErrorCode::OperationCancelled, "Sendspin source closed"),
                )
            }
        };
        self.state = next;
        self.graph.active = None;
        self.invalidate_graph_work(error);
        self.sendspin.error = event.error.map(|code| (fence.epochs.session, code));
        self.adopt_sendspin(observation, false, was_prepared);
        self.finish_pending(status, Some(error), None);
        self.log(None);
        Ok(false)
    }
    fn adopt_sendspin(
        &mut self,
        observation: SendspinSourceObservation,
        open: bool,
        prepared: bool,
    ) {
        if !matches!(
            observation.phase,
            SendspinTransportPhase::AwaitingStream | SendspinTransportPhase::Streaming
        ) {
            self.clear_sendspin_display();
        }
        if let Some(connection) = &mut self.sendspin.connection {
            // A connection that takes nothing sends nothing. A lost one reports no offer,
            // so a waiting command never reaches a later connection.
            if observation.upstream.commands == Default::default() {
                connection.upstream.clear();
            }
            connection.record(observation);
            connection.open = open;
            connection.prepared = prepared;
        }
    }
    /// Fence actions against changes in both available commands and reported queue modes.
    fn sendspin_offer_changes(&self, observation: &SendspinSourceObservation) -> bool {
        let offer = |upstream: SendspinUpstream| {
            (
                upstream.commands,
                upstream.seek_max_ms,
                upstream.shuffle,
                upstream.repeat,
            )
        };
        let adopted = self.sendspin.connection.as_ref();
        let adopted = adopted.and_then(|connection| connection.observation);
        offer(adopted.map(|adopted| adopted.upstream).unwrap_or_default())
            != offer(observation.upstream)
    }
    /// Adopts frame progress without a revision. A changed offer raises one. Phase changes arrive only as events.
    pub fn observe_sendspin(
        &mut self,
        generation: u64,
        mut observation: SendspinSourceObservation,
    ) -> Result<(), EngineError> {
        let connection = self
            .sendspin
            .connection
            .as_mut()
            .filter(|connection| connection.open && connection.fence.generation == generation)
            .ok_or(STALE)?;
        if connection.observation.map(|current| current.phase) != Some(observation.phase) {
            return Err(STALE);
        }
        observation.upstream.controller = connection.fence.controller;
        // Frame progress raises nothing. A changed offer does, as a transport change does.
        let marks = if self.sendspin_offer_changes(&observation) {
            let revision = increment(self.state.revision)?;
            Some((revision, self.next_session_event_sequence(false)?))
        } else {
            None
        };
        if let Some(connection) = &mut self.sendspin.connection {
            connection.record(observation);
        }
        self.state.observation = observation.into();
        if let Some((revision, event_sequence)) = marks {
            self.state.revision = revision;
            self.state.event_sequence = event_sequence;
            self.log(None);
        }
        Ok(())
    }
    /// The Host calls this after it joined the Network worker and the credential supervisor.
    pub fn complete_sendspin_retirement(
        &mut self,
        generation: u64,
        now_ns: u64,
    ) -> Result<(), EngineError> {
        if self.retiring_sendspin_connection() != Some(generation)
            || now_ns < self.state.monotonic_ns
        {
            return Err(STALE);
        }
        self.sendspin.connection = None;
        self.state.monotonic_ns = now_ns;
        self.state.revision = self.state.revision.saturating_add(1);
        self.state.event_sequence = self.state.event_sequence.saturating_add(1);
        self.log(None);
        Ok(())
    }
}
