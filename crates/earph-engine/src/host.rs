// ABOUTME: Reconciles worker observations through the authoritative session reducer.
// ABOUTME: Commits operational state before publishing queue changes or worker controls.
mod stop_handoff;

use crate::{
    directory,
    graph::{GraphCancellation, GraphService, PreparedPipeline},
    ipc, runtime,
    worker::{
        Action, DsdRetirementFailure, EntryChange, Event, Settings, SourceTerminalToken,
        StopRequest, Worker,
    },
};
use earph_core::{
    EngineError, ErrorCode,
    control::{Command, CommandEnvelope, ReceiptStatus, SourceKind},
    graph_control::{GraphActivationAck, GraphServiceObservation},
    ids::{Epochs, RequestId},
    renderer::{RendererAction, RendererGraphBinding},
    session::{EngineEvent, EngineEventKind, Session},
};
use std::{
    os::unix::net::UnixListener,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{RecvTimeoutError, TryRecvError},
    },
    time::{Duration, Instant},
};

const IO: EngineError = EngineError::new(
    ErrorCode::InternalFault,
    "cannot persist local playback state",
);
pub(crate) fn serve(
    mut session: Session,
    listener: UnixListener,
    (directory, token): (&std::path::Path, &str),
    device_helper: Option<crate::DeviceDiscoveryHelper>,
    mut renderer: Option<crate::renderer::RendererRuntime>,
    mut sendspin: Option<crate::sendspin_runtime::SendspinRuntime>,
    dsd_retirement: &mut DsdRetirementEvidence,
) -> Result<(), EngineError> {
    let server = ipc::Server::spawn(listener)?;
    let mut graphs = GraphJobs::spawn(directory.to_path_buf())?;
    let mut artifacts = crate::profiles::ArtifactJobs::spawn(directory.to_path_buf());
    let mut devices = crate::devices::DeviceJobs::spawn(device_helper, directory.to_path_buf())?;
    // Worker pipelines must retire before the preparation service shuts down.
    let mut worker = Worker::spawn();
    let mut terminal_acknowledgement = None;
    let mut retirement_acknowledgement = None;
    let clock = Instant::now();
    let live_binding = Arc::new(std::sync::Mutex::new(None));
    let mut network_retirement = None;
    let mut stop_handoffs = stop_handoff::StopHandoffs::default();
    loop {
        session.expire_network_authority(monotonic(&clock))?;
        if let Some(renderer) = renderer.as_mut() {
            renderer.poll(&mut session, monotonic(&clock))?;
        }
        if let Some(sendspin) = sendspin.as_mut() {
            sendspin.poll(&mut session, &mut worker, monotonic(&clock));
        }
        synchronize_network(
            &session,
            &mut worker,
            &live_binding,
            &mut network_retirement,
        )?;
        worker.reclaim_settings();
        loop {
            match worker.events.try_recv() {
                Ok(Event::DsdRetirementFailed(failure)) => {
                    if dsd_retirement.adopt(failure) {
                        retirement_acknowledgement = dsd_retirement
                            .failure
                            .as_ref()
                            .map(|failure| failure.token.clone());
                    }
                }
                Ok(Event::NetworkGraphFailed {
                    request_id,
                    error,
                    actual,
                }) => {
                    let _ = session.fail_network_graph_activation(&request_id, error, actual);
                }
                Ok(Event::Network(mut event, progress_ticket)) => {
                    drop(progress_ticket);
                    event.monotonic_ns = monotonic(&clock);
                    let _ = session.advance_network(event);
                }
                Ok(Event::Sendspin(event)) => {
                    if let Some(sendspin) = sendspin.as_mut()
                        && sendspin.route(&mut session, event, monotonic(&clock))
                        && let Err(error) = worker.send(Action::Settings(Settings {
                            pcm_processing: false,
                            snapshot: session.snapshot(),
                            playing: true,
                        }))
                    {
                        worker.cancel_active();
                        advance(
                            &mut session,
                            EngineEventKind::LocalFailed { code: error.code },
                            None,
                            &clock,
                        );
                    }
                }
                Ok(Event::NetworkRetired(ack)) => {
                    if session
                        .complete_network_retirement(ack, monotonic(&clock))
                        .is_ok()
                    {
                        network_retirement = None;
                    }
                }
                Ok(Event::SendspinGraphFinished {
                    activation, result, ..
                }) => {
                    if !session.graph_activation().is_some_and(|a| {
                        a.request_id == activation.request_id && a.epochs == activation.epochs
                    }) {
                        continue;
                    }
                    let installed = match result {
                        Ok(installed) => installed,
                        Err(error) => {
                            session.fail_graph_activation(&activation.request_id, error);
                            worker.cancel_active();
                            continue;
                        }
                    };
                    if let Err(error) = session.complete_sendspin_graph_activation(
                        installed.acknowledge(activation),
                        monotonic(&clock),
                        |staged| {
                            let bytes = serde_json::to_vec(&staged.checkpoint()).map_err(|_| IO)?;
                            runtime::write_checkpoint(
                                directory,
                                &format!("{token}-graph-{}", staged.snapshot().revision),
                                &bytes,
                            )
                        },
                    ) {
                        worker.cancel_active();
                        return Err(error);
                    }
                }
                Ok(Event::NetworkGraphActivated(ack)) => {
                    if let Err(error) = reconcile_network_graph_activation(
                        &mut session,
                        ack,
                        monotonic(&clock),
                        |staged| {
                            let bytes = serde_json::to_vec(&staged.checkpoint()).map_err(|_| IO)?;
                            runtime::write_checkpoint(
                                directory,
                                &format!("{token}-graph-{}", staged.snapshot().revision),
                                &bytes,
                            )
                        },
                    ) {
                        worker.cancel_active();
                        return Err(error);
                    }
                }
                Ok(Event::GraphActivated(acknowledgement)) => {
                    if let Err(error) = reconcile_graph_activation(
                        &mut session,
                        acknowledgement,
                        monotonic(&clock),
                        |staged| {
                            let bytes = serde_json::to_vec(&staged.checkpoint()).map_err(|_| IO)?;
                            runtime::write_checkpoint(
                                directory,
                                &format!("{token}-graph-{}", staged.snapshot().revision),
                                &bytes,
                            )
                        },
                    ) {
                        worker.cancel_active();
                        return Err(error);
                    }
                }
                Ok(Event::GraphFailed {
                    epochs,
                    request_id,
                    error,
                }) => {
                    if session
                        .graph_activation()
                        .is_some_and(|a| a.request_id == request_id && a.epochs == epochs)
                    {
                        session.fail_graph_activation(&request_id, error);
                        worker.cancel_active();
                    }
                }
                Ok(event) => {
                    let closed = matches!(event, Event::Reconfiguring { .. })
                        .then(|| session.snapshot().epochs);
                    if let Ok(Some(token)) = observation(&mut session, event, &clock) {
                        terminal_acknowledgement = Some(token);
                    }
                    // The worker reopens the output only in the stream epoch that the session
                    // gave the change. A stale close event leaves that to the newer control.
                    if closed.is_some_and(|before| before != session.snapshot().epochs)
                        && let Err(error) = worker.send(Action::Settings(Settings {
                            pcm_processing: session.has_pcm_processing(),
                            snapshot: session.snapshot(),
                            playing: session.wants_playback(),
                        }))
                    {
                        worker.cancel_active();
                        advance(
                            &mut session,
                            EngineEventKind::LocalFailed { code: error.code },
                            None,
                            &clock,
                        );
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if session.snapshot().session_id.is_some() {
                        advance(
                            &mut session,
                            EngineEventKind::LocalFailed {
                                code: ErrorCode::OutputFault,
                            },
                            None,
                            &clock,
                        );
                    }
                    break;
                }
            }
        }
        if let Some(token) = terminal_acknowledgement.as_ref()
            && worker
                .send(Action::AcknowledgeSourceTerminal(token.clone()))
                .is_ok()
        {
            terminal_acknowledgement = None;
        }
        if let Some(token) = retirement_acknowledgement.as_ref()
            && worker
                .send(Action::AcknowledgeDsdRetirement(token.clone()))
                .is_ok()
        {
            retirement_acknowledgement = None;
        }
        dsd_retirement.poll_stderr();
        stop_handoffs.refresh(&session);
        devices.poll(&mut session, monotonic(&clock));
        if session.shutdown_requested() && session.closing_network_source().is_none() {
            devices.cancel();
            artifacts.cancel(&mut session);
            artifacts.poll(&mut session, monotonic(&clock), directory, token)?;
            let resources = graphs.service.resources();
            if session.pending_local_stop_request().is_none()
                && devices.is_idle()
                && artifacts.is_idle()
                && resources.resident_bytes == 0
                && resources.pending_retirements == 0
                && !resources.preparing_or_candidate
                && renderer
                    .as_ref()
                    .is_none_or(|renderer| renderer.is_idle(&session))
                // An overdue retirement finishes when the runtime drops and joins its workers.
                && sendspin
                    .as_ref()
                    .is_none_or(|sendspin| sendspin.is_idle() || sendspin.retirement_overdue())
            {
                stop_handoffs.finish(&server.requests);
                return Ok(());
            }
        }
        let progress = worker.progress.take();
        if let Some((epochs, observation)) = progress {
            advance(
                &mut session,
                EngineEventKind::LocalProgress { observation },
                Some(epochs),
                &clock,
            );
        }
        graphs.poll(&mut session, monotonic(&clock))?;
        artifacts.poll(&mut session, monotonic(&clock), directory, token)?;
        if let Some(renderer) = renderer.as_mut()
            && let Some((command, binding)) =
                renderer.next_graph_command(&session, monotonic(&clock))
        {
            let executed = OwnerControl {
                session: &mut session,
                worker: &mut worker,
                graphs: &mut graphs,
                artifacts: &mut artifacts,
                devices: &mut devices,
                directory,
                token,
                clock: &clock,
                live_binding: &live_binding,
                network_retirement: &mut network_retirement,
            }
            .execute(command, Ingress::Graph(binding))?;
            if let Some(error) = executed.persistence_error {
                return Err(error);
            }
        }
        if let Some(renderer) = renderer.as_mut()
            && let Some(pending) = renderer.try_recv()
        {
            match pending {
                earph_network::upnp::IncomingRequest::Action(pending) => {
                    match renderer.admit(&mut session, &pending, monotonic(&clock)) {
                        Ok(crate::renderer::Admission::Read(values)) => {
                            let values: Vec<_> =
                                values.iter().map(|(k, v)| (*k, v.as_str())).collect();
                            pending.respond(Ok(&values));
                        }
                        Ok(crate::renderer::Admission::Command(command)) => {
                            let peer = pending.peer().into();
                            let executed = OwnerControl {
                                session: &mut session,
                                worker: &mut worker,
                                graphs: &mut graphs,
                                artifacts: &mut artifacts,
                                devices: &mut devices,
                                directory,
                                token,
                                clock: &clock,
                                live_binding: &live_binding,
                                network_retirement: &mut network_retirement,
                            }
                            .execute(*command, Ingress::Peer(peer))?;
                            renderer.poll(&mut session, monotonic(&clock))?;
                            let result = crate::renderer::receipt_result(
                                &executed.receipt,
                                pending.request().service,
                            );
                            pending.respond(result.map(|()| &[][..]));
                            if let Some(error) = executed.persistence_error {
                                return Err(error);
                            }
                        }
                        Err(fault) => {
                            pending.respond(Err(fault));
                        }
                    }
                }
                earph_network::upnp::IncomingRequest::Subscription(pending) => {
                    let mut persistence_error = None;
                    renderer.subscription(&mut session, pending, monotonic(&clock), |staged| {
                        let bytes = serde_json::to_vec(&staged.checkpoint()).map_err(|_| IO)?;
                        runtime::checkpoint_transaction(
                            directory,
                            &format!("{token}-{}", staged.snapshot().revision),
                            &bytes,
                            || Ok(()),
                        )
                        .map(drop)
                        .map_err(|error| {
                            if let runtime::CheckpointError::Storage(error) = error {
                                persistence_error = Some(error);
                            }
                            error.error()
                        })
                    });
                    renderer.poll(&mut session, monotonic(&clock))?;
                    if let Some(error) = persistence_error {
                        return Err(error);
                    }
                }
            }
        }
        match server.requests.recv_timeout(Duration::from_millis(1)) {
            Ok(pending) => {
                let command = pending.command;
                let stop = matches!(command.payload, Command::Stop).then(|| command.clone());
                let executed = OwnerControl {
                    session: &mut session,
                    worker: &mut worker,
                    graphs: &mut graphs,
                    artifacts: &mut artifacts,
                    devices: &mut devices,
                    directory,
                    token,
                    clock: &clock,
                    live_binding: &live_binding,
                    network_retirement: &mut network_retirement,
                }
                .execute(command, Ingress::Local)?;
                if let Some(renderer) = renderer.as_mut() {
                    renderer.poll(&mut session, monotonic(&clock))?;
                }
                if let Some(stop) = stop {
                    stop_handoffs.observe_reply(
                        &session,
                        stop,
                        &executed.receipt,
                        pending.stop_written,
                    );
                }
                let _ = pending.reply.try_send(Ok(executed.receipt));
                if let Some(error) = executed.persistence_error {
                    return Err(error);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}
enum Ingress {
    Local,
    Peer(std::net::IpAddr),
    Graph(Arc<RendererGraphBinding>),
}
struct OwnerExecution {
    receipt: earph_core::control::Receipt,
    persistence_error: Option<EngineError>,
}
struct OwnerControl<'a> {
    session: &'a mut Session,
    worker: &'a mut Worker,
    graphs: &'a mut GraphJobs,
    artifacts: &'a mut crate::profiles::ArtifactJobs,
    devices: &'a mut crate::devices::DeviceJobs,
    directory: &'a std::path::Path,
    token: &'a str,
    clock: &'a Instant,
    live_binding: &'a crate::network_source::LiveBinding,
    network_retirement: &'a mut Option<earph_core::network_source::NetworkSourceBinding>,
}
impl OwnerControl<'_> {
    fn execute(
        &mut self,
        command: CommandEnvelope,
        ingress: Ingress,
    ) -> Result<OwnerExecution, EngineError> {
        let session = &mut *self.session;
        let worker = &mut *self.worker;
        let graphs = &mut *self.graphs;
        let artifacts = &mut *self.artifacts;
        let devices = &mut *self.devices;
        let directory = self.directory;
        let token = self.token;
        let clock = self.clock;
        let live_binding = self.live_binding;
        let network_retirement = &mut *self.network_retirement;
        let before = session.snapshot();
        let actual_check = worker
            .view
            .lock()
            .map_err(|_| IO)?
            .validate_edit(&command.payload);
        let needs_worker = action_required(&command.payload, before.source);
        let safety = safety_control(&command.payload);
        // This actor is the sole command producer. Replacement queues retirement before start.
        let replacing_network = before.source == Some(SourceKind::HttpFlac)
            && matches!(
                command.payload,
                Command::NetworkStartHttpFlac { .. }
                    | Command::RendererRequest {
                        action: RendererAction::Play { .. },
                        ..
                    }
                    | Command::Start {
                        source: SourceKind::LocalFile,
                        ..
                    }
            );
        let capacity =
            !needs_worker || worker.has_capacity_for(safety, 1 + usize::from(replacing_network));
        let view = worker.view.clone();
        let mut persistence_error = None;
        let mut dispatched_early = false;
        let mut admission_failure = None;
        #[cfg(target_os = "linux")]
        let checked_profile = if matches!(ingress, Ingress::Local) {
            session.alsa_profile_opening(&command).and_then(|opening| {
                let lease = crate::devices::live_profile_lease(worker, &before, opening.clone())?;
                Some((opening, lease))
            })
        } else {
            None
        };
        let submitted_ns = monotonic(clock);
        let commit = |staged: &Session| {
            actual_check?;
            if matches!(
                command.payload,
                Command::DevicesList { .. }
                    | Command::DevicesInspect { .. }
                    | Command::DevicesEvidence { .. }
            ) {
                return devices.submit(staged, worker);
            }
            if command.payload.is_profile_save() || command.payload.starts_diagnostic_work() {
                return artifacts.submit(staged, monotonic(clock));
            }
            if command.payload.prepares_graph() {
                return graphs.submit(staged, worker);
            }
            if matches!(
                command.payload,
                Command::Stop
                    | Command::OwnerShutdown
                    | Command::RendererRequest {
                        action: RendererAction::Stop { binding: Some(_) },
                        ..
                    }
            ) || before.source == Some(SourceKind::HttpFlac)
                && matches!(command.payload, Command::NetworkGrantsRevoke { .. })
            {
                let shutdown = matches!(command.payload, Command::OwnerShutdown);
                cancel_for(worker, shutdown, capacity);
            }
            if !capacity {
                if safety {
                    worker.cancel_active();
                    admission_failure = Some(ErrorCode::SourceBusy);
                }
                return Err(EngineError::new(
                    ErrorCode::SourceBusy,
                    "playback control queue is full",
                ));
            }
            if command.payload.activates_graph() {
                graphs.validate_activation(staged)?;
            }
            if matches!(
                before.source,
                Some(SourceKind::LocalFile | SourceKind::HttpFlac | SourceKind::Sendspin)
            ) {
                let settings = Settings {
                    pcm_processing: staged.has_pcm_processing(),
                    snapshot: staged.snapshot(),
                    playing: staged.wants_playback(),
                };
                let safety_action = match command.payload {
                    // Pause ends a Sendspin session. A generic pause would fail a worker
                    // that has not received this source yet.
                    Command::Pause if before.source == Some(SourceKind::Sendspin) => {
                        worker.cancel_active();
                        Some(Action::StopSendspin)
                    }
                    Command::Pause => Some(Action::Pause(settings)),
                    Command::Mute { muted: true }
                    | Command::VolumeSilence
                    | Command::VolumeFactoryDefaults
                    | Command::VolumeCaps { .. } => Some(Action::Settings(settings)),
                    Command::RendererRequest { ref action, .. } => match action {
                        RendererAction::Pause { .. } => Some(Action::Pause(settings)),
                        RendererAction::Stop { .. } => None,
                        action if action.is_safety() => Some(Action::Settings(settings)),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(action) = safety_action {
                    if let Err(error) = worker.send(action) {
                        admission_failure = Some(error.code);
                        return Err(error);
                    }
                    dispatched_early = true;
                }
            }
            let entry_change = match &command.payload {
                Command::SeekEntry { entry_id, position } => {
                    Some((entry_id.clone(), EntryChange::Seek(*position)))
                }
                Command::OutputChoose { .. } if staged.snapshot().epochs != before.epochs => {
                    Some((
                        before.active_entry_id.clone().ok_or(IO)?,
                        EntryChange::Output,
                    ))
                }
                _ => None,
            };
            let bytes = serde_json::to_vec(&staged.checkpoint()).map_err(|_| IO)?;
            let mut gate = None;
            let persisted = runtime::checkpoint_transaction(
                directory,
                &format!("{token}-{}", staged.snapshot().revision),
                &bytes,
                || {
                    // The guarded control checks the actual track after publishing the checkpoint.
                    if entry_change.is_some() {
                        return Ok(());
                    }
                    #[cfg(target_os = "linux")]
                    if checked_profile
                        .as_ref()
                        .is_some_and(|(_, lease)| !lease.is_current())
                    {
                        return Err(EngineError::new(
                            ErrorCode::StaleSession,
                            "profile association PCM retired",
                        ));
                    }
                    let acquired = view.lock().map_err(|_| IO)?;
                    acquired.validate_edit(&command.payload)?;
                    gate = Some(acquired);
                    Ok(())
                },
            );
            let prior = persisted.map_err(|error| {
                if let runtime::CheckpointError::Storage(error) = error {
                    persistence_error = Some(error);
                }
                error.error()
            })?;
            if let Some((entry_id, change)) = entry_change {
                let settings = Settings {
                    pcm_processing: staged.has_pcm_processing(),
                    snapshot: staged.snapshot(),
                    playing: staged.wants_playback(),
                };
                if let Err(error) = worker.control_entry(settings, entry_id, change) {
                    // The worker declined before moving a cursor. Restore the durable revision as well.
                    if let Err(storage) = runtime::withdraw_checkpoint(
                        directory,
                        &format!("{token}-seek-withdrawn"),
                        prior.as_deref(),
                    ) {
                        persistence_error = Some(storage);
                        return Err(storage);
                    }
                    return Err(error);
                }
                dispatched_early = true;
                return Ok(());
            }
            let mut gate = gate.ok_or(IO)?;
            if matches!(
                command.payload,
                Command::Start {
                    source: SourceKind::LocalFile,
                    ..
                }
            ) {
                gate.active = staged.snapshot().active_entry_id;
                gate.reserved = staged.snapshot().reserved_next_entry_id;
                gate.epochs = Some(staged.snapshot().epochs);
            }
            if matches!(
                command.payload,
                Command::Stop | Command::OwnerShutdown | Command::SendspinStart { .. }
            ) {
                gate.active = None;
                gate.reserved = None;
            }
            gate.publish(staged.queue_snapshot());
            Ok(())
        };
        #[cfg(target_os = "linux")]
        let opening = checked_profile.as_ref().map(|(opening, _)| opening.clone());
        #[cfg(not(target_os = "linux"))]
        let opening = None;
        let mut receipt = match (ingress, opening) {
            (Ingress::Local, Some(opening)) => session.submit_with_checked_profile_opening(
                command.clone(),
                submitted_ns,
                opening,
                commit,
            ),
            (Ingress::Local, None) => session.submit_with_network_effects(
                command.clone(),
                submitted_ns,
                directory::paths,
                |s, c| crate::network_source::validate(s, c, clock),
                commit,
            ),
            (Ingress::Peer(peer), _) => session.submit_renderer_with_network_effects(
                command.clone(),
                peer,
                submitted_ns,
                |s, c| crate::network_source::validate(s, c, clock),
                commit,
            ),
            (Ingress::Graph(binding), _) => session.submit_renderer_graph_with_effects(
                command.clone(),
                binding,
                submitted_ns,
                commit,
            ),
        };
        cancel_rejected_safety(session, worker, &command, &receipt);
        if let Some(code) = admission_failure {
            // Cancellation protects output even when safety traffic filled the reserve.
            // Report failure until an explicit control restores a usable stream.
            advance(session, EngineEventKind::LocalFailed { code }, None, clock);
        }
        let after = session.snapshot();
        synchronize_network(session, worker, live_binding, network_retirement)?;
        if matches!(
            receipt.status,
            ReceiptStatus::Applied | ReceiptStatus::Accepted
        ) && after.revision != before.revision
            && !dispatched_early
            && let Err(error) = if command.payload.activates_graph() {
                graphs.activate(worker, session)
            } else if matches!(command.payload, Command::SendspinStart { .. }) {
                retire_for_sendspin(before.source, worker)
            } else if before.source == Some(SourceKind::Sendspin)
                // A takeover starts a new session, and its start action retires this source.
                && after.epochs.session == before.epochs.session
            {
                dispatch_sendspin(&command, worker, session)
            } else {
                dispatch_with_network(&command, worker, session, live_binding, clock)
            }
        {
            if command.payload.activates_graph() {
                session.fail_graph_activation(&command.request_id, error);
                worker.cancel_active();
                receipt = session.submit_graph(command.clone(), monotonic(clock));
            } else {
                advance(
                    session,
                    EngineEventKind::LocalFailed { code: error.code },
                    None,
                    clock,
                );
            }
        }

        Ok(OwnerExecution {
            receipt,
            persistence_error,
        })
    }
}

fn safety_control(command: &Command) -> bool {
    if let Command::RendererRequest { action, .. } = command {
        return action.is_safety();
    }
    matches!(
        command,
        Command::Stop
            | Command::OwnerShutdown
            | Command::Pause
            | Command::Mute { muted: true }
            | Command::VolumeSilence
            | Command::VolumeFactoryDefaults
            | Command::VolumeCaps { .. }
            | Command::NetworkGrantsRevoke { .. }
    )
}
fn reconcile_graph_activation(
    session: &mut Session,
    acknowledgement: GraphActivationAck,
    now_ns: u64,
    persist: impl FnOnce(&Session) -> Result<(), EngineError>,
) -> Result<(), EngineError> {
    let current = session.graph_activation().is_some_and(|activation| {
        activation.request_id == acknowledgement.request_id
            && activation.epochs == acknowledgement.epochs
    });
    let applied = session.complete_graph_activation(acknowledgement, now_ns, persist);
    // Only a matching activation that reached a terminal failure can stop the owner.
    if current
        && session.graph_activation().is_none()
        && session.graph_inspection().recovery_required
    {
        return applied;
    }
    Ok(())
}
fn reconcile_network_graph_activation(
    session: &mut Session,
    ack: earph_core::network_source::NetworkGraphActivationAck,
    now_ns: u64,
    persist: impl FnOnce(&Session) -> Result<(), EngineError>,
) -> Result<(), EngineError> {
    let current = session.graph_activation().is_some_and(|activation| {
        activation.request_id == ack.request_id && activation.epochs == ack.epochs
    }) && session
        .network_source()
        .is_some_and(|source| source.binding == ack.observation.binding);
    let result = session.complete_network_graph_activation(ack, now_ns, persist);
    if current
        && session.graph_activation().is_none()
        && session.graph_inspection().recovery_required
    {
        return result;
    }
    Ok(())
}
fn cancel_rejected_safety(
    session: &mut Session,
    worker: &Worker,
    command: &CommandEnvelope,
    receipt: &earph_core::control::Receipt,
) {
    if matches!(command.payload, Command::NetworkGrantsRevoke { .. })
        && session.snapshot().source != Some(SourceKind::HttpFlac)
    {
        return;
    }
    if receipt.status != ReceiptStatus::Rejected || !safety_control(&command.payload) {
        return;
    }
    let Some(error) = receipt
        .error
        .filter(|error| error.code == ErrorCode::ResourceBudgetExceeded)
    else {
        return;
    };
    let Some(activation) = session.graph_activation().filter(|activation| {
        activation.epochs == receipt.epochs && receipt.request_id == command.request_id
    }) else {
        return;
    };
    worker.cancel_active();
    session.fail_graph_activation(&activation.request_id, error);
}
fn action_required(command: &Command, source: Option<SourceKind>) -> bool {
    if let Command::RendererRequest { action, .. } = command {
        return match action {
            RendererAction::StageUri { .. } => false,
            RendererAction::Play { .. } => true,
            RendererAction::Stop { binding } => binding.is_some(),
            _ => source == Some(SourceKind::HttpFlac),
        };
    }
    if matches!(command, Command::NetworkStartHttpFlac { .. }) {
        return true;
    }
    // A takeover stops the outgoing local source. A network source retires through its own action.
    if matches!(command, Command::SendspinStart { .. }) {
        return source == Some(SourceKind::LocalFile);
    }
    if source == Some(SourceKind::Sendspin) {
        return matches!(
            command,
            Command::Start {
                source: SourceKind::LocalFile,
                ..
            } | Command::Stop
                | Command::Pause
                | Command::GraphCommit { .. }
                | Command::ProfilesApply { .. }
                | Command::OwnerShutdown
                | Command::Mute { .. }
                | Command::VolumeSet { .. }
                | Command::VolumeSetGuarded { .. }
                | Command::VolumeSilence
                | Command::VolumeFactoryDefaults
                | Command::VolumeCaps { .. }
        );
    }
    if source == Some(SourceKind::HttpFlac)
        && matches!(
            command,
            Command::NetworkGrantsReplace { .. }
                | Command::NetworkGrantsRevoke { .. }
                | Command::Pause
                | Command::GraphCommit { .. }
                | Command::Resume
                | Command::Stop
                | Command::Mute { .. }
                | Command::VolumeSet { .. }
                | Command::VolumeSetGuarded { .. }
                | Command::VolumeSilence
                | Command::VolumeFactoryDefaults
                | Command::VolumeCaps { .. }
                | Command::OwnerShutdown
        )
    {
        return true;
    }
    matches!(
        command,
        Command::Start {
            source: SourceKind::LocalFile,
            ..
        }
    ) || source == Some(SourceKind::LocalFile)
        && matches!(
            command,
            Command::Pause
                | Command::GraphCommit { .. }
                | Command::ProfilesApply { .. }
                | Command::Resume
                | Command::Stop
                | Command::Seek { .. }
                | Command::SeekDsd { .. }
                | Command::SeekEntry { .. }
                | Command::OutputChoose { .. }
                | Command::Mute { .. }
                | Command::VolumeSet { .. }
                | Command::VolumeSetGuarded { .. }
                | Command::VolumeSilence
                | Command::VolumeFactoryDefaults
                | Command::VolumeCaps { .. }
                | Command::OwnerShutdown
        )
}
fn dispatch(
    command: &CommandEnvelope,
    worker: &mut Worker,
    session: &Session,
) -> Result<(), EngineError> {
    let settings = Settings {
        pcm_processing: session.has_pcm_processing(),
        snapshot: session.snapshot(),
        playing: session.wants_playback(),
    };
    let action = match command.payload {
        Command::Start {
            source: SourceKind::LocalFile,
            ..
        } => Some(Action::Start {
            settings,
            entries: session.queue_snapshot().entries,
            cancel: Arc::new(AtomicBool::new(false)),
        }),
        Command::OwnerShutdown | Command::Stop => Some(Action::Stop(StopRequest {
            request_id: command.request_id.clone(),
            settings,
        })),
        Command::Pause if settings.snapshot.source == Some(SourceKind::LocalFile) => {
            Some(Action::Pause(settings))
        }
        Command::Seek { position_frames }
            if settings.snapshot.source == Some(SourceKind::LocalFile) =>
        {
            Some(Action::Seek {
                settings,
                position: position_frames,
            })
        }
        Command::SeekDsd { position_bits }
            if settings.snapshot.source == Some(SourceKind::LocalFile) =>
        {
            Some(Action::SeekDsd {
                settings,
                position_bits,
            })
        }
        Command::Resume
        | Command::Mute { .. }
        | Command::VolumeSet { .. }
        | Command::VolumeSetGuarded { .. }
        | Command::VolumeSilence
        | Command::VolumeFactoryDefaults
        | Command::VolumeCaps { .. }
            if settings.snapshot.source == Some(SourceKind::LocalFile) =>
        {
            Some(Action::Settings(settings))
        }
        _ => None,
    };
    if let Some(action) = action {
        worker.send(action)?;
    }
    Ok(())
}
/// Cancels the active source for a stop or a shutdown.
/// A Sendspin source that this cancel ends tells its server why, so a shutdown is announced first.
/// A shutdown that the full command queue refuses is not announced: the owner keeps running,
/// and the announcement would stay for every later close.
fn cancel_for(worker: &Worker, shutdown: bool, capacity: bool) {
    if shutdown && capacity {
        worker.announce_shutdown();
    }
    worker.cancel_active();
}
/// Closes the local source that a Sendspin takeover replaces, before the credential load begins.
/// The Sendspin start reaches the worker later, so the outgoing source must not play until then.
/// The worker keeps a close failure and refuses that start with it.
fn retire_for_sendspin(
    outgoing: Option<SourceKind>,
    worker: &mut Worker,
) -> Result<(), EngineError> {
    if outgoing != Some(SourceKind::LocalFile) {
        return Ok(());
    }
    worker.send(Action::RetireSource)
}
/// The Sendspin source takes settings and one stop. Pause reaches the worker before the commit.
fn dispatch_sendspin(
    command: &CommandEnvelope,
    worker: &mut Worker,
    session: &Session,
) -> Result<(), EngineError> {
    match command.payload {
        Command::Stop | Command::OwnerShutdown => worker.send(Action::StopSendspin),
        Command::Mute { .. }
        | Command::VolumeSet { .. }
        | Command::VolumeSetGuarded { .. }
        | Command::VolumeSilence
        | Command::VolumeFactoryDefaults
        | Command::VolumeCaps { .. } => worker.send(Action::Settings(Settings {
            pcm_processing: false,
            snapshot: session.snapshot(),
            playing: true,
        })),
        _ => Ok(()),
    }
}
fn synchronize_network(
    session: &Session,
    worker: &mut Worker,
    live: &crate::network_source::LiveBinding,
    retirement: &mut Option<earph_core::network_source::NetworkSourceBinding>,
) -> Result<(), EngineError> {
    let binding = session
        .network_source()
        .map(|source| source.binding.clone());
    {
        let mut current = live.lock().map_err(|_| IO)?;
        if *current != binding {
            worker.cancel_active();
            *current = binding;
        }
    }
    if let Some(closing) = session.closing_network_source()
        && retirement.as_ref() != Some(&closing.context.binding)
    {
        worker.cancel_active();
        if worker.send(Action::RetireNetwork(closing.clone())).is_ok() {
            *retirement = Some(closing.context.binding.clone());
        }
    }
    Ok(())
}
fn dispatch_with_network(
    command: &CommandEnvelope,
    worker: &mut Worker,
    session: &Session,
    live: &crate::network_source::LiveBinding,
    clock: &Instant,
) -> Result<(), EngineError> {
    let settings = Settings {
        pcm_processing: session.has_pcm_processing(),
        snapshot: session.snapshot(),
        playing: session.wants_playback(),
    };
    if matches!(
        command.payload,
        Command::NetworkStartHttpFlac { .. }
            | Command::RendererRequest {
                action: RendererAction::Play { .. },
                ..
            }
    ) {
        // Revocation precedes fallible permit construction after a successful commit.
        worker.cancel_active();
        let context = session.network_source().ok_or(IO)?;
        let permit = crate::network_source::permit(session, &context, clock)?;
        return worker.send(Action::StartNetwork {
            settings,
            context,
            permit,
            live: live.clone(),
            clock: *clock,
            cancel: Arc::new(AtomicBool::new(false)),
        });
    }
    if settings.snapshot.source == Some(SourceKind::HttpFlac)
        || session.closing_network_source().is_some()
    {
        return match command.payload {
            Command::Pause => worker.send(Action::Pause(settings)),
            Command::RendererRequest {
                action: RendererAction::Pause { .. },
                ..
            } => worker.send(Action::Pause(settings)),
            Command::RendererRequest {
                action:
                    RendererAction::Resume { .. }
                    | RendererAction::SetMute { .. }
                    | RendererAction::SetVolume { .. }
                    | RendererAction::SetVolumeDb { .. }
                    | RendererAction::FactoryDefaults { .. },
                ..
            } => worker.send(Action::Settings(settings)),
            Command::Resume
            | Command::Mute { .. }
            | Command::VolumeSet { .. }
            | Command::VolumeSetGuarded { .. }
            | Command::VolumeSilence
            | Command::VolumeFactoryDefaults
            | Command::VolumeCaps { .. } => worker.send(Action::Settings(settings)),
            Command::Start {
                source: SourceKind::LocalFile,
                ..
            } => dispatch(command, worker, session),
            _ => Ok(()),
        };
    }
    dispatch(command, worker, session)
}
fn advance(session: &mut Session, kind: EngineEventKind, epochs: Option<Epochs>, clock: &Instant) {
    if let EngineEventKind::LocalFailed { code } = &kind
        && let Some(connection) = session.sendspin_connection()
    {
        // The Sendspin session fails through its own fenced close event.
        let last = session.snapshot().observation.sendspin().copied();
        let mut observation = earph_core::sendspin_source::SendspinSourceObservation::new(
            earph_core::sendspin_source::SendspinTransportPhase::Closed,
            last.map_or(0, |last| last.submitted_frames),
        );
        if let Some(last) = last {
            observation.reconnects = last.reconnects;
            // No source reports this close, so the last known server stage stays in it.
            (observation.server_volume, observation.server_muted) =
                (last.server_volume, last.server_muted);
        }
        let _ = session.advance_sendspin(
            connection.generation,
            earph_core::sendspin_source::SendspinSourceEvent {
                epochs: connection.epochs,
                observation,
                error: Some(*code),
            },
            monotonic(clock),
        );
        return;
    }
    if let EngineEventKind::LocalFailed { code } = &kind
        && let Some(context) = session.network_source()
    {
        let snapshot = session.snapshot();
        let _ = session.advance_network(earph_core::network_source::NetworkEvent {
            binding: context.binding.clone(),
            source_epochs: context.source_epochs,
            output_epochs: snapshot.epochs,
            graph_epoch: snapshot.graph_epoch,
            device_epoch: snapshot.device_epoch,
            monotonic_ns: monotonic(clock),
            kind: earph_core::network_source::NetworkEventKind::Failed { code: *code },
        });
        return;
    }
    let epochs = epochs.unwrap_or_else(|| session.snapshot().epochs);
    let _ = session.advance(EngineEvent {
        epochs,
        monotonic_ns: clock.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64,
        kind,
    });
}
struct RetirementWrite {
    failure: Arc<DsdRetirementFailure>,
    written: std::sync::mpsc::SyncSender<bool>,
}

fn retirement_writer(
    mut sink: impl std::io::Write + Send + 'static,
) -> std::io::Result<std::sync::mpsc::SyncSender<RetirementWrite>> {
    crate::diagnostic_writer::spawn(move |record: RetirementWrite| {
        let result = write_retirement(&mut sink, &record.failure);
        let _ = record.written.try_send(result.is_ok());
        // A transient sink error leaves the host's original record eligible for another attempt.
        Ok(())
    })
}

fn write_retirement(
    sink: &mut impl std::io::Write,
    failure: &DsdRetirementFailure,
) -> std::io::Result<()> {
    sink.write_all(&retirement_bytes(failure)?)?;
    sink.flush()
}

fn retirement_bytes(failure: &DsdRetirementFailure) -> std::io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(&serde_json::json!({"dsd_retirement_failure": failure}))?;
    bytes.push(b'\n');
    Ok(bytes)
}

#[derive(Default)]
pub(crate) struct DsdRetirementEvidence {
    // The worker keeps this newer failure until the current write permits exact acknowledgement.
    deferred: Option<Arc<DsdRetirementFailure>>,
    failure: Option<Arc<DsdRetirementFailure>>,
    pending: Option<std::sync::mpsc::Receiver<bool>>,
    retry_after: Option<Instant>,
    reported: bool,
}
impl DsdRetirementEvidence {
    fn adopt(&mut self, failure: Arc<DsdRetirementFailure>) -> bool {
        if failure.validate().is_err() {
            return false;
        }
        if let Some(current) = &self.failure {
            if current.token == failure.token {
                return Arc::ptr_eq(current, &failure);
            }
            if let Some(deferred) = &self.deferred
                && !Arc::ptr_eq(deferred, &failure)
            {
                return false;
            }
            if !self.reported {
                self.deferred.get_or_insert(failure);
                return false;
            }
        }
        self.deferred = None;
        self.failure = Some(failure);
        self.reported = false;
        true
    }
    fn poll_stderr(&mut self) {
        static REPORTER: crate::diagnostic_writer::FaultReporter<RetirementWrite> =
            crate::diagnostic_writer::FaultReporter::new();
        self.poll(Instant::now(), || {
            REPORTER
                .get_or_start(|| retirement_writer(std::io::stderr()))
                .ok()
        });
    }
    fn poll<'a>(
        &mut self,
        now: Instant,
        sender: impl FnOnce() -> Option<&'a std::sync::mpsc::SyncSender<RetirementWrite>>,
    ) {
        let Some(failure) = &self.failure else { return };
        if self.reported || self.retry_after.is_some_and(|next| now < next) {
            return;
        }
        if let Some(written) = &self.pending {
            self.reported = match written.try_recv() {
                Ok(success) => success,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => false,
            };
            self.pending = None;
            if self.reported {
                self.retry_after = None;
                return;
            }
        } else if let Some(sender) = sender() {
            let (written, receipt) = std::sync::mpsc::sync_channel(1);
            if sender
                .try_send(RetirementWrite {
                    failure: failure.clone(),
                    written,
                })
                .is_ok()
            {
                self.pending = Some(receipt);
                self.retry_after = None;
                return;
            }
        }
        self.retry_after = Some(now + Duration::from_secs(1));
    }
    fn await_report(&mut self) {
        // Give a ready sink its acknowledgement at shutdown. A stuck sink cannot retain the owner.
        if let Some(written) = self.pending.take() {
            self.reported = written
                .recv_timeout(crate::transport::DEADLINE)
                .unwrap_or(false);
        }
    }
    pub(crate) fn finish(
        &mut self,
        directory: &std::path::Path,
        token: &str,
    ) -> Result<(), EngineError> {
        self.await_report();
        // A blocked older write still leaves the newer worker-owned close unreported.
        let latest = self
            .deferred
            .as_ref()
            .or_else(|| self.failure.as_ref().filter(|_| !self.reported));
        if let Some(failure) = latest {
            let bytes = retirement_bytes(failure).map_err(|_| IO)?;
            let directory = runtime::directory(directory, false)?;
            runtime::write_atomic(&directory, "dsd-retirement-recovery.json", token, &bytes)?;
        }
        Ok(())
    }
}
fn observation(
    session: &mut Session,
    event: Event,
    clock: &Instant,
) -> Result<Option<SourceTerminalToken>, EngineError> {
    match event {
        Event::DsdRetirementFailed(_) => {
            unreachable!("retirement evidence is adopted independently from current playback")
        }
        Event::GraphActivated(_)
        | Event::SendspinGraphFinished { .. }
        | Event::GraphFailed { .. }
        | Event::Network(_, _)
        | Event::NetworkProgress(_, _)
        | Event::NetworkRetired(_)
        | Event::NetworkGraphActivated(_)
        | Event::NetworkGraphFailed { .. } => {
            unreachable!("graph events reconcile with persistence in the owner loop")
        }
        Event::Sendspin(_) => {
            unreachable!("Sendspin events route through their runtime in the owner loop")
        }
        Event::Item {
            epochs,
            id,
            status,
            labels,
            cover,
        } => {
            let _ = session.set_queue_preparation_with_cover(epochs, &id, status, labels, cover);
        }
        Event::Ready {
            epochs,
            observation,
        } => advance(
            session,
            EngineEventKind::LocalPrepared { observation },
            Some(epochs),
            clock,
        ),
        Event::Started { epochs } => advance(
            session,
            EngineEventKind::Started {
                activation_frame: 0,
            },
            Some(epochs),
            clock,
        ),
        Event::Reserved {
            epochs,
            active,
            next,
        } => advance(
            session,
            EngineEventKind::LocalReserved { active, next },
            Some(epochs),
            clock,
        ),
        Event::Reconfiguring { epochs } => advance(
            session,
            EngineEventKind::LocalReconfiguring,
            Some(epochs),
            clock,
        ),
        Event::Paused {
            epochs,
            observation,
        } => advance(
            session,
            EngineEventKind::LocalPaused { observation },
            Some(epochs),
            clock,
        ),
        Event::Stopped {
            epochs,
            observation,
        } => advance(
            session,
            EngineEventKind::LocalStopped { observation },
            Some(epochs),
            clock,
        ),
        Event::End { epochs } => advance(session, EngineEventKind::EndOfInput, Some(epochs), clock),
        Event::Completed {
            epochs,
            token,
            observation,
        } => {
            let snapshot = session.snapshot();
            if !token.matches_source(&snapshot)
                || epochs != snapshot.epochs
                || epochs.stream < token.origin_epochs.stream
                || observation.entry_id() != &token.final_entry_id
            {
                return Err(EngineError::new(
                    ErrorCode::StaleSession,
                    "native completion no longer matches the source",
                ));
            }
            session.advance(EngineEvent {
                epochs,
                monotonic_ns: monotonic(clock),
                kind: EngineEventKind::LocalCompleted { observation },
            })?;
            return Ok(Some(token));
        }
        Event::Failed {
            epochs,
            token,
            error,
            observation,
        } => {
            if let Some(token) = &token {
                let snapshot = session.snapshot();
                if !token.matches_source(&snapshot)
                    || epochs != snapshot.epochs
                    || epochs.stream < token.origin_epochs.stream
                    || observation
                        .as_ref()
                        .is_some_and(|value| value.entry_id() != &token.final_entry_id)
                {
                    return Err(EngineError::new(
                        ErrorCode::StaleSession,
                        "source failure no longer matches the source",
                    ));
                }
            }
            if token.is_some() || error.code != ErrorCode::OperationCancelled {
                if let Some(observation) = observation {
                    advance(
                        session,
                        EngineEventKind::LocalProgress { observation },
                        Some(epochs),
                        clock,
                    );
                }
                session.fail_local_playback(epochs, monotonic(clock), error)?;
                return Ok(token);
            }
        }
        Event::StopFailed {
            request,
            token,
            error,
            observation,
        } => {
            let snapshot = session.snapshot();
            if session.pending_local_stop_request() != Some(&request.request_id)
                || !request.matches_snapshot(&snapshot)
                || !request.matches_source(&token)
                || observation
                    .as_ref()
                    .is_some_and(|value| value.entry_id() != &token.final_entry_id)
            {
                return Err(EngineError::new(
                    ErrorCode::StaleSession,
                    "Stop failure no longer matches the pending source Stop",
                ));
            }
            if let Some(observation) = observation {
                advance(
                    session,
                    EngineEventKind::LocalProgress { observation },
                    Some(snapshot.epochs),
                    clock,
                );
            }
            session.fail_local_playback(snapshot.epochs, monotonic(clock), error)?;
            return Ok(Some(token));
        }
    }
    Ok(None)
}

fn monotonic(clock: &Instant) -> u64 {
    clock.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64
}

struct GraphJobs {
    service: GraphService,
    job: Option<(RequestId, GraphCancellation)>,
    pending: Option<PendingGraph>,
    ready: Option<PreparedPipeline>,
}
struct PendingGraph {
    sendspin: Option<crate::graph::SendspinGraphInput>,
    request: earph_core::graph_control::GraphJobRequest,
    snapshot: earph_core::session::SessionSnapshot,
    source_cancel: Arc<AtomicBool>,
}
impl GraphJobs {
    fn spawn(asset_store: PathBuf) -> Result<Self, EngineError> {
        Ok(Self {
            service: GraphService::spawn(Some(asset_store))?,
            job: None,
            pending: None,
            ready: None,
        })
    }
    fn poll(&mut self, session: &mut Session, now_ns: u64) -> Result<(), EngineError> {
        session.expire_graph_work(now_ns);
        if self.pending.as_ref().is_some_and(|pending| {
            session.graph_job().is_none_or(|job| {
                job.request_id != pending.request.request_id
                    || job.binding != pending.request.binding
                    || job.renderer_application != pending.request.renderer_application
            })
        }) {
            self.pending = None;
        }
        if self
            .job
            .as_ref()
            .is_some_and(|(id, _)| session.graph_job().is_none_or(|job| &job.request_id != id))
            && let Some((_, cancel)) = self.job.take()
        {
            cancel.cancel();
        }
        if let Some(candidate) = &self.ready
            && candidate.sendspin_restarted()
        {
            session.discard_graph_candidate(candidate.preview());
        }
        if self.ready.as_ref().is_some_and(|p| {
            session
                .graph_inspection()
                .prepared
                .as_ref()
                .is_none_or(|r| {
                    r.preview.binding != *p.binding()
                        || r.preview.binding.expected_revision != session.snapshot().revision
                })
        }) {
            self.ready = None;
        }
        while let Some(completion) = self.service.try_completion() {
            let current = self
                .job
                .as_ref()
                .is_some_and(|(id, _)| id == &completion.request_id);
            if !current {
                continue;
            }
            self.job = None;
            match completion.result {
                Ok(success) => {
                    if session
                        .complete_graph_preparation(
                            &completion.request_id,
                            &completion.binding,
                            now_ns,
                            Ok(success.preview),
                        )
                        .is_ok()
                    {
                        self.ready = success.pipeline;
                    }
                }
                Err(diagnostic) => {
                    let _ = session.complete_graph_preparation(
                        &completion.request_id,
                        &completion.binding,
                        now_ns,
                        Err(diagnostic),
                    );
                }
            }
        }
        if let Some(pending) = self.pending.take() {
            let state = session.snapshot();
            let binding = &pending.request.binding;
            let current = state.owner_id.as_ref() == Some(&binding.owner_id)
                && state.session_id.as_ref() == Some(&binding.session_id)
                && state.epochs == binding.epochs
                && state.device_epoch == binding.device_epoch
                && state.revision == binding.expected_revision
                && !pending.source_cancel.load(Ordering::Acquire)
                && pending
                    .request
                    .renderer_application
                    .as_ref()
                    .is_none_or(|renderer| session.renderer_graph_binding_valid(renderer, now_ns));
            let submitted = if current {
                self.start(&pending)
            } else {
                Err(EngineError::new(
                    ErrorCode::StaleSession,
                    "queued graph authority changed",
                ))
            };
            match submitted {
                Ok(cancel) => self.job = Some((pending.request.request_id, cancel)),
                Err(error) if error.code == ErrorCode::SourceBusy => self.pending = Some(pending),
                Err(error) => {
                    let _ = session.complete_graph_preparation(
                        &pending.request.request_id,
                        &pending.request.binding,
                        now_ns,
                        Err(error.into()),
                    );
                }
            }
        }
        let observed = self.service.resources();
        session.observe_graph_resources(
            GraphServiceObservation {
                resident_bytes: observed.resident_bytes,
                pending_retirements: observed.pending_retirements,
                preparing_or_candidate: observed.preparing_or_candidate,
            },
            now_ns,
        )
    }
    fn submit(&mut self, session: &Session, worker: &mut Worker) -> Result<(), EngineError> {
        let source_cancel = worker.source_cancellation()?;
        let snapshot = session.snapshot();
        let sendspin = if snapshot.source == Some(SourceKind::Sendspin) {
            let (reply, receive) = std::sync::mpsc::sync_channel(1);
            worker.send(Action::InspectSendspinGraph {
                source: source_cancel.clone(),
                reply,
            })?;
            Some(
                receive
                    .recv_timeout(Duration::from_millis(20))
                    .map_err(|_| {
                        EngineError::new(
                            ErrorCode::SourceBusy,
                            "Sendspin output observation unavailable; retry validation",
                        )
                    })??,
            )
        } else {
            None
        };
        let pending = PendingGraph {
            sendspin,
            request: session.graph_job().ok_or(IO)?,
            snapshot,
            source_cancel,
        };
        match self.start(&pending) {
            Ok(cancel) => {
                self.job = Some((pending.request.request_id, cancel));
                self.pending = None;
                Ok(())
            }
            Err(error) if error.code == ErrorCode::SourceBusy => {
                // Core adopts replacement before poll retires its displaced candidate.
                self.pending = Some(pending);
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
    fn start(&mut self, pending: &PendingGraph) -> Result<GraphCancellation, EngineError> {
        self.service.submit_with_input(
            pending.request.clone(),
            pending.snapshot.clone(),
            pending.source_cancel.clone(),
            pending.sendspin.clone(),
        )
    }
    fn validate_activation(&self, session: &Session) -> Result<(), EngineError> {
        let activation = session.graph_activation().ok_or(IO)?;
        if self.ready.as_ref().is_none_or(|p| {
            p.sendspin_restarted()
                || p.binding() != &activation.previous_binding
                || p.preview().graph_hash != activation.prepared.preview.graph_hash
        }) {
            return Err(EngineError::new(
                ErrorCode::StaleSession,
                "prepared graph owner is unavailable",
            ));
        }
        Ok(())
    }
    fn activate(&mut self, worker: &mut Worker, session: &Session) -> Result<(), EngineError> {
        self.validate_activation(session)?;
        let activation = session.graph_activation().ok_or(IO)?;
        let pipeline = self.ready.take().ok_or(IO)?;
        worker.send(Action::ActivateGraph {
            settings: Settings {
                pcm_processing: session.has_pcm_processing(),
                snapshot: session.snapshot(),
                playing: session.wants_playback(),
            },
            activation,
            pipeline,
        })
    }
}
impl Drop for GraphJobs {
    fn drop(&mut self) {
        if let Some((_, cancel)) = self.job.take() {
            cancel.cancel();
        }
        self.ready = None;
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "host_renderer_tests.rs"]
mod renderer_ownership;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    /// The owner keeps running after a refused shutdown, so a later close must not say `shutdown`.
    #[test]
    fn only_a_shutdown_that_the_worker_can_take_is_announced_to_the_source() {
        let worker = Worker::spawn();
        cancel_for(&worker, false, true);
        assert!(!worker.shutdown_announced(), "a stop is no shutdown");
        cancel_for(&worker, true, false);
        assert!(
            !worker.shutdown_announced(),
            "the command queue refused this shutdown"
        );
        cancel_for(&worker, true, true);
        assert!(worker.shutdown_announced());
    }
    /// A local failure closes the Sendspin session from the Host, which has no source to ask.
    #[test]
    fn a_local_failure_keeps_the_server_stage_in_the_closed_sendspin_observation() {
        use earph_core::sendspin_source::*;
        let (mut session, _runtime) = crate::sendspin_runtime::tests::fixture();
        crate::sendspin_runtime::tests::start(&mut session, "player");
        let fence = session.sendspin_connection().unwrap();
        let mut observation = SendspinSourceObservation::new(SendspinTransportPhase::Preparing, 0);
        (observation.server_volume, observation.server_muted) = (40, true);
        let event = SendspinSourceEvent {
            epochs: fence.epochs,
            observation,
            error: None,
        };
        let now = session.snapshot().monotonic_ns + 1;
        session
            .advance_sendspin(fence.generation, event, now)
            .unwrap();
        let failed = EngineEventKind::LocalFailed {
            code: ErrorCode::OutputFault,
        };
        advance(&mut session, failed, None, &Instant::now());
        let closed = *session.snapshot().observation.sendspin().unwrap();
        assert_eq!(closed.phase, SendspinTransportPhase::Closed);
        assert_eq!((closed.server_volume, closed.server_muted), (40, true));
    }
    fn close_failure(generation: u64) -> Arc<DsdRetirementFailure> {
        use earph_core::{
            audio::ChannelLayout,
            dop::*,
            ids::{QueueEntryId, SessionId},
        };
        let entry = QueueEntryId::new("retired").unwrap();
        let epochs = Epochs {
            session: generation,
            stream: 2,
        };
        let format = DsdSourceFormat::new(2_822_400, ChannelLayout::Stereo).unwrap();
        Arc::new(DsdRetirementFailure {
            token: SourceTerminalToken {
                owner_id: None,
                session_id: SessionId::new("local").unwrap(),
                origin_epochs: epochs,
                graph_epoch: 0,
                device_epoch: 1,
                final_entry_id: entry.clone(),
            },
            error: EngineError::new(ErrorCode::OutputFault, "DSD output close failed"),
            observation: Box::new(DsdPlaybackObservation {
                source_format: format,
                total_source_bits: 16,
                source_entry_id: entry.clone(),
                source_position_bits: 16,
                decoded_position_bits: 16,
                source_epochs: epochs,
                carrier_format: DopCarrierFormat::from_source(format),
                output: None,
                last_boundary: Some(DsdOutputBoundary {
                    output_epochs: epochs,
                    submitted_carrier_frames: 1,
                    source_entry_id: entry,
                    source_position_bits: 16,
                    reason: DsdCloseReason::Failed,
                }),
                qualification: DsdQualification::Unverified,
                completion_basis: None,
            }),
        })
    }

    fn private_recovery_runtime() -> PathBuf {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        let path = std::path::Path::new("/tmp").join(format!(
            "ed-{:x}-{:x}",
            std::process::id(),
            now.as_nanos()
        ));
        runtime::directory(&path, true).unwrap()
    }

    #[test]
    fn owner_exit_preserves_the_exact_newest_unreported_dsd_close_in_its_private_runtime() {
        use std::os::unix::fs::PermissionsExt;
        let directory = private_recovery_runtime();
        let path = directory.join("dsd-retirement-recovery.json");
        let first = close_failure(1);
        let newest = close_failure(2);
        let mut history = DsdRetirementEvidence::default();
        assert!(history.adopt(first));
        let (writer, receiver) = std::sync::mpsc::sync_channel(1);
        history.poll(Instant::now(), || Some(&writer));
        let refused = receiver.try_recv().unwrap();
        assert!(!history.adopt(newest.clone()));
        refused.written.send(false).unwrap();
        history.finish(&directory, "owner").unwrap();
        let bytes =
            std::fs::read(&path).expect("the newest unreported DSD close must survive owner exit");
        let mut expected = Vec::new();
        write_retirement(&mut expected, &newest).unwrap();
        assert_eq!(bytes, expected);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // Normal startup leaves this historical observation independent of the queue and output.
        let restarted = crate::EngineOwner::bind(&directory).unwrap();
        assert!(restarted.session.snapshot().source.is_none());
        assert!(!restarted.session.snapshot().output_consented);
        drop(restarted);
        let mut delivered = DsdRetirementEvidence::default();
        assert!(delivered.adopt(close_failure(3)));
        let sender = retirement_writer(Vec::new()).unwrap();
        delivered.poll(Instant::now(), || Some(&sender));
        delivered.finish(&directory, "reported").unwrap();
        assert!(delivered.reported);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn unconfirmed_close_survives_a_stalled_sink_and_unsafe_destination_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let directory = private_recovery_runtime();
        let path = directory.join("dsd-retirement-recovery.json");
        let failure = close_failure(4);
        let mut history = DsdRetirementEvidence::default();
        assert!(history.adopt(failure.clone()));
        let (writer, receiver) = std::sync::mpsc::sync_channel(1);
        history.poll(Instant::now(), || Some(&writer));
        // Keep the receipt sender alive through the normal shutdown deadline.
        let pending = receiver.try_recv().unwrap();
        history.finish(&directory, "timeout").unwrap();
        assert!(!history.reported);
        assert!(pending.written.try_send(true).is_err());
        let mut expected = Vec::new();
        write_retirement(&mut expected, &failure).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), expected);
        let protected = directory.join("retained");
        std::fs::rename(&path, &protected).unwrap();
        std::os::unix::fs::symlink(&protected, &path).unwrap();
        assert_eq!(
            history.finish(&directory, "unsafe").unwrap_err().code,
            ErrorCode::AuthDenied
        );
        assert_eq!(std::fs::read(protected).unwrap(), expected);
        let exposed = private_recovery_runtime();
        std::fs::set_permissions(&exposed, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            history.finish(&exposed, "changed").unwrap_err().code,
            ErrorCode::AuthDenied
        );
        assert!(!exposed.join("dsd-retirement-recovery.json").exists());
    }

    #[test]
    fn held_retirement_writer_leaves_the_owner_free_and_reports_the_exact_record() {
        use std::{
            io::{Read, Write},
            os::unix::net::UnixStream,
            sync::mpsc,
            thread,
        };
        let failure = close_failure(1);
        let mut history = DsdRetirementEvidence::default();
        assert!(history.adopt(failure.clone()));
        let expected = serde_json::to_value(&*failure).unwrap();
        let (mut sink, mut reader) = UnixStream::pair().unwrap();
        sink.set_nonblocking(true).unwrap();
        let mut filled = 0;
        loop {
            match sink.write(&[0; 4096]) {
                Ok(n) => {
                    assert!(n > 0);
                    filled += n;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("fill diagnostic sink: {e}"),
            }
        }
        sink.set_nonblocking(false).unwrap();
        let (available, observation) = mpsc::sync_channel(1);
        let sender = retirement_writer(sink).unwrap();
        let owner = thread::spawn(move || {
            history.poll(Instant::now(), || Some(&sender));
            assert!(!history.reported);
            available.send(()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while !history.reported {
                history.poll(Instant::now(), || Some(&sender));
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(1));
            }
            history.poll(Instant::now(), || Some(&sender));
        });
        let responsive = observation.recv_timeout(Duration::from_millis(500)).is_ok();
        reader.read_exact(&mut vec![0; filled]).unwrap();
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(reader), &mut line).unwrap();
        owner.join().unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&line).unwrap()["dsd_retirement_failure"],
            expected
        );
        assert!(responsive, "the output diagnostic blocked the owner");

        let mut retry = DsdRetirementEvidence::default();
        assert!(retry.adopt(failure.clone()));
        let (sender, requests) = mpsc::sync_channel(1);
        let now = Instant::now();
        retry.poll(now, || Some(&sender));
        let first = requests.try_recv().unwrap();
        assert!(Arc::ptr_eq(&first.failure, &failure));
        first.written.send(false).unwrap();
        retry.poll(now, || Some(&sender));
        for _ in 0..32 {
            retry.poll(now, || Some(&sender));
        }
        assert!(
            matches!(requests.try_recv(), Err(TryRecvError::Empty)),
            "a failed sink received another request on the next poll"
        );
        retry.poll(now + Duration::from_secs(1), || Some(&sender));
        let second = requests.try_recv().unwrap();
        assert!(Arc::ptr_eq(&second.failure, &failure));
        second.written.send(true).unwrap();
        retry.poll(now + Duration::from_secs(1), || Some(&sender));
        assert!(retry.reported);
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn assert_dsd_retirement_evidence(
        failure: Arc<DsdRetirementFailure>,
        directory: &std::path::Path,
    ) {
        let mut history = DsdRetirementEvidence::default();
        assert!(history.adopt(failure.clone()));
        assert!(Arc::ptr_eq(history.failure.as_ref().unwrap(), &failure));
        // Adoption transfers evidence ownership even when the diagnostic sink cannot write.
        let full = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let failed_writer = retirement_writer(full).unwrap();
        history.poll(Instant::now(), || Some(&failed_writer));
        let runtime = private_recovery_runtime();
        history.finish(&runtime, "full").unwrap();
        assert!(!history.reported);
        let mut exact = Vec::new();
        write_retirement(&mut exact, &failure).unwrap();
        assert_eq!(
            std::fs::read(runtime.join("dsd-retirement-recovery.json")).unwrap(),
            exact
        );
        assert_eq!(history.failure.as_ref().unwrap().error, failure.error);
        assert!(history.adopt(failure.clone()));
        let next: DsdRetirementFailure = DsdRetirementFailure {
            token: SourceTerminalToken {
                origin_epochs: Epochs {
                    session: 2,
                    stream: 0,
                },
                ..failure.token.clone()
            },
            error: failure.error,
            observation: Box::new(earph_core::dop::DsdPlaybackObservation {
                source_epochs: Epochs {
                    session: 2,
                    stream: 0,
                },
                last_boundary: failure.observation.last_boundary.as_ref().map(|boundary| {
                    earph_core::dop::DsdOutputBoundary {
                        output_epochs: Epochs {
                            session: 2,
                            stream: 0,
                        },
                        ..boundary.clone()
                    }
                }),
                ..(*failure.observation).clone()
            }),
        };
        let next = Arc::new(next);
        assert!(!history.adopt(next.clone()));
        assert!(Arc::ptr_eq(history.failure.as_ref().unwrap(), &failure));

        let path = directory.join("retirement-evidence.jsonl");
        let file = std::fs::File::create(&path).unwrap();
        let file_writer = retirement_writer(file).unwrap();
        history.poll(Instant::now(), || Some(&file_writer));
        history.await_report();
        assert!(history.reported);
        let report: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let reported = &report["dsd_retirement_failure"];
        assert_eq!(reported["token"]["session_id"], "dsd-session");
        assert_eq!(reported["token"]["origin_epochs"]["session"], 1);
        assert_eq!(reported["observation"]["source_position_bits"], 496);
        assert_eq!(
            reported["observation"]["last_boundary"]["submitted_carrier_frames"],
            31
        );
        assert_eq!(reported["observation"]["last_boundary"]["reason"], "failed");
        assert_eq!(reported["error"]["code"], "OUTPUT_FAULT");
        assert!(history.adopt(next.clone()));
        assert!(Arc::ptr_eq(history.failure.as_ref().unwrap(), &next));
        assert!(!history.reported);
    }
    #[test]
    fn stale_network_graph_ack_does_not_stop_or_relabel_a_local_activation() {
        use earph_core::network_source::{
            NetworkGraphActivationAck, NetworkLifecycle, NetworkPlaybackObservation,
            NetworkSourceBinding,
        };
        let (mut session, local) = activation();
        let before = session.snapshot();
        let observation = local.observation;
        let ack = NetworkGraphActivationAck {
            request_id: local.request_id,
            epochs: local.epochs,
            graph_hash: local.graph_hash,
            activation_frame: local.activation_frame,
            observation: NetworkPlaybackObservation {
                binding: NetworkSourceBinding {
                    owner_id: before.owner_id.clone().unwrap(),
                    session_id: before.session_id.clone().unwrap(),
                    media_id: earph_core::ids::StagedMediaId::new("stale-network-media").unwrap(),
                    source_generation: 1,
                    grant_generation: 1,
                },
                source_epochs: local.epochs,
                output_epochs: local.epochs,
                graph_epoch: before.graph_epoch + 1,
                device_epoch: before.device_epoch,
                lifecycle: NetworkLifecycle::Ready,
                format: observation.format,
                original_format: earph_core::network_source::SourceFormatFact::unknown(
                    earph_core::network_source::SourceFormatUnknown::NotDeclared,
                ),
                output_format: observation.format,
                total_frames: Some(local.source_total_frames),
                source_position_frames: 0,
                audible_source_position_frames: None,
                submitted_frames: 0,
                consumed_frames: None,
                backend_delay_frames: None,
                consumption_basis: "alsa_client_estimate",
                input_peak: None,
                output_peak: None,
                modified: true,
                backend: observation.backend,
                load: earph_core::session::PlaybackLoad::unsupported(),
                output_activity: observation.output_activity,
                processing: None,
                replacement_boundary: None,
            },
        };
        reconcile_network_graph_activation(&mut session, ack, 7, |_| {
            panic!("stale network graph cannot persist")
        })
        .unwrap();
        assert_eq!(session.snapshot(), before);
        assert!(session.graph_activation().is_some());
    }
    use earph_core::{
        audio::{ChannelLayout, PcmFormat, PcmRepresentation},
        control::{ControlLimits, OutputBackend, OutputConfiguration, OutputRoute, ReceiptStatus},
        graph::{GraphDocument, GraphProcessingRequest, QuantizationPolicy},
        ids::{DeviceId, OwnerId, ProfileId, QueueEntryId, SessionId, ZoneId},
        safety::{FidelityPolicy, VolumeMode},
        session::{PlaybackObservation, PlaybackProcessingObservation, TransportState},
    };
    use serde_json::json;

    fn command(session: &Session, id: &str, payload: Command) -> CommandEnvelope {
        let state = session.snapshot();
        CommandEnvelope {
            schema_version: 1,
            request_id: RequestId::new(id).unwrap(),
            zone_id: state.zone_id,
            owner_id: state.owner_id,
            session_id: state.session_id,
            expected_revision: Some(state.revision),
            payload,
        }
    }
    #[test]
    #[cfg(target_os = "linux")]
    fn full_worker_queue_preserves_the_sendspin_candidate_and_checkpoint() {
        use earph_core::{
            network_source::SourceFormatFact,
            sendspin_source::{
                SendspinSourceEvent, SendspinSourceObservation, SendspinTransportPhase,
            },
        };
        let dir = private_recovery_runtime();
        let (mut session, ack, _) =
            activation_resources(0, dir.join("test.wav").to_str().unwrap(), true);
        let format = ack.observation.format;
        let backend = Arc::new(ack.observation.backend.clone().unwrap());
        reconcile_graph_activation(&mut session, ack, 7, |_| Ok(())).unwrap();
        let state = session.snapshot();
        let output = state.output.unwrap();
        let mut session = Session::restore_owner(
            state.zone_id,
            state.owner_id.unwrap(),
            ControlLimits::default(),
            session.checkpoint(),
        )
        .unwrap();
        session.enable_local_playback();
        session.enable_sendspin();
        let approve = command(
            &session,
            "restore-output",
            Command::OutputConsent {
                device_id: output.device_id,
                profile_id: output.profile_id,
            },
        );
        assert_eq!(
            session.submit_graph(approve, 7).status,
            ReceiptStatus::Applied
        );
        let mut start = command(
            &session,
            "start-player",
            Command::SendspinStart {
                device_id: session.snapshot().output.unwrap().device_id,
                takeover: false,
                drift_correction: false,
                controller: false,
                listener_keep_muted: None,
            },
        );
        start.session_id = Some(SessionId::new("player").unwrap());
        let started = session.submit_graph(start, 8);
        assert_eq!(started.status, ReceiptStatus::Accepted, "{started:?}");
        let connection = session.sendspin_connection().unwrap();
        let mut observed = SendspinSourceObservation::new(SendspinTransportPhase::Streaming, 128);
        observed.received_format = SourceFormatFact::known(format);
        observed.output_format = SourceFormatFact::known(format);
        session
            .advance_sendspin(
                connection.generation,
                SendspinSourceEvent {
                    epochs: connection.epochs,
                    observation: observed,
                    error: None,
                },
                9,
            )
            .unwrap();
        let intent = session.graph_inspection().configured.unwrap();
        let prepare = command(
            &session,
            "prepare-filter",
            Command::GraphPrepare {
                graph: intent.graph.clone(),
                processing: intent.processing,
            },
        );
        assert_eq!(
            session.submit_graph(prepare, 10).status,
            ReceiptStatus::Accepted
        );
        let job = session.graph_job().unwrap();
        let mut graphs = GraphJobs::spawn(dir.clone()).unwrap();
        graphs
            .service
            .submit_with_input(
                job.clone(),
                session.snapshot(),
                Arc::new(AtomicBool::new(false)),
                Some(crate::graph::SendspinGraphInput {
                    format,
                    backend,
                    generation: Arc::new(std::sync::atomic::AtomicU64::new(1)),
                    observed_generation: 1,
                    source_bytes: 0,
                    max_processing_delay_frames: 230400,
                }),
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let ready = loop {
            if let Some(done) = graphs.service.try_completion() {
                break done.result.unwrap();
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        };
        session
            .complete_graph_preparation(&job.request_id, &job.binding, 11, Ok(ready.preview))
            .unwrap();
        graphs.ready = ready.pipeline;
        let prepared = session.graph_inspection().prepared.unwrap();
        let commit = command(
            &session,
            "commit-filter",
            Command::GraphCommit {
                token: prepared.token.clone(),
                graph_hash: prepared.preview.graph_hash.clone(),
            },
        );
        let before = session.snapshot();
        let checkpoint = serde_json::to_vec(&session.checkpoint()).unwrap();
        runtime::write_checkpoint(&dir, "initial", &checkpoint).unwrap();
        let mut worker = Worker::spawn();
        let release = crate::worker::tests::fill_ordinary_queue(&mut worker);
        let mut artifacts = crate::profiles::ArtifactJobs::spawn(dir.clone());
        let mut devices = crate::devices::DeviceJobs::spawn(None, dir.clone()).unwrap();
        let mut control = OwnerControl {
            session: &mut session,
            worker: &mut worker,
            graphs: &mut graphs,
            artifacts: &mut artifacts,
            devices: &mut devices,
            directory: &dir,
            token: "queue",
            clock: &Instant::now(),
            live_binding: &Arc::new(std::sync::Mutex::new(None)),
            network_retirement: &mut None,
        };
        let result = control.execute(commit, Ingress::Local).unwrap();
        drop(release);
        assert_eq!(result.receipt.error.unwrap().code, ErrorCode::SourceBusy);
        assert_eq!(control.session.snapshot(), before);
        assert_eq!(control.session.graph_inspection().prepared, Some(prepared));
        assert!(control.graphs.ready.is_some());
        assert_eq!(
            runtime::read_checkpoint(&dir, "recheck").unwrap().unwrap(),
            checkpoint
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn activation() -> (Session, GraphActivationAck) {
        activation_at_revision(0)
    }
    fn activation_at_revision(revision: u64) -> (Session, GraphActivationAck) {
        let (session, ack, _) = activation_resources(revision, "fixture.wav", false);
        (session, ack)
    }
    fn activation_resources(
        revision: u64,
        path: &str,
        observe_backend: bool,
    ) -> (Session, GraphActivationAck, PreparedPipeline) {
        let mut session = Session::new_owner(
            ZoneId::new("main").unwrap(),
            OwnerId::new("owner").unwrap(),
            ControlLimits::default(),
        );
        if revision != 0 {
            let mut checkpoint = session.checkpoint();
            let restored_revision = revision.min(u64::MAX - 64);
            checkpoint.revision = restored_revision;
            session = Session::restore_owner(
                ZoneId::new("main").unwrap(),
                OwnerId::new("owner").unwrap(),
                ControlLimits::default(),
                checkpoint,
            )
            .unwrap();
            for index in 0..revision - restored_revision {
                let request = command(
                    &session,
                    &format!("startup-padding-{index}"),
                    Command::Mute { muted: true },
                );
                assert_eq!(
                    session.submit_graph(request, 0).status,
                    ReceiptStatus::Applied
                );
            }
        }
        session.enable_local_playback();
        let output = OutputConfiguration {
            backend: OutputBackend::Alsa,
            route: OutputRoute::System,
            endpoint: if observe_backend {
                format!(
                    "file:{},raw",
                    std::path::Path::new(path)
                        .with_file_name("output.pcm")
                        .display()
                )
            } else {
                "null".into()
            },
            device_id: DeviceId::new("null").unwrap(),
            profile_id: ProfileId::new("profile").unwrap(),
            period_frames: 64,
            buffer_frames: 256,
            volume_mode: VolumeMode::Software,
            fidelity: FidelityPolicy::CompatibleConversion,
        };
        for (id, payload) in [
            (
                "output",
                Command::OutputSelect {
                    output: output.clone(),
                },
            ),
            (
                "consent",
                Command::OutputConsent {
                    device_id: output.device_id.clone(),
                    profile_id: output.profile_id.clone(),
                },
            ),
            ("queue", Command::QueueAppend { path: path.into() }),
        ] {
            let request = command(&session, id, payload);
            assert_eq!(
                session.submit_graph(request, 1).status,
                ReceiptStatus::Applied
            );
        }
        let mut start = command(
            &session,
            "start",
            Command::Start {
                source: SourceKind::LocalFile,
                device_id: output.device_id.clone(),
                seekable: true,
                takeover: false,
            },
        );
        start.session_id = Some(SessionId::new("session").unwrap());
        assert_eq!(
            session.submit_graph(start, 2).status,
            ReceiptStatus::Accepted
        );
        let format =
            PcmFormat::new(48000, ChannelLayout::Stereo, PcmRepresentation::Signed16).unwrap();
        let backend = if observe_backend {
            let mut native =
                crate::output::open(&output, format, session.snapshot().epochs).unwrap();
            let observed = native.observation().unwrap();
            native.stop().unwrap();
            Some(observed)
        } else {
            None
        };
        let observation = PlaybackObservation {
            load: earph_core::session::PlaybackLoad::unsupported(),
            output_activity: None,
            processing: None,
            format,
            submitted_frames: 0,
            consumed_frames: None,
            backend_delay_frames: None,
            consumption_basis: "unit activation contract",
            source_entry_id: session.snapshot().active_entry_id.unwrap(),
            source_position_frames: 0,
            audible_entry_id: None,
            audible_source_position_frames: None,
            input_peak: None,
            output_peak: None,
            modified: false,
            backend,
        };
        session
            .advance(EngineEvent {
                epochs: session.snapshot().epochs,
                monotonic_ns: 3,
                kind: EngineEventKind::LocalPrepared {
                    observation: (observation.clone()).into(),
                },
            })
            .unwrap();
        let port = json!({"domain":"pcm","sample_rate_hz":48000,"channels":"stereo",
            "precision":"float64","max_quantum_frames":64});
        let graph: GraphDocument = serde_json::from_value(json!({"schema_version":1,
            "nodes":[{"id":"input","kind":{"kind":"input"},"format":port},
                {"id":"output","kind":{"kind":"output"},"format":port}],
            "edges":[{"from":"input","to":"output","from_port":0,"to_port":0}],"output":"output"}))
        .unwrap();
        let prepare = command(
            &session,
            "prepare",
            Command::GraphPrepare {
                graph: Arc::new(graph),
                processing: GraphProcessingRequest::Float64 {
                    output_representation: None,
                    quantization: QuantizationPolicy::RoundTiesAwaySaturateNoDither,
                },
            },
        );
        assert_eq!(
            session.submit_graph(prepare.clone(), 4).status,
            ReceiptStatus::Accepted
        );
        let mut service = GraphService::spawn(None).unwrap();
        let job = session.graph_job().unwrap();
        service
            .submit(
                job.clone(),
                session.snapshot(),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let result = loop {
            if let Some(result) = service.try_completion() {
                break result.result.unwrap();
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        };
        let preview = result.preview.clone();
        session
            .complete_graph_preparation(&prepare.request_id, &job.binding, 5, Ok(preview.clone()))
            .unwrap();
        let pipeline = result.pipeline.unwrap();
        drop(service);
        let prepared = session.graph_inspection().prepared.unwrap();
        let commit = command(
            &session,
            "commit",
            Command::GraphCommit {
                token: prepared.token,
                graph_hash: preview.graph_hash.clone(),
            },
        );
        assert_eq!(
            session.submit_graph(commit.clone(), 6).status,
            ReceiptStatus::Accepted
        );
        let mut observation = observation;
        observation.processing = Some(PlaybackProcessingObservation {
            streaming: None,
            source_boundary: None,
            graph_hash: preview.graph_hash.clone(),
            resident_bytes: preview.resources.pipeline_bytes,
            audio_payload_bytes: Some(0),
            failure_node: None,
            timing: earph_core::graph_control::PlaybackTiming::SameRate {
                latency_frames: 0,
                tail_frames: 0,
            },
            saturation_count: 0,
            graph_peak: None,
            prequantization_peak: None,
        });
        let acknowledgement = GraphActivationAck {
            source_total_frames: 48000,
            epochs: session.snapshot().epochs,
            request_id: commit.request_id,
            graph_hash: preview.graph_hash.clone(),
            activation_frame: 0,
            observation,
        };
        (session, acknowledgement, pipeline)
    }
    #[test]
    fn stale_acknowledgement_during_recovery_keeps_the_owner_and_stop_alive() {
        let (mut session, acknowledgement) = activation();
        session.fail_graph_activation(&acknowledgement.request_id, IO);
        assert!(session.graph_inspection().recovery_required);
        let stop = command(&session, "stop", Command::Stop);
        assert_eq!(
            session.submit_graph(stop.clone(), 7).status,
            ReceiptStatus::Accepted
        );
        let before = session.snapshot();
        reconcile_graph_activation(&mut session, acknowledgement, 8, |_| {
            panic!("stale ack must not persist")
        })
        .unwrap();
        assert_eq!(session.snapshot(), before);
        assert_eq!(
            session.submit_graph(stop, 9).status,
            ReceiptStatus::Accepted
        );
    }
    #[test]
    fn current_checkpoint_failure_still_requests_owner_shutdown_and_recovery() {
        let (mut session, acknowledgement) = activation();
        let error =
            reconcile_graph_activation(&mut session, acknowledgement, 7, |_| Err(IO)).unwrap_err();
        assert_eq!(error, IO);
        assert!(session.graph_inspection().recovery_required);
        assert_eq!(session.snapshot().transport, TransportState::Failed);
        assert!(!session.snapshot().output_consented);
    }
    #[test]
    fn current_terminal_completion_failure_still_requests_worker_stop() {
        let (mut session, acknowledgement) = activation_at_revision(u64::MAX - 8);
        for (now, id) in [(7, "first-mute"), (8, "last-mute")] {
            let mute = command(&session, id, Command::Mute { muted: true });
            assert_eq!(
                session.submit_graph(mute, now).status,
                ReceiptStatus::Applied
            );
        }
        assert_eq!(session.snapshot().revision, u64::MAX);
        let error = reconcile_graph_activation(&mut session, acknowledgement, 9, |_| {
            panic!("exhausted completion cannot persist");
        })
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::ResourceBudgetExceeded);
        assert!(session.graph_inspection().recovery_required);
        assert!(session.graph_activation().is_none());
    }
    #[test]
    fn rejected_safety_budget_cancels_the_matching_activation_and_worker() {
        use std::sync::atomic::Ordering;
        for payload in [
            Command::Mute { muted: true },
            Command::VolumeSilence,
            Command::VolumeFactoryDefaults,
            Command::VolumeCaps {
                software_millidecibels: -48000,
                hardware_millidecibels: None,
            },
        ] {
            let (mut session, acknowledgement) = activation();
            let mut worker = Worker::spawn();
            let cancel = Arc::new(AtomicBool::new(false));
            worker
                .send(Action::Start {
                    settings: Settings {
                        pcm_processing: session.has_pcm_processing(),
                        snapshot: session.snapshot(),
                        playing: false,
                    },
                    entries: vec![],
                    cancel: cancel.clone(),
                })
                .unwrap();
            let command = command(&session, "safety-budget", payload);
            let receipt = earph_core::control::Receipt {
                request_id: command.request_id.clone(),
                status: ReceiptStatus::Rejected,
                zone_id: session.snapshot().zone_id,
                session_id: session.snapshot().session_id,
                revision: session.snapshot().revision,
                epochs: session.snapshot().epochs,
                error: Some(EngineError::new(
                    ErrorCode::ResourceBudgetExceeded,
                    "test reserved event slot",
                )),
                result: None,
                activation_frame: None,
            };
            cancel_rejected_safety(&mut session, &worker, &command, &receipt);
            assert!(cancel.load(Ordering::Acquire));
            assert!(session.graph_activation().is_none());
            assert!(session.graph_inspection().recovery_required);
            assert_eq!(session.snapshot().transport, TransportState::Failed);
            assert_eq!(
                session.snapshot().error,
                Some(ErrorCode::ResourceBudgetExceeded)
            );
            assert_eq!(
                session
                    .events_since(0)
                    .events
                    .last()
                    .unwrap()
                    .request_id
                    .as_ref(),
                Some(&acknowledgement.request_id)
            );
        }
    }
    #[test]
    fn friendly_entry_seek_restores_the_checkpoint_on_worker_refusal_and_replays_it() {
        use earph_core::control::LocalSeekPosition;
        use std::os::unix::fs::DirBuilderExt;
        let (mut session, ack) = activation();
        reconcile_graph_activation(&mut session, ack, 7, |_| Ok(())).unwrap();
        let state = session.snapshot();
        let observed = state.observation.pcm().unwrap();
        let entry_id = observed.source_entry_id.clone();
        session
            .set_queue_preparation(
                state.epochs,
                &entry_id,
                earph_core::queue::PreparationStatus::Ready {
                    format: observed.format,
                    total_frames: 128,
                },
            )
            .unwrap();
        let seek = command(
            &session,
            "seek-unavailable-entry",
            Command::SeekEntry {
                entry_id,
                position: LocalSeekPosition::PcmFrames(1),
            },
        );
        let before = session.snapshot();
        // Keep the exact settled encoding. The live session only knows its semantic values.
        let prior = serde_json::to_vec_pretty(&session.checkpoint()).unwrap();
        let mut candidate = session.clone();
        assert_eq!(
            candidate.submit_graph(seek.clone(), 8).status,
            ReceiptStatus::Accepted
        );
        // This is also the exact checkpoint a crash can expose before a refused seek rolls back.
        let restored = Session::restore_owner(
            ZoneId::new("main").unwrap(),
            OwnerId::new("restarted").unwrap(),
            ControlLimits::default(),
            candidate.checkpoint(),
        )
        .unwrap()
        .snapshot();
        assert_eq!(restored.revision, before.revision + 1);
        assert!(restored.muted && !restored.output_consented && restored.session_id.is_none());
        assert_eq!(restored.decoded_position_frames, 0);
        assert!(restored.observation.local().is_none());
        let dir = std::env::temp_dir().join(format!(
            "entry-seek-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        runtime::write_checkpoint(&dir, "initial", &prior).unwrap();
        // The owner still has an A observation, but its actual worker has no such source.
        let mut graphs = GraphJobs::spawn(dir.clone()).unwrap();
        let mut artifacts = crate::profiles::ArtifactJobs::spawn(dir.clone());
        let mut devices = crate::devices::DeviceJobs::spawn(None, dir.clone()).unwrap();
        let mut worker = Worker::spawn();
        let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        let mut control = OwnerControl {
            session: &mut session,
            worker: &mut worker,
            graphs: &mut graphs,
            artifacts: &mut artifacts,
            devices: &mut devices,
            directory: &dir,
            token: "seek",
            clock: &clock,
            live_binding: &Arc::new(std::sync::Mutex::new(None)),
            network_retirement: &mut None,
        };
        let first = control.execute(seek.clone(), Ingress::Local).unwrap();
        assert!(first.persistence_error.is_none());
        assert_eq!(first.receipt.status, ReceiptStatus::Failed);
        assert_eq!(first.receipt.error.unwrap().code, ErrorCode::StaleSession);
        assert_eq!(
            control.execute(seek, Ingress::Local).unwrap().receipt,
            first.receipt
        );
        assert_eq!(control.session.snapshot(), before);
        assert_eq!(
            runtime::read_checkpoint(&dir, "recover").unwrap().unwrap(),
            prior
        );
    }

    #[test]
    fn ended_source_failure_settles_the_pending_reposition_receipt() {
        let (mut session, acknowledgement) = activation();
        reconcile_graph_activation(&mut session, acknowledgement, 7, |_| Ok(())).unwrap();
        let pause = command(&session, "pause-ended", Command::Pause);
        assert_eq!(
            session.submit_graph(pause.clone(), 8).status,
            ReceiptStatus::Accepted
        );
        let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        let epochs = session.snapshot().epochs;
        observation(
            &mut session,
            Event::Failed {
                epochs,
                token: None,
                error: EngineError::new(
                    ErrorCode::CapabilityUnsupported,
                    "source ended before reposition",
                ),
                observation: None,
            },
            &clock,
        )
        .unwrap();
        let replay = session.submit_graph(pause, monotonic(&clock) + 1);
        assert_eq!(replay.status, ReceiptStatus::Failed);
        assert_eq!(replay.error.unwrap().code, ErrorCode::CapabilityUnsupported);
        assert!(session.snapshot().operation.is_none());
    }
    fn terminal_token(
        session: &Session,
        origin: Epochs,
        observation: &PlaybackObservation,
    ) -> SourceTerminalToken {
        let snapshot = session.snapshot();
        SourceTerminalToken {
            owner_id: snapshot.owner_id,
            session_id: snapshot.session_id.unwrap(),
            origin_epochs: origin,
            graph_epoch: snapshot.graph_epoch,
            device_epoch: snapshot.device_epoch,
            final_entry_id: observation.source_entry_id.clone(),
        }
    }
    #[test]
    fn proven_native_completion_cancels_graph_commit_without_an_output_fault() {
        let (mut session, acknowledgement) = activation();
        let activation = session.graph_activation().unwrap();
        let mut commit = command(
            &session,
            "commit",
            Command::GraphCommit {
                token: activation.prepared.token.clone(),
                graph_hash: activation.prepared.preview.graph_hash.clone(),
            },
        );
        commit.expected_revision = Some(activation.previous_binding.expected_revision);
        let epochs = session.snapshot().epochs;
        let mut final_observation = acknowledgement.observation;
        final_observation.processing = None;
        final_observation.source_position_frames = 65;
        let token = terminal_token(
            &session,
            activation.previous_binding.epochs,
            &final_observation,
        );
        let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        let accepted = observation(
            &mut session,
            Event::Completed {
                epochs,
                token: token.clone(),
                observation: earph_core::session::LocalPlaybackObservation::from(
                    final_observation.clone(),
                ),
            },
            &clock,
        )
        .unwrap();
        assert_eq!(session.snapshot().transport, TransportState::Idle);
        assert!(session.snapshot().output_consented);
        assert!(!session.graph_inspection().recovery_required);
        assert!(session.graph_activation().is_none());
        assert_eq!(
            session.snapshot().observation.pcm().cloned().unwrap(),
            final_observation
        );
        assert_eq!(accepted, Some(token));
        let replay = session.submit_graph(commit, monotonic(&clock) + 1);
        assert_eq!(replay.status, ReceiptStatus::Failed);
        assert_eq!(replay.error.unwrap().code, ErrorCode::CapabilityUnsupported);
    }
    #[test]
    fn proven_completion_settles_pause_and_seek_without_revoking_consent() {
        for payload in [Command::Pause, Command::Seek { position_frames: 0 }] {
            let (mut session, acknowledgement) = activation();
            reconcile_graph_activation(&mut session, acknowledgement, 7, |_| Ok(())).unwrap();
            let before = session.snapshot();
            let final_observation = before.observation.pcm().cloned().unwrap();
            session
                .set_queue_preparation(
                    before.epochs,
                    &final_observation.source_entry_id,
                    earph_core::queue::PreparationStatus::Ready {
                        format: final_observation.format,
                        total_frames: 65,
                    },
                )
                .unwrap();
            let token = terminal_token(&session, before.epochs, &final_observation);
            let position = command(&session, "position-completed", payload);
            assert_eq!(
                session.submit_graph(position.clone(), 8).status,
                ReceiptStatus::Accepted
            );
            let epochs = session.snapshot().epochs;
            let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
            let accepted = observation(
                &mut session,
                Event::Completed {
                    epochs,
                    token: token.clone(),
                    observation: earph_core::session::LocalPlaybackObservation::from(
                        final_observation.clone(),
                    ),
                },
                &clock,
            )
            .unwrap();
            assert_eq!(accepted, Some(token));
            assert_eq!(session.snapshot().transport, TransportState::Idle);
            assert!(session.snapshot().output_consented);
            assert!(!session.graph_inspection().recovery_required);
            let replay = session.submit_graph(position, monotonic(&clock) + 1);
            assert_eq!(replay.status, ReceiptStatus::Failed);
            assert_eq!(replay.error.unwrap().code, ErrorCode::CapabilityUnsupported);
            assert!(session.snapshot().operation.is_none());
        }
    }
    #[test]
    fn a_stale_completion_does_not_acknowledge_or_discard_the_current_activation() {
        let (mut session, acknowledgement) = activation();
        let activation = session.graph_activation().unwrap();
        let observation_value = acknowledgement.observation;
        let token = terminal_token(
            &session,
            activation.previous_binding.epochs,
            &observation_value,
        );
        let before = session.snapshot();
        let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        let result = observation(
            &mut session,
            Event::Completed {
                epochs: activation.previous_binding.epochs,
                token,
                observation: earph_core::session::LocalPlaybackObservation::from(
                    observation_value.clone(),
                ),
            },
            &clock,
        );
        assert_eq!(result.unwrap_err().code, ErrorCode::StaleSession);
        assert_eq!(session.snapshot(), before);
        assert!(session.graph_activation().is_some());
    }
    #[test]
    fn proven_completion_at_revision_exhaustion_closes_the_source_and_retires_the_owner() {
        let (mut session, acknowledgement) = activation_at_revision(u64::MAX - 8);
        let activation = session.graph_activation().unwrap();
        for (now, id) in [(7, "first-mute"), (8, "last-mute")] {
            let mute = command(&session, id, Command::Mute { muted: true });
            assert_eq!(
                session.submit_graph(mute, now).status,
                ReceiptStatus::Applied
            );
        }
        assert_eq!(session.snapshot().revision, u64::MAX);
        let epochs = session.snapshot().epochs;
        let value = acknowledgement.observation;
        let token = terminal_token(&session, activation.previous_binding.epochs, &value);
        let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        assert_eq!(
            observation(
                &mut session,
                Event::Completed {
                    epochs,
                    token: token.clone(),
                    observation: earph_core::session::LocalPlaybackObservation::from(value.clone())
                },
                &clock
            )
            .unwrap(),
            Some(token)
        );
        assert_eq!(session.snapshot().revision, u64::MAX);
        assert_eq!(session.snapshot().transport, TransportState::Idle);
        assert_eq!(
            session.snapshot().error,
            Some(ErrorCode::ResourceBudgetExceeded)
        );
        assert!(session.shutdown_requested());
        assert!(session.snapshot().output_consented);
        assert!(!session.graph_inspection().recovery_required);
        assert!(session.graph_activation().is_none());
    }
    #[test]
    fn retained_pause_fault_settles_after_mute_advances_the_stream() {
        let (mut session, acknowledgement) = activation();
        reconcile_graph_activation(&mut session, acknowledgement, 7, |_| Ok(())).unwrap();
        let unmute = command(
            &session,
            "unmute-before-pause",
            Command::Mute { muted: false },
        );
        assert_eq!(
            session.submit_graph(unmute, 8).status,
            ReceiptStatus::Applied
        );
        let pause = command(&session, "pause-before-fault", Command::Pause);
        assert_eq!(
            session.submit_graph(pause.clone(), 9).status,
            ReceiptStatus::Accepted
        );
        let pause_epochs = session.snapshot().epochs;
        let value = session.snapshot().observation.pcm().cloned().unwrap();
        let token = terminal_token(&session, pause_epochs, &value);
        let mute = command(&session, "mute-during-pause", Command::Mute { muted: true });
        assert_eq!(
            session.submit_graph(mute, 10).status,
            ReceiptStatus::Applied
        );
        let epochs = session.snapshot().epochs;
        assert_eq!(epochs.stream, pause_epochs.stream + 1);
        let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        let fault = EngineError::new(ErrorCode::OutputFault, "native suspend failed");
        let before = session.snapshot();
        assert_eq!(
            observation(
                &mut session,
                Event::Failed {
                    epochs: pause_epochs,
                    token: Some(token.clone()),
                    error: fault,
                    observation: Some(earph_core::session::LocalPlaybackObservation::from(
                        value.clone()
                    ))
                },
                &clock
            )
            .unwrap_err()
            .code,
            ErrorCode::StaleSession
        );
        assert_eq!(session.snapshot(), before);
        let accepted = observation(
            &mut session,
            Event::Failed {
                epochs,
                token: Some(token.clone()),
                error: fault,
                observation: Some(earph_core::session::LocalPlaybackObservation::from(
                    value.clone(),
                )),
            },
            &clock,
        )
        .unwrap();
        assert_eq!(accepted, Some(token));
        assert_eq!(session.snapshot().transport, TransportState::Failed);
        assert!(session.snapshot().muted && !session.snapshot().output_consented);
        let replay = session.submit_graph(pause, monotonic(&clock) + 1);
        assert_eq!(replay.status, ReceiptStatus::Failed);
        assert_eq!(replay.error.unwrap().code, ErrorCode::OutputFault);
        assert!(session.snapshot().operation.is_none());
    }
    #[test]
    fn source_fault_settles_a_queued_graph_activation_with_one_failure_fact() {
        let (mut session, acknowledgement) = activation();
        let activation = session.graph_activation().unwrap();
        let token = terminal_token(
            &session,
            activation.previous_binding.epochs,
            &acknowledgement.observation,
        );
        let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        let cursor = session.snapshot().event_sequence;
        let epochs = session.snapshot().epochs;
        let accepted = observation(
            &mut session,
            Event::Failed {
                epochs,
                token: Some(token.clone()),
                error: EngineError::new(ErrorCode::OutputFault, "native output failed"),
                observation: Some(earph_core::session::LocalPlaybackObservation::from(
                    acknowledgement.observation,
                )),
            },
            &clock,
        )
        .unwrap();
        assert_eq!(accepted, Some(token));
        assert!(session.graph_activation().is_none());
        assert!(session.graph_inspection().recovery_required);
        assert!(!session.snapshot().output_consented);
        assert!(
            session
                .events_since(cursor)
                .events
                .iter()
                .any(|event| event.request_id.as_ref() == Some(&activation.request_id))
        );
    }
    #[test]
    fn a_failure_from_a_replaced_source_cannot_close_the_current_source() {
        let (mut session, acknowledgement) = activation();
        reconcile_graph_activation(&mut session, acknowledgement, 7, |_| Ok(())).unwrap();
        let value = session.snapshot().observation.pcm().cloned().unwrap();
        let token = terminal_token(&session, session.snapshot().epochs, &value);
        let stop = command(&session, "replace-stop", Command::Stop);
        assert_eq!(
            session.submit_graph(stop, 8).status,
            ReceiptStatus::Accepted
        );
        session
            .advance(EngineEvent {
                epochs: session.snapshot().epochs,
                monotonic_ns: 9,
                kind: EngineEventKind::LocalStopped { observation: None },
            })
            .unwrap();
        let mut start = command(
            &session,
            "replace-start",
            Command::Start {
                source: SourceKind::LocalFile,
                device_id: DeviceId::new("null").unwrap(),
                seekable: true,
                takeover: false,
            },
        );
        start.session_id = Some(SessionId::new("replacement-source").unwrap());
        assert_eq!(
            session.submit_graph(start, 10).status,
            ReceiptStatus::Accepted
        );
        let before = session.snapshot();
        let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        assert_eq!(
            observation(
                &mut session,
                Event::Failed {
                    epochs: before.epochs,
                    token: Some(token),
                    error: EngineError::new(ErrorCode::OutputFault, "old source fault"),
                    observation: Some(earph_core::session::LocalPlaybackObservation::from(
                        value.clone()
                    )),
                },
                &clock
            )
            .unwrap_err()
            .code,
            ErrorCode::StaleSession
        );
        assert_eq!(session.snapshot(), before);
    }
    #[test]
    #[cfg(target_os = "linux")]
    fn native_activation_recovers_readiness_from_the_reused_open_file() {
        use std::{fs, time::SystemTime};
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/activation-readiness")
            .join(format!(
                "{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("source.wav");
        let mut bytes = Vec::new();
        bytes.extend(b"RIFF");
        bytes.extend(296_u32.to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16_u32.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.extend(2_u16.to_le_bytes());
        bytes.extend(48000_u32.to_le_bytes());
        bytes.extend(192000_u32.to_le_bytes());
        bytes.extend(4_u16.to_le_bytes());
        bytes.extend(16_u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(260_u32.to_le_bytes());
        bytes.extend([0_u8; 260]);
        fs::write(&path, bytes).unwrap();
        let (mut session, _, pipeline) = activation_resources(0, path.to_str().unwrap(), true);
        let activation = session.graph_activation().unwrap();
        let mut settings = Settings {
            pcm_processing: session.has_pcm_processing(),
            snapshot: session.snapshot(),
            playing: false,
        };
        settings.snapshot.epochs = activation.previous_binding.epochs;
        let entries = session.queue_snapshot().entries;
        let id = entries[0].id.clone();
        let mut worker = Worker::spawn();
        worker
            .view
            .lock()
            .unwrap()
            .publish(session.queue_snapshot());
        worker
            .send(Action::Start {
                settings,
                entries,
                cancel: Arc::new(AtomicBool::new(false)),
            })
            .unwrap();
        let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        loop {
            let event = worker.events.recv_timeout(Duration::from_secs(5)).unwrap();
            if let Event::Failed { error, .. } = &event {
                panic!("real output preparation failed: {error:?}");
            }
            let ready = matches!(event, Event::Ready { .. });
            observation(&mut session, event, &clock).unwrap();
            if ready {
                break;
            }
        }
        assert!(matches!(
            session.queue_snapshot().entries[0].status,
            earph_core::queue::PreparationStatus::Unprepared
        ));
        worker
            .send(Action::ActivateGraph {
                settings: Settings {
                    pcm_processing: session.has_pcm_processing(),
                    snapshot: session.snapshot(),
                    playing: false,
                },
                activation,
                pipeline,
            })
            .unwrap();
        loop {
            let event = worker.events.recv_timeout(Duration::from_secs(5)).unwrap();
            if let Event::Failed { error, .. } = &event {
                panic!("real graph activation failed: {error:?}");
            }
            if let Event::GraphActivated(ack) = event {
                assert_eq!(ack.source_total_frames, 65);
                reconcile_graph_activation(&mut session, ack, monotonic(&clock), |staged| {
                    assert_eq!(staged.snapshot().active_entry_id.as_ref(), Some(&id));
                    assert!(matches!(
                        staged.queue_snapshot().entries[0].status,
                        earph_core::queue::PreparationStatus::Ready {
                            total_frames: 65,
                            ..
                        }
                    ));
                    Ok(())
                })
                .unwrap();
                break;
            }
            let before = session.snapshot();
            observation(&mut session, event, &clock).unwrap();
            assert_eq!(session.snapshot().active_entry_id, before.active_entry_id);
        }
        let seek = command(
            &session,
            "seek-reused-open-file",
            Command::Seek {
                position_frames: 64,
            },
        );
        assert_eq!(
            session.submit_graph(seek, monotonic(&clock)).status,
            ReceiptStatus::Accepted
        );
    }
    #[test]
    fn closing_owner_replays_both_superseded_native_stops_as_cancelled() {
        let (mut session, _) = activation_at_revision(0);
        let mut handoffs = stop_handoff::StopHandoffs::default();
        let mut stops = Vec::new();
        for (now, id) in [(8, "first-stop"), (9, "second-stop")] {
            let stop = command(&session, id, Command::Stop);
            let accepted = session.submit_graph(stop.clone(), now);
            assert_eq!(accepted.status, ReceiptStatus::Accepted);
            handoffs.observe_reply(&session, stop.clone(), &accepted, None);
            handoffs.refresh(&session);
            stops.push(stop);
        }
        let shutdown = command(&session, "closing-owner", Command::OwnerShutdown);
        assert_eq!(
            session.submit_graph(shutdown, 10).status,
            ReceiptStatus::Applied
        );
        handoffs.refresh(&session);
        let (requests, pending) = std::sync::mpsc::channel();
        let mut replies = Vec::new();
        for stop in stops {
            let expected = session.retained_stop_receipt(&stop).unwrap().clone();
            assert_eq!(expected.status, ReceiptStatus::Cancelled);
            assert_eq!(expected.error.unwrap().code, ErrorCode::OperationCancelled);
            let (reply, replayed) = std::sync::mpsc::sync_channel(1);
            let (written, delivery) = std::sync::mpsc::sync_channel(1);
            requests
                .send(ipc::Pending {
                    command: stop,
                    reply,
                    stop_written: Some(delivery),
                })
                .unwrap();
            written.send(()).unwrap();
            replies.push((replayed, expected));
        }
        drop(requests);
        handoffs.finish(&pending);
        for (replayed, expected) in replies {
            assert_eq!(replayed.recv().unwrap().unwrap(), expected);
        }
    }
    #[test]
    fn a_native_stop_fault_settles_stop_after_its_graph_acknowledgement_is_cancelled() {
        for revision in [0, u64::MAX - 7] {
            let (mut session, ack) = activation_at_revision(revision);
            let stop = command(
                &session,
                "stop-installed-unacknowledged-graph",
                Command::Stop,
            );
            assert_eq!(
                session.submit_graph(stop.clone(), 8).status,
                ReceiptStatus::Accepted
            );
            assert!(session.graph_activation().is_none());
            let mut handoff = stop_handoff::StopHandoffs::default();
            let accepted = session.retained_stop_receipt(&stop).unwrap().clone();
            handoff.observe_reply(&session, stop.clone(), &accepted, None);
            let before = session.snapshot();
            reconcile_graph_activation(&mut session, ack.clone(), 9, |_| {
                panic!("cancelled acknowledgement cannot persist")
            })
            .unwrap();
            assert_eq!(session.snapshot(), before);
            let snapshot = session.snapshot();
            let mut token = terminal_token(&session, ack.epochs, &ack.observation);
            token.graph_epoch = snapshot.graph_epoch + 1;
            let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
            let request = StopRequest {
                request_id: stop.request_id.clone(),
                settings: Settings {
                    pcm_processing: false,
                    snapshot,
                    playing: false,
                },
            };
            observation(
                &mut session,
                Event::StopFailed {
                    request: Box::new(request),
                    token,
                    error: EngineError::new(ErrorCode::OutputFault, "native Stop failed"),
                    observation: Some(earph_core::session::LocalPlaybackObservation::from(
                        ack.observation,
                    )),
                },
                &clock,
            )
            .unwrap();
            let expected = session.submit_graph(stop.clone(), monotonic(&clock) + 1);
            assert_eq!(expected.status, ReceiptStatus::Failed);
            // An unreconciled native fault keeps its exact failed receipt through shutdown.
            handoff.refresh(&session);
            let (requests, pending) = std::sync::mpsc::channel();
            let (reply, replayed) = std::sync::mpsc::sync_channel(1);
            let (written, delivery) = std::sync::mpsc::sync_channel(1);
            requests
                .send(ipc::Pending {
                    command: stop.clone(),
                    reply,
                    stop_written: Some(delivery),
                })
                .unwrap();
            drop(requests);
            written.send(()).unwrap();
            handoff.finish(&pending);
            assert_eq!(replayed.recv().unwrap().unwrap(), expected);

            assert!(!session.snapshot().output_consented);
            if revision != 0 {
                assert_eq!(session.snapshot().revision, u64::MAX);
                assert_eq!(session.snapshot().error, Some(ErrorCode::OutputFault));
                assert!(session.shutdown_requested());
            }
        }
    }
    #[test]
    fn stale_stop_fault_bindings_cannot_settle_an_unrelated_source_or_request() {
        for invalid in [
            "request",
            "owner",
            "captured_graph",
            "captured_epoch",
            "token_owner",
            "token_session",
            "token_device",
            "future_origin",
            "future_graph",
            "entry",
            "replacement",
        ] {
            let (mut session, ack) = activation();
            let stop = command(&session, "bound-stop", Command::Stop);
            assert_eq!(
                session.submit_graph(stop.clone(), 8).status,
                ReceiptStatus::Accepted
            );
            let snapshot = session.snapshot();
            let mut request = StopRequest {
                request_id: stop.request_id,
                settings: Settings {
                    pcm_processing: false,
                    snapshot: snapshot.clone(),
                    playing: false,
                },
            };
            let mut token = terminal_token(&session, ack.epochs, &ack.observation);
            let value = ack.observation;
            match invalid {
                "request" => request.request_id = RequestId::new("different-stop").unwrap(),
                "owner" => {
                    request.settings.snapshot.owner_id =
                        Some(OwnerId::new("another-owner").unwrap())
                }
                "captured_graph" => request.settings.snapshot.graph_epoch += 1,
                "captured_epoch" => request.settings.snapshot.epochs.stream -= 1,
                "token_owner" => token.owner_id = Some(OwnerId::new("another-owner").unwrap()),
                "token_session" => token.session_id = SessionId::new("another-session").unwrap(),
                "token_device" => token.device_epoch += 1,
                "future_origin" => token.origin_epochs.stream = snapshot.epochs.stream + 1,
                "future_graph" => token.graph_epoch = snapshot.graph_epoch + 2,
                "entry" => token.final_entry_id = QueueEntryId::new("different-entry").unwrap(),
                "replacement" => {
                    let mut start = command(
                        &session,
                        "replacement-before-old-stop-fault",
                        Command::Start {
                            source: SourceKind::LocalFile,
                            device_id: DeviceId::new("null").unwrap(),
                            seekable: true,
                            takeover: true,
                        },
                    );
                    start.session_id = Some(SessionId::new("replacement-stop-source").unwrap());
                    assert_eq!(
                        session.submit_graph(start, 9).status,
                        ReceiptStatus::Accepted
                    );
                }
                _ => unreachable!(),
            }
            let before = session.snapshot();
            let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
            assert_eq!(
                observation(
                    &mut session,
                    Event::StopFailed {
                        request: Box::new(request),
                        token,
                        error: EngineError::new(ErrorCode::OutputFault, "stale native Stop fault"),
                        observation: Some(earph_core::session::LocalPlaybackObservation::from(
                            value.clone()
                        ))
                    },
                    &clock
                )
                .unwrap_err()
                .code,
                ErrorCode::StaleSession,
                "{invalid}"
            );
            assert_eq!(session.snapshot(), before, "{invalid}");
        }
    }
    #[test]
    fn a_stop_failure_cannot_settle_a_pending_pause_with_the_same_request_id() {
        let (mut session, ack) = activation();
        reconcile_graph_activation(&mut session, ack.clone(), 7, |_| Ok(())).unwrap();
        let pause = command(&session, "pending-pause-not-stop", Command::Pause);
        assert_eq!(
            session.submit_graph(pause.clone(), 8).status,
            ReceiptStatus::Accepted
        );
        assert!(session.pending_local_stop_request().is_none());
        let snapshot = session.snapshot();
        let token = terminal_token(&session, snapshot.epochs, &ack.observation);
        let request = StopRequest {
            request_id: pause.request_id,
            settings: Settings {
                pcm_processing: false,
                snapshot: snapshot.clone(),
                playing: false,
            },
        };
        let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        assert!(
            observation(
                &mut session,
                Event::StopFailed {
                    request: Box::new(request),
                    token,
                    error: EngineError::new(ErrorCode::OutputFault, "not this operation"),
                    observation: None
                },
                &clock
            )
            .is_err()
        );
        assert_eq!(session.snapshot(), snapshot);
    }
    #[test]
    fn successful_stop_after_normal_eof_keeps_consent_and_its_applied_receipt() {
        let (mut session, ack) = activation();
        let stop = command(&session, "stop-after-native-finish", Command::Stop);
        assert_eq!(
            session.submit_graph(stop.clone(), 8).status,
            ReceiptStatus::Accepted
        );
        let snapshot = session.snapshot();
        let stale_token = terminal_token(&session, ack.epochs, &ack.observation);
        let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        observation(
            &mut session,
            Event::Stopped {
                epochs: snapshot.epochs,
                observation: Some(earph_core::session::LocalPlaybackObservation::from(
                    ack.observation.clone(),
                )),
            },
            &clock,
        )
        .unwrap();
        assert!(session.snapshot().output_consented);
        assert_eq!(session.snapshot().transport, TransportState::Idle);
        assert_eq!(
            session.submit_graph(stop, monotonic(&clock) + 1).status,
            ReceiptStatus::Applied
        );
        assert!(session.pending_local_stop_request().is_none());
        let before = session.snapshot();
        assert!(
            observation(
                &mut session,
                Event::Completed {
                    epochs: ack.epochs,
                    token: stale_token,
                    observation: earph_core::session::LocalPlaybackObservation::from(
                        ack.observation
                    )
                },
                &clock
            )
            .is_err()
        );
        assert_eq!(session.snapshot(), before);
    }
    #[test]
    #[cfg(target_os = "linux")]
    fn stop_cancelled_preparation_settles_without_revoking_consent() {
        let path = crate::worker::tests::owned_silence_waves(1).pop().unwrap();
        let (mut session, _, pipeline) = activation_resources(0, path.to_str().unwrap(), false);
        drop(pipeline);
        let origin = session.graph_activation().unwrap().previous_binding.epochs;
        let mut settings = Settings {
            pcm_processing: session.has_pcm_processing(),
            snapshot: session.snapshot(),
            playing: false,
        };
        settings.snapshot.epochs = origin;
        let stop = command(&session, "stop-before-output-opens", Command::Stop);
        assert_eq!(
            session.submit_graph(stop.clone(), 8).status,
            ReceiptStatus::Accepted
        );
        let mut worker = Worker::spawn();
        let entries = session.queue_snapshot().entries;
        worker
            .view
            .lock()
            .unwrap()
            .publish(session.queue_snapshot());
        worker
            .send(Action::Start {
                settings,
                entries,
                cancel: Arc::new(AtomicBool::new(true)),
            })
            .unwrap();
        let clock = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        let event = worker.events.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(
            event,
            Event::Failed {
                error: EngineError {
                    code: ErrorCode::OperationCancelled,
                    ..
                },
                ..
            }
        ));
        assert!(observation(&mut session, event, &clock).is_err());
        worker
            .send(Action::Stop(StopRequest {
                request_id: stop.request_id.clone(),
                settings: Settings {
                    pcm_processing: session.has_pcm_processing(),
                    snapshot: session.snapshot(),
                    playing: false,
                },
            }))
            .unwrap();
        let event = worker.events.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(event, Event::Stopped { .. }));
        observation(&mut session, event, &clock).unwrap();
        assert!(session.snapshot().output_consented);
        assert!(session.snapshot().error.is_none());
        assert_eq!(
            session.submit_graph(stop, monotonic(&clock)).status,
            ReceiptStatus::Applied
        );
    }
}
