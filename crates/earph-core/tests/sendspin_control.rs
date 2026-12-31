// ABOUTME: Tests the Sendspin player control surface through wire commands and source events.
// ABOUTME: Covers start admission, the unmute gate, event fencing, close handling, and restore.
use earph_core::{
    ErrorCode,
    control::{CommandEnvelope, ControlLimits, Receipt, ReceiptStatus, decode_command},
    ids::{OwnerId, ZoneId},
    sendspin_control::{SendspinUpstream, SendspinUpstreamCommand, SendspinUpstreamRequest},
    sendspin_source::{SendspinSourceEvent, SendspinSourceObservation, SendspinTransportPhase},
    session::{EngineEvent, EngineEventKind, Session, SessionCheckpoint, TransportState},
};
use serde_json::{Value, json};

const OWNER: &str = "sendspin-owner";

fn owner() -> Session {
    let mut session = Session::new_owner(
        ZoneId::new("main").unwrap(),
        OwnerId::new(OWNER).unwrap(),
        ControlLimits::default(),
    );
    session.enable_local_playback();
    session
}
fn configured() -> Session {
    let mut session = owner();
    session.enable_sendspin();
    session
}
/// Builds one wire command against the current revision and the given target session.
fn wire(session: &Session, id: &str, target: Option<&str>, payload: Value) -> CommandEnvelope {
    let bytes = serde_json::to_vec(&json!({
        "schema_version":1,"request_id":id,"zone_id":"main","owner_id":OWNER,
        "session_id":target,"expected_revision":session.snapshot().revision,"payload":payload
    }))
    .unwrap();
    decode_command(&bytes, &ControlLimits::default()).unwrap()
}
fn submit(session: &mut Session, id: &str, target: Option<&str>, payload: Value) -> Receipt {
    let command = wire(session, id, target, payload);
    session.submit(command)
}
fn applied(session: &mut Session, id: &str, target: Option<&str>, payload: Value) {
    let receipt = submit(session, id, target, payload);
    assert_eq!(receipt.status, ReceiptStatus::Applied, "{id}: {receipt:?}");
}
fn rejected(
    session: &mut Session,
    id: &str,
    target: Option<&str>,
    payload: Value,
    code: ErrorCode,
) {
    let before = session.snapshot();
    let receipt = submit(session, id, target, payload);
    assert_eq!(receipt.status, ReceiptStatus::Rejected, "{id}");
    assert_eq!(receipt.error.map(|error| error.code), Some(code), "{id}");
    assert_eq!(session.snapshot(), before, "{id} must change no state");
}
fn output() -> Value {
    json!({"method":"output.select","output":{
        "backend":"alsa","route":"system","endpoint":"capture","device_id":"dac",
        "profile_id":"profile","period_frames":64,"buffer_frames":256,
        "volume_mode":"software","fidelity":"compatible_conversion"}})
}
fn consent() -> Value {
    json!({"method":"output.consent","device_id":"dac","profile_id":"profile"})
}
fn start() -> Value {
    json!({"method":"sources.sendspin.start","device_id":"dac"})
}
fn takeover_start() -> Value {
    json!({"method":"sources.sendspin.start","device_id":"dac","takeover":true})
}
fn local_start(takeover: bool) -> Value {
    json!({"method":"sessions.start","source":"local_file","device_id":"dac","takeover":takeover,"seekable":true})
}
/// Returns a configured owner with an approved output, and its accepted Sendspin start.
fn started_by() -> (Session, CommandEnvelope) {
    started_with(start())
}
/// A session whose start asked for the controller role, which carries upstream commands.
fn controlled() -> Session {
    started_with(json!({"method":"sources.sendspin.start","device_id":"dac","controller":true})).0
}
fn started_with(start: Value) -> (Session, CommandEnvelope) {
    let mut session = configured();
    applied(&mut session, "select", None, output());
    applied(&mut session, "consent", None, consent());
    applied(
        &mut session,
        "append",
        None,
        json!({"method":"queue.append","path":"/music/track.flac"}),
    );
    let command = wire(&session, "start", Some("player-1"), start);
    let receipt = session.submit(command.clone());
    assert_eq!(receipt.status, ReceiptStatus::Accepted, "{receipt:?}");
    (session, command)
}
fn started() -> Session {
    started_by().0
}
fn sendspin(session: &mut Session, id: &str) -> Value {
    let receipt = submit(session, id, None, json!({"method":"sources.sendspin.get"}));
    assert_eq!(receipt.status, ReceiptStatus::Applied);
    serde_json::to_value(receipt).unwrap()["result"].clone()
}
/// Delivers one source event that carries the current connection's fences.
fn report(
    session: &mut Session,
    phase: SendspinTransportPhase,
    frames: u64,
    error: Option<ErrorCode>,
) {
    let connection = session.sendspin_connection().unwrap();
    let now = session.snapshot().monotonic_ns + 1;
    session
        .advance_sendspin(
            connection.generation,
            SendspinSourceEvent {
                epochs: connection.epochs,
                observation: SendspinSourceObservation::new(phase, frames),
                error,
            },
            now,
        )
        .unwrap();
}

#[test]
fn graph_jobs_require_a_live_matching_format_and_respect_strict_fidelity() {
    use earph_core::{
        audio::{ChannelLayout, PcmFormat, PcmRepresentation},
        network_source::SourceFormatFact,
    };
    let format = PcmFormat::new(48000, ChannelLayout::Stereo, PcmRepresentation::Signed16).unwrap();
    let port = json!({"domain":"pcm","sample_rate_hz":48000,"channels":"stereo",
        "precision":"float64","max_quantum_frames":64});
    let validate = json!({"method":"graph.validate","graph":{"schema_version":1,
        "nodes":[{"id":"in","kind":{"kind":"input"},"format":port},
            {"id":"out","kind":{"kind":"output"},"format":port}],
        "edges":[{"from":"in","to":"out","from_port":0,"to_port":0}],"output":"out"},
        "processing":{"kind":"float64","quantization":"round_ties_away_saturate_no_dither"}});
    for fidelity in ["compatible_conversion", "strict_preservation"] {
        let mut session = configured();
        let mut route = output();
        route["output"]["fidelity"] = json!(fidelity);
        applied(&mut session, "output", None, route);
        applied(&mut session, "consent", None, consent());
        assert_eq!(
            submit(&mut session, "start", Some("player-1"), start()).status,
            ReceiptStatus::Accepted
        );
        let connection = session.sendspin_connection().unwrap();
        let mut observed = SendspinSourceObservation::new(SendspinTransportPhase::Streaming, 128);
        observed.received_format = SourceFormatFact::known(format);
        let event = |observation| SendspinSourceEvent {
            epochs: connection.epochs,
            observation,
            error: None,
        };
        session
            .advance_sendspin(connection.generation, event(observed), 1)
            .unwrap();
        assert_eq!(
            submit(
                &mut session,
                "unknown-output",
                Some("player-1"),
                validate.clone()
            )
            .status,
            ReceiptStatus::Rejected
        );
        observed.output_format = SourceFormatFact::known(
            PcmFormat::new(48000, ChannelLayout::Stereo, PcmRepresentation::Signed24).unwrap(),
        );
        session
            .advance_sendspin(connection.generation, event(observed), 2)
            .unwrap();
        assert_eq!(
            submit(
                &mut session,
                "mismatched-output",
                Some("player-1"),
                validate.clone()
            )
            .status,
            ReceiptStatus::Rejected
        );
        observed.output_format = SourceFormatFact::known(format);
        session
            .advance_sendspin(connection.generation, event(observed), 3)
            .unwrap();
        let mut prepare = validate.clone();
        prepare["method"] = json!("graph.prepare");
        let mut preparing = session.clone();
        let preparation = submit(&mut preparing, "prepare", Some("player-1"), prepare);
        if fidelity == "strict_preservation" {
            assert_eq!(
                preparation.error.unwrap().code,
                ErrorCode::FidelityPolicyConflict
            );
        } else {
            assert_eq!(preparation.status, ReceiptStatus::Accepted);
            assert!(!preparing.graph_job().unwrap().validate_only);
            assert!(preparing.graph_inspection().active.is_none());
        }
        let result = submit(&mut session, "validate", Some("player-1"), validate.clone());
        if fidelity == "strict_preservation" {
            assert_eq!(
                result.error.unwrap().code,
                ErrorCode::FidelityPolicyConflict
            );
        } else {
            assert_eq!(result.status, ReceiptStatus::Accepted, "{result:?}");
            assert!(session.graph_job().unwrap().validate_only);
        }
        assert!(session.graph_inspection().prepared.is_none());
        assert!(session.graph_inspection().active.is_none());
    }
}

#[test]
fn start_requires_a_configured_owner_an_approved_matching_output_and_no_pipeline() {
    let mut bare = owner();
    applied(&mut bare, "select", None, output());
    applied(&mut bare, "consent", None, consent());
    rejected(
        &mut bare,
        "unconfigured",
        Some("player-1"),
        start(),
        ErrorCode::CapabilityUnsupported,
    );
    let capabilities = |session: &mut Session| {
        let receipt = submit(session, "caps", None, json!({"method":"capabilities.get"}));
        serde_json::to_value(receipt).unwrap()["result"]["value"]["sources"].clone()
    };
    assert_eq!(capabilities(&mut bare), json!(["local_file"]));

    let mut session = configured();
    assert_eq!(
        capabilities(&mut session),
        json!(["local_file", "sendspin"])
    );
    rejected(
        &mut session,
        "no-output",
        Some("player-1"),
        start(),
        ErrorCode::SafetyPolicyBlocked,
    );
    applied(&mut session, "select", None, output());
    rejected(
        &mut session,
        "no-consent",
        Some("player-1"),
        start(),
        ErrorCode::SafetyPolicyBlocked,
    );
    applied(&mut session, "consent", None, consent());
    rejected(
        &mut session,
        "other-device",
        Some("player-1"),
        json!({"method":"sources.sendspin.start","device_id":"other"}),
        ErrorCode::StaleSession,
    );
    rejected(
        &mut session,
        "no-session-id",
        None,
        start(),
        ErrorCode::StaleSession,
    );

    let port = json!({"domain":"pcm","sample_rate_hz":48000,"channels":"stereo","precision":"signed16","max_quantum_frames":64});
    let mut checkpoint = session.checkpoint();
    checkpoint.graph_intent = Some(std::sync::Arc::new(
        serde_json::from_value(json!({
            "graph":{"schema_version":1,"output":"out","nodes":[
                {"id":"in","kind":{"kind":"input"},"format":port},
                {"id":"out","kind":{"kind":"output"},"format":port}],
                "edges":[{"from":"in","to":"out","from_port":0,"to_port":0}]},
            "processing":{"kind":"integer_bypass"}
        }))
        .unwrap(),
    ));
    let mut piped = Session::restore_owner(
        ZoneId::new("main").unwrap(),
        OwnerId::new(OWNER).unwrap(),
        ControlLimits::default(),
        checkpoint,
    )
    .unwrap();
    piped.enable_local_playback();
    piped.enable_sendspin();
    applied(&mut piped, "consent", None, consent());
    rejected(
        &mut piped,
        "pipeline",
        Some("player-1"),
        start(),
        ErrorCode::FidelityPolicyConflict,
    );
}

#[test]
fn an_accepted_start_owns_a_muted_preparing_session_and_refuses_a_second_start() {
    let mut session = started();
    let state = session.snapshot();
    assert_eq!(
        state.session_id.as_ref().map(|id| id.as_str()),
        Some("player-1")
    );
    assert_eq!(
        serde_json::to_value(&state).unwrap()["source"],
        json!("sendspin")
    );
    assert_eq!(state.transport, TransportState::Preparing);
    assert!(state.muted);
    assert!(!state.seekable);
    assert_eq!(state.audible_position_frames, None);
    let view = sendspin(&mut session, "get-connecting");
    assert_eq!(view["kind"], "sendspin");
    assert_eq!(view["value"]["phase"], "connecting");
    assert_eq!(view["value"]["connection_generation"], 1);
    rejected(
        &mut session,
        "second",
        Some("player-2"),
        start(),
        ErrorCode::SourceBusy,
    );
    // One server serves this source, so a second connection cannot take over the first.
    rejected(
        &mut session,
        "second-takeover",
        Some("player-2"),
        takeover_start(),
        ErrorCode::SourceBusy,
    );
}

#[test]
fn audible_join_releases_only_startup_mute_when_the_first_connection_prepares() {
    let mut join = start();
    join["listener_keep_muted"] = json!(false);
    let (mut session, _) = started_with(join.clone());
    let gain = session.snapshot().software_gain_db;
    report(&mut session, SendspinTransportPhase::Preparing, 0, None);
    assert!(session.snapshot().muted);
    report(
        &mut session,
        SendspinTransportPhase::AwaitingStream,
        0,
        None,
    );
    assert!(!session.snapshot().muted);
    assert_eq!(session.snapshot().software_gain_db, gain);

    for (id, action) in [
        ("listener", json!({"method":"mute.set","muted":true})),
        ("zero", json!({"method":"volume.silence"})),
        (
            "caps",
            json!({"method":"volume.caps.set","software_millidecibels":-55000,"hardware_millidecibels":null}),
        ),
    ] {
        let (mut session, _) = started_with(join.clone());
        applied(&mut session, id, Some("player-1"), action);
        report(
            &mut session,
            SendspinTransportPhase::AwaitingStream,
            0,
            None,
        );
        report(&mut session, SendspinTransportPhase::Streaming, 0, None);
        assert!(session.snapshot().muted, "{id}");
    }

    let (mut session, _) = started_with(join.clone());
    report(&mut session, SendspinTransportPhase::Reconnecting, 0, None);
    report(
        &mut session,
        SendspinTransportPhase::AwaitingStream,
        0,
        None,
    );
    assert!(session.snapshot().muted);

    join["listener_keep_muted"] = json!(true);
    let (mut session, _) = started_with(join);
    report(&mut session, SendspinTransportPhase::Streaming, 0, None);
    assert!(session.snapshot().muted);
    assert_eq!(
        serde_json::to_value(session.snapshot()).unwrap()["listener_muted"],
        true
    );
}

#[test]
fn audible_join_obeys_an_existing_mute_and_fixed_output_policy() {
    for (mode, muted) in [("software", true), ("fixed", false)] {
        let mut session = configured();
        let mut route = output();
        route["output"]["volume_mode"] = json!(mode);
        applied(&mut session, "output", None, route);
        applied(&mut session, "consent", None, consent());
        if muted {
            applied(
                &mut session,
                "listener-mute",
                None,
                json!({"method":"mute.set","muted":true}),
            );
        }
        let mut join = start();
        join["listener_keep_muted"] = json!(false);
        assert_eq!(
            submit(&mut session, "join", Some("player-1"), join).status,
            ReceiptStatus::Accepted
        );
        report(
            &mut session,
            SendspinTransportPhase::AwaitingStream,
            0,
            None,
        );
        assert!(session.snapshot().muted, "{mode}");
        assert_eq!(session.snapshot().listener_muted, muted);
    }
}

#[test]
fn stopped_or_failed_audible_join_cannot_unmute_its_replacement() {
    for stop in [true, false] {
        let mut join = start();
        join["listener_keep_muted"] = json!(false);
        let (mut session, _) = started_with(join);
        let retired = session.sendspin_connection().unwrap();
        if stop {
            applied(
                &mut session,
                "stop",
                Some("player-1"),
                json!({"method":"sessions.stop"}),
            );
        } else {
            report(
                &mut session,
                SendspinTransportPhase::Closed,
                0,
                Some(ErrorCode::AuthDenied),
            );
        }
        let now = session.snapshot().monotonic_ns + 1;
        session
            .complete_sendspin_retirement(retired.generation, now)
            .unwrap();
        assert_eq!(
            submit(&mut session, "new-start", Some("player-2"), start()).status,
            ReceiptStatus::Accepted
        );
        let stale = SendspinSourceEvent {
            epochs: retired.epochs,
            observation: SendspinSourceObservation::new(SendspinTransportPhase::AwaitingStream, 0),
            error: None,
        };
        assert!(
            session
                .advance_sendspin(retired.generation, stale, now + 1)
                .is_err()
        );
        report(&mut session, SendspinTransportPhase::Streaming, 0, None);
        assert!(session.snapshot().muted);
    }
}

#[test]
fn unmute_waits_for_the_prepared_source_and_respects_the_volume_cap() {
    let mut session = started();
    let unmute = json!({"method":"mute.set","muted":false});
    rejected(
        &mut session,
        "early",
        Some("player-1"),
        unmute.clone(),
        ErrorCode::SafetyPolicyBlocked,
    );
    report(&mut session, SendspinTransportPhase::Preparing, 0, None);
    rejected(
        &mut session,
        "output-open",
        Some("player-1"),
        unmute.clone(),
        ErrorCode::SafetyPolicyBlocked,
    );
    report(
        &mut session,
        SendspinTransportPhase::AwaitingStream,
        0,
        None,
    );
    assert_eq!(session.snapshot().transport, TransportState::Buffering);
    assert!(session.snapshot().muted, "preparing never unmutes");
    assert_eq!(session.snapshot().operation, None, "the start settled");
    applied(
        &mut session,
        "caps",
        Some("player-1"),
        json!({"method":"volume.caps.set","software_millidecibels":-20000,"hardware_millidecibels":null}),
    );
    rejected(
        &mut session,
        "loud",
        Some("player-1"),
        json!({"method":"volume.set","millidecibels":-10000,"ramp_frames":0}),
        ErrorCode::SafetyPolicyBlocked,
    );
    applied(&mut session, "unmute", Some("player-1"), unmute);
    assert!(!session.snapshot().muted);
}

#[test]
fn server_streams_move_transport_inside_the_session_without_new_epochs_or_authority() {
    let mut session = started();
    report(
        &mut session,
        SendspinTransportPhase::AwaitingStream,
        0,
        None,
    );
    let before = session.snapshot();
    report(&mut session, SendspinTransportPhase::Streaming, 0, None);
    let playing = session.snapshot();
    assert_eq!(playing.transport, TransportState::Playing);
    report(
        &mut session,
        SendspinTransportPhase::AwaitingStream,
        4800,
        None,
    );
    let after = session.snapshot();
    assert_eq!(after.transport, TransportState::Buffering);
    for state in [&playing, &after] {
        assert_eq!(state.epochs, before.epochs);
        assert_eq!(state.session_id, before.session_id);
        assert!(state.muted, "the server never unmutes");
        assert_eq!(state.software_gain_db, before.software_gain_db);
        assert_eq!(state.audible_position_frames, None);
    }
    for method in ["signal_path.get", "metrics.get"] {
        applied(&mut session, method, None, json!({"method":method}));
    }
    let value = serde_json::to_value(&after).unwrap();
    // No chunk was scheduled, so the whole block is the unanchored, unqualified observation.
    let waiting = SendspinSourceObservation::new(SendspinTransportPhase::AwaitingStream, 4800);
    assert_eq!(
        value["sendspin_playback"],
        serde_json::to_value(waiting).unwrap()
    );
    assert_eq!(
        value["sendspin_playback"]["timing"]["qualification"],
        "unqualified"
    );
    assert_eq!(
        sendspin(&mut session, "get-waiting")["value"]["phase"],
        "awaiting_stream"
    );
}

#[test]
fn stale_source_events_change_nothing() {
    let mut session = started();
    let connection = session.sendspin_connection().unwrap();
    let event = |epochs| SendspinSourceEvent {
        epochs,
        observation: SendspinSourceObservation::new(SendspinTransportPhase::Streaming, 0),
        error: None,
    };
    let before = session.snapshot();
    let mut old_session = connection.epochs;
    old_session.session -= 1;
    let mut old_stream = connection.epochs;
    old_stream.stream += 1;
    for (generation, epochs) in [
        (connection.generation + 1, connection.epochs),
        (connection.generation, old_session),
        (connection.generation, old_stream),
    ] {
        let error = session
            .advance_sendspin(generation, event(epochs), before.monotonic_ns + 1)
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::StaleSession);
        assert_eq!(session.snapshot(), before);
    }
    // A stopped session no longer accepts events from its own source.
    applied(
        &mut session,
        "stop",
        Some("player-1"),
        json!({"method":"sessions.stop"}),
    );
    let stopped = session.snapshot();
    session
        .advance_sendspin(
            connection.generation,
            event(connection.epochs),
            stopped.monotonic_ns + 1,
        )
        .unwrap_err();
    assert_eq!(session.snapshot(), stopped);
    assert!(
        session.sendspin_connection().is_none(),
        "a stopped session owns no connection"
    );
}

#[test]
fn stop_clears_the_session_and_blocks_a_new_start_until_retirement() {
    let mut session = started();
    report(&mut session, SendspinTransportPhase::Streaming, 960, None);
    let generation = session.sendspin_connection().unwrap().generation;
    applied(
        &mut session,
        "stop",
        Some("player-1"),
        json!({"method":"sessions.stop"}),
    );
    let state = session.snapshot();
    assert_eq!(state.session_id, None);
    assert_eq!(state.source, None);
    assert_eq!(state.transport, TransportState::Idle);
    assert!(state.muted);
    assert_eq!(state.error, None);
    assert_eq!(
        sendspin(&mut session, "closing")["value"]["phase"],
        "closing"
    );
    assert_eq!(session.retiring_sendspin_connection(), Some(generation));
    rejected(
        &mut session,
        "too-soon",
        Some("player-2"),
        start(),
        ErrorCode::SourceBusy,
    );
    session
        .complete_sendspin_retirement(generation + 1, state.monotonic_ns + 1)
        .unwrap_err();
    session
        .complete_sendspin_retirement(generation, state.monotonic_ns + 1)
        .unwrap();
    assert_eq!(
        sendspin(&mut session, "idle")["value"]["phase"],
        "disconnected"
    );
    let receipt = submit(&mut session, "again", Some("player-2"), start());
    assert_eq!(receipt.status, ReceiptStatus::Accepted);
    assert_eq!(
        session.sendspin_connection().unwrap().generation,
        generation + 1
    );
}

#[test]
fn a_clean_close_clears_the_session_and_a_failed_close_fails_it() {
    let mut session = started();
    report(
        &mut session,
        SendspinTransportPhase::AwaitingStream,
        0,
        None,
    );
    let epochs = session.snapshot().epochs;
    report(&mut session, SendspinTransportPhase::Closed, 480, None);
    let state = session.snapshot();
    assert_eq!(
        (state.session_id.clone(), state.source, state.error),
        (None, None, None)
    );
    assert_eq!(state.transport, TransportState::Idle);
    assert!(state.muted);
    assert_eq!(state.epochs.session, epochs.session);
    assert_eq!(state.epochs.stream, epochs.stream + 1);
    assert_eq!(
        sendspin(&mut session, "closing")["value"]["phase"],
        "closing"
    );

    let (mut session, command) = started_by();
    report(
        &mut session,
        SendspinTransportPhase::Closed,
        0,
        Some(ErrorCode::AuthDenied),
    );
    let state = session.snapshot();
    assert_eq!(state.transport, TransportState::Failed);
    assert_eq!(state.error, Some(ErrorCode::AuthDenied));
    assert_eq!((state.session_id.clone(), state.source), (None, None));
    assert!(state.muted);
    assert!(
        state.output_consented,
        "a denied server keeps output consent"
    );
    let replay = session.submit(command);
    assert_eq!(
        replay.status,
        ReceiptStatus::Failed,
        "the start receipt fails"
    );
    assert_eq!(
        replay.error.map(|error| error.code),
        Some(ErrorCode::AuthDenied)
    );
    assert_eq!(
        sendspin(&mut session, "failed")["value"]["error"],
        "AUTH_DENIED"
    );

    let mut session = started();
    report(
        &mut session,
        SendspinTransportPhase::Closed,
        0,
        Some(ErrorCode::OutputFault),
    );
    assert!(
        !session.snapshot().output_consented,
        "an output fault revokes consent"
    );
}

#[test]
fn resume_and_seek_are_rejected_while_mute_and_volume_still_apply() {
    let mut session = started();
    report(&mut session, SendspinTransportPhase::Streaming, 0, None);
    for (id, payload) in [
        ("resume", json!({"method":"sessions.resume"})),
        (
            "seek",
            json!({"method":"sessions.seek","position_frames":0}),
        ),
    ] {
        rejected(
            &mut session,
            id,
            Some("player-1"),
            payload,
            ErrorCode::CapabilityUnsupported,
        );
    }
    applied(
        &mut session,
        "volume",
        Some("player-1"),
        json!({"method":"volume.set","millidecibels":-30000,"ramp_frames":0}),
    );
    applied(
        &mut session,
        "unmute",
        Some("player-1"),
        json!({"method":"mute.set","muted":false}),
    );
    applied(
        &mut session,
        "mute",
        Some("player-1"),
        json!({"method":"mute.set","muted":true}),
    );
    assert_eq!(session.snapshot().transport, TransportState::Playing);
    applied(
        &mut session,
        "shutdown",
        Some("player-1"),
        json!({"method":"owner.shutdown"}),
    );
    let state = session.snapshot();
    assert!(state.shutdown_requested);
    assert_eq!((state.session_id.clone(), state.source), (None, None));
    assert!(session.sendspin_connection().is_none());
}

#[test]
fn a_restored_owner_has_no_sendspin_session_and_a_disconnected_source() {
    let mut session = started();
    report(&mut session, SendspinTransportPhase::Streaming, 0, None);
    let checkpoint: SessionCheckpoint =
        serde_json::from_slice(&serde_json::to_vec(&session.checkpoint()).unwrap()).unwrap();
    let mut restored = Session::restore_owner(
        ZoneId::new("main").unwrap(),
        OwnerId::new(OWNER).unwrap(),
        ControlLimits::default(),
        checkpoint,
    )
    .unwrap();
    restored.enable_local_playback();
    restored.enable_sendspin();
    let state = restored.snapshot();
    assert_eq!((state.session_id.clone(), state.source), (None, None));
    assert!(state.muted);
    assert!(
        serde_json::to_value(&state)
            .unwrap()
            .get("sendspin_playback")
            .is_none()
    );
    let view = sendspin(&mut restored, "restored");
    assert_eq!(view["value"]["phase"], "disconnected");
    assert_eq!(view["value"]["configured"], true);
    assert!(restored.sendspin_connection().is_none());
}

/// The worker's own closed observation arrives after Core released the session, so Core refuses it.
#[test]
fn a_stopped_stream_reports_a_closed_source_without_an_anchor() {
    use earph_core::sendspin_source::{SendspinMeter, SendspinTiming};
    let mut session = started();
    report(&mut session, SendspinTransportPhase::Streaming, 960, None);
    let generation = session.sendspin_connection().unwrap().generation;
    let mut streaming = SendspinSourceObservation::new(SendspinTransportPhase::Streaming, 4800);
    streaming.meter = Some(SendspinMeter {
        bands_dbfs: [-35; 40],
        rms_dbfs: [-20; 2],
        peak_dbfs: [-17; 2],
    });
    streaming.timing = SendspinTiming {
        anchored: true,
        start_error_us: Some(-40),
        last_error_us: Some(125),
        max_abs_error_us: 125,
        inserted_silence_frames: 480,
        ..SendspinTiming::UNANCHORED
    };
    session.observe_sendspin(generation, streaming).unwrap();
    applied(
        &mut session,
        "stop",
        Some("player-1"),
        json!({"method":"sessions.stop"}),
    );
    let playback = serde_json::to_value(session.snapshot()).unwrap()["sendspin_playback"].clone();
    assert_eq!(playback["phase"], "closed");
    assert!(playback.get("meter").is_none());
    assert_eq!(playback["timing"]["anchored"], false);
    assert_eq!(playback["timing"]["start_error_us"], Value::Null);
    // Cumulative facts stay readable.
    assert_eq!(playback["submitted_frames"], 4800);
    assert_eq!(playback["timing"]["last_error_us"], 125);
    assert_eq!(playback["timing"]["inserted_silence_frames"], 480);
}

#[test]
fn pause_ends_a_streaming_session_like_stop() {
    let mut session = started();
    report(
        &mut session,
        SendspinTransportPhase::AwaitingStream,
        0,
        None,
    );
    applied(
        &mut session,
        "unmute",
        Some("player-1"),
        json!({"method":"mute.set","muted":false}),
    );
    report(&mut session, SendspinTransportPhase::Streaming, 960, None);
    let before = session.snapshot();
    let generation = session.sendspin_connection().unwrap().generation;
    let pause = json!({"method":"sessions.pause"});
    // Pause keeps its ordinary fences: the exact session and the exact revision.
    rejected(
        &mut session,
        "other-session",
        Some("player-9"),
        pause.clone(),
        ErrorCode::StaleSession,
    );
    let mut stale = wire(&session, "old-revision", Some("player-1"), pause.clone());
    stale.expected_revision = Some(before.revision - 1);
    let receipt = session.submit(stale);
    assert_eq!(
        receipt.error.map(|error| error.code),
        Some(ErrorCode::StaleRevision)
    );
    assert_eq!(session.snapshot(), before);
    applied(&mut session, "pause", Some("player-1"), pause);
    let state = session.snapshot();
    assert_eq!((state.session_id.clone(), state.source), (None, None));
    assert_eq!(state.transport, TransportState::Idle);
    assert!(state.muted);
    assert_eq!(state.error, None);
    assert_eq!(state.epochs.session, before.epochs.session);
    assert_eq!(state.epochs.stream, before.epochs.stream + 1);
    assert!(session.sendspin_connection().is_none());
    assert_eq!(session.retiring_sendspin_connection(), Some(generation));
    assert_eq!(
        sendspin(&mut session, "closing")["value"]["phase"],
        "closing"
    );
}

#[test]
fn the_credential_recovery_fact_latches_until_the_owner_restarts() {
    let mut session = started();
    assert_eq!(
        sendspin(&mut session, "clear")["value"]["credential_recovery_required"],
        false
    );
    let revision = session.snapshot().revision;
    session.require_sendspin_credential_recovery();
    assert_eq!(session.snapshot().revision, revision);
    report(
        &mut session,
        SendspinTransportPhase::Closed,
        0,
        Some(ErrorCode::AuthDenied),
    );
    assert_eq!(
        sendspin(&mut session, "latched")["value"]["credential_recovery_required"],
        true
    );
    let checkpoint: SessionCheckpoint =
        serde_json::from_slice(&serde_json::to_vec(&session.checkpoint()).unwrap()).unwrap();
    let mut restored = Session::restore_owner(
        ZoneId::new("main").unwrap(),
        OwnerId::new(OWNER).unwrap(),
        ControlLimits::default(),
        checkpoint,
    )
    .unwrap();
    restored.enable_sendspin();
    assert_eq!(
        sendspin(&mut restored, "restarted")["value"]["credential_recovery_required"],
        false
    );
}

/// The Host reports a lost server as `reconnecting`. The session and its unmute stay.
#[test]
fn a_reconnecting_source_keeps_the_session_and_reports_its_reconnects() {
    let mut session = started();
    report(&mut session, SendspinTransportPhase::Streaming, 960, None);
    applied(
        &mut session,
        "unmute",
        Some("player-1"),
        json!({"method":"mute.set","muted":false}),
    );
    let playing = session.snapshot();
    report(&mut session, SendspinTransportPhase::Reconnecting, 0, None);
    let lost = session.snapshot();
    assert_eq!(lost.transport, TransportState::Buffering);
    assert_eq!(lost.session_id, playing.session_id);
    assert_eq!(lost.epochs, playing.epochs);
    assert_eq!(lost.error, None);
    assert!(!lost.muted, "a lost server changes no mute");
    assert!(session.sendspin_connection().is_some());
    assert_eq!(
        sendspin(&mut session, "get-lost")["value"]["phase"],
        "reconnecting"
    );
    // The new connection reports its count of completed reconnects.
    let connection = session.sendspin_connection().unwrap();
    let mut observation = SendspinSourceObservation::new(SendspinTransportPhase::Streaming, 480);
    observation.reconnects = 1;
    session
        .advance_sendspin(
            connection.generation,
            SendspinSourceEvent {
                epochs: connection.epochs,
                observation,
                error: None,
            },
            session.snapshot().monotonic_ns + 1,
        )
        .unwrap();
    let state = session.snapshot();
    assert_eq!(state.transport, TransportState::Playing);
    let value = serde_json::to_value(&state).unwrap();
    assert_eq!(value["sendspin_playback"]["phase"], "streaming");
    assert_eq!(value["sendspin_playback"]["reconnects"], 1);
}

#[test]
fn a_local_start_takes_the_output_from_sendspin_only_with_takeover() {
    let mut session = started();
    report(&mut session, SendspinTransportPhase::Streaming, 960, None);
    applied(
        &mut session,
        "unmute",
        Some("player-1"),
        json!({"method":"mute.set","muted":false}),
    );
    let old = session.sendspin_connection().unwrap();
    rejected(
        &mut session,
        "implicit",
        Some("local-1"),
        local_start(false),
        ErrorCode::SourceBusy,
    );
    let receipt = submit(&mut session, "explicit", Some("local-1"), local_start(true));
    assert_eq!(receipt.status, ReceiptStatus::Accepted, "{receipt:?}");

    let state = session.snapshot();
    assert_eq!(
        state.session_id.as_ref().map(|id| id.as_str()),
        Some("local-1")
    );
    let wire = serde_json::to_value(&state).unwrap();
    assert_eq!(wire["source"], json!("local_file"));
    assert!(
        wire.get("sendspin_playback").is_none(),
        "the new session shows no Sendspin facts"
    );
    assert_eq!(state.transport, TransportState::Preparing);
    assert!(state.muted, "a takeover starts muted");
    assert_eq!(state.epochs.session, old.epochs.session + 1);
    assert!(session.sendspin_connection().is_none());
    assert_eq!(session.retiring_sendspin_connection(), Some(old.generation));
    assert_eq!(
        sendspin(&mut session, "closing")["value"]["phase"],
        "closing"
    );

    // The retired stream's chunks, progress, and failure reach Core under the old fences.
    let before = session.snapshot();
    for (phase, error) in [
        (SendspinTransportPhase::Streaming, None),
        (SendspinTransportPhase::Closed, None),
        (SendspinTransportPhase::Closed, Some(ErrorCode::OutputFault)),
    ] {
        let stale = session
            .advance_sendspin(
                old.generation,
                SendspinSourceEvent {
                    epochs: old.epochs,
                    observation: SendspinSourceObservation::new(phase, 1920),
                    error,
                },
                before.monotonic_ns + 1,
            )
            .unwrap_err();
        assert_eq!(stale.code, ErrorCode::StaleSession);
        assert_eq!(session.snapshot(), before);
    }
    session
        .observe_sendspin(
            old.generation,
            SendspinSourceObservation::new(SendspinTransportPhase::Streaming, 1920),
        )
        .unwrap_err();
    assert_eq!(session.snapshot(), before);

    // The server cannot return without a new explicit start, and that start waits for retirement.
    rejected(
        &mut session,
        "seize-back",
        Some("player-2"),
        takeover_start(),
        ErrorCode::SourceBusy,
    );
    session
        .complete_sendspin_retirement(old.generation, before.monotonic_ns + 1)
        .unwrap();
    assert_eq!(
        sendspin(&mut session, "idle")["value"]["phase"],
        "disconnected"
    );
    let state = session.snapshot();
    assert_eq!(
        state.session_id.as_ref().map(|id| id.as_str()),
        Some("local-1")
    );
    assert_eq!(state.source, before.source);
    assert!(state.muted);
}

#[test]
fn a_sendspin_start_takes_the_output_from_a_local_session_only_with_takeover() {
    let mut session = configured();
    applied(&mut session, "select", None, output());
    applied(&mut session, "consent", None, consent());
    applied(
        &mut session,
        "append",
        None,
        json!({"method":"queue.append","path":"/music/track.flac"}),
    );
    let receipt = submit(&mut session, "local", Some("local-1"), local_start(false));
    assert_eq!(receipt.status, ReceiptStatus::Accepted, "{receipt:?}");
    let local = session.snapshot();
    assert!(local.active_entry_id.is_some());

    // A start without the field asks for no takeover.
    for (id, payload) in [
        ("absent", start()),
        ("implicit", {
            let mut payload = takeover_start();
            payload["takeover"] = json!(false);
            payload
        }),
    ] {
        rejected(
            &mut session,
            id,
            Some("player-1"),
            payload,
            ErrorCode::SourceBusy,
        );
    }
    let receipt = submit(&mut session, "explicit", Some("player-1"), takeover_start());
    assert_eq!(receipt.status, ReceiptStatus::Accepted, "{receipt:?}");

    let state = session.snapshot();
    assert_eq!(
        state.session_id.as_ref().map(|id| id.as_str()),
        Some("player-1")
    );
    assert_eq!(
        serde_json::to_value(&state).unwrap()["source"],
        json!("sendspin")
    );
    assert_eq!(state.transport, TransportState::Preparing);
    assert!(state.muted);
    assert_eq!(state.active_entry_id, None);
    assert_eq!(state.epochs.session, local.epochs.session + 1);
    let connection = session.sendspin_connection().unwrap();
    assert_eq!(connection.epochs, state.epochs);

    // The retired local source can no longer move this session.
    for epochs in [local.epochs, state.epochs] {
        session
            .advance(EngineEvent {
                epochs,
                monotonic_ns: state.monotonic_ns + 1,
                kind: EngineEventKind::Started {
                    activation_frame: 0,
                },
            })
            .unwrap_err();
        assert_eq!(session.snapshot(), state);
    }
    rejected(
        &mut session,
        "early-unmute",
        Some("player-1"),
        json!({"method":"mute.set","muted":false}),
        ErrorCode::SafetyPolicyBlocked,
    );
    report(&mut session, SendspinTransportPhase::Streaming, 0, None);
    assert_eq!(session.snapshot().transport, TransportState::Playing);
}

#[test]
fn drift_correction_needs_an_explicit_request_and_strict_preservation_refuses_it() {
    let prepared = |fidelity: &str| {
        let mut session = configured();
        let mut select = output();
        select["output"]["fidelity"] = json!(fidelity);
        applied(&mut session, "select", None, select);
        applied(&mut session, "consent", None, consent());
        session
    };
    let correcting =
        || json!({"method":"sources.sendspin.start","device_id":"dac","drift_correction":true});
    // A start that asks for nothing measures only.
    let mut session = prepared("compatible_conversion");
    let receipt = submit(&mut session, "start", Some("player-1"), start());
    assert_eq!(receipt.status, ReceiptStatus::Accepted);
    assert!(!session.sendspin_connection().unwrap().drift_correction);

    // Correction drops and repeats frames, so a strict output refuses the start and changes no state.
    let mut session = prepared("strict_preservation");
    rejected(
        &mut session,
        "strict",
        Some("player-1"),
        correcting(),
        ErrorCode::FidelityPolicyConflict,
    );
    // The same output still plays a start that asks for no correction.
    let receipt = submit(&mut session, "start", Some("player-1"), start());
    assert_eq!(receipt.status, ReceiptStatus::Accepted);
    assert!(!session.sendspin_connection().unwrap().drift_correction);

    for fidelity in ["compatible_conversion", "expert_override"] {
        let mut session = prepared(fidelity);
        let receipt = submit(&mut session, "start", Some("player-1"), correcting());
        assert_eq!(receipt.status, ReceiptStatus::Accepted, "{fidelity}");
        assert!(session.sendspin_connection().unwrap().drift_correction);
    }
}

/// Writes the server's offer into the current observation, as the Host runtime does on each pass.
fn offer(session: &mut Session, commands: &[SendspinUpstreamCommand], seek_max_ms: Option<u64>) {
    let connection = session.sendspin_connection().unwrap();
    let mut observation = session.sendspin_snapshot().observation.unwrap();
    observation.upstream = SendspinUpstream {
        seek_max_ms,
        ..Default::default()
    };
    for command in commands {
        observation.upstream.commands.insert(*command);
    }
    let generation = connection.generation;
    session.observe_sendspin(generation, observation).unwrap();
}
fn upstream(command: &str) -> Value {
    json!({"method":"sources.sendspin.command","command":command})
}
fn seek(position_ms: u64) -> Value {
    json!({"method":"sources.sendspin.command","command":"seek","position_ms":position_ms})
}
/// Sends one command to the Sendspin session and expects this refusal.
fn refused(session: &mut Session, id: &str, payload: Value, code: ErrorCode) {
    rejected(session, id, Some("player-1"), payload, code);
}

#[test]
fn upstream_commands_go_to_the_server_only_while_it_offers_them_and_leave_the_local_queue_alone() {
    use SendspinUpstreamCommand::{Seek, Stop};
    const UNSUPPORTED: ErrorCode = ErrorCode::CapabilityUnsupported;
    let all = SendspinUpstreamCommand::ALL;
    let mut session = controlled();
    let generation = session.sendspin_connection().unwrap().generation;
    report(&mut session, SendspinTransportPhase::Streaming, 0, None);
    // The server has offered nothing yet, so every command is refused with a typed error.
    for command in [
        "play",
        "pause",
        "stop",
        "next",
        "previous",
        "shuffle",
        "unshuffle",
        "repeat_off",
        "repeat_one",
        "repeat_all",
    ] {
        let id = format!("early-{command}");
        refused(&mut session, &id, upstream(command), UNSUPPORTED);
    }
    offer(&mut session, &all, Some(180_000));
    let state = serde_json::to_value(session.snapshot()).unwrap();
    assert_eq!(
        state["sendspin_playback"]["upstream"],
        json!({"controller":true,"commands":["play","pause","stop","next","previous","seek",
            "shuffle","unshuffle","repeat_off","repeat_one","repeat_all"],
            "seek_max_ms":180_000,"sent":0,"unsent":0,"malformed_offers":0})
    );
    let queue = session.queue_snapshot();
    let before = session.snapshot();
    for command in all {
        let position_ms = (command == Seek).then_some(180_000);
        let mut payload = json!({"method":"sources.sendspin.command","command":command});
        if let Some(position_ms) = position_ms {
            payload["position_ms"] = json!(position_ms);
        }
        let id = format!("{command:?}");
        applied(&mut session, &id, Some("player-1"), payload);
        // Another connection's generation takes nothing.
        assert_eq!(session.take_sendspin_upstream(generation + 1), None);
        let request = SendspinUpstreamRequest {
            command,
            position_ms,
        };
        assert_eq!(session.take_sendspin_upstream(generation), Some(request));
        assert_eq!(session.take_sendspin_upstream(generation), None);
    }
    // The server owns its queue and its transport. Earph's session and local queue stay as they were.
    let mut after = session.snapshot();
    assert_eq!(session.queue_snapshot(), queue);
    assert_eq!(after.active_entry_id, None);
    assert_eq!(after.revision, before.revision + all.len() as u64);
    (after.revision, after.event_sequence) = (before.revision, before.event_sequence);
    assert_eq!(after, before);
    refused(&mut session, "far", seek(180_001), UNSUPPORTED);
    let invalid = ErrorCode::AssetInvalid;
    refused(&mut session, "bare-seek", upstream("seek"), invalid);
    let positioned = json!({"method":"sources.sendspin.command","command":"next","position_ms":1});
    refused(&mut session, "positioned", positioned, invalid);
    // A command for another session never reaches this server.
    let stale = ErrorCode::StaleSession;
    rejected(
        &mut session,
        "other",
        Some("player-0"),
        upstream("next"),
        stale,
    );
    // The server withdrew the commands, as it does for a live stream without a seekable range.
    offer(&mut session, &[Stop], None);
    refused(&mut session, "withdrawn", upstream("next"), UNSUPPORTED);
    refused(&mut session, "unranged", seek(0), UNSUPPORTED);
    // A lost connection drops a waiting command, so it never reaches a later connection.
    applied(&mut session, "lost", Some("player-1"), upstream("stop"));
    report(&mut session, SendspinTransportPhase::Reconnecting, 0, None);
    assert_eq!(session.take_sendspin_upstream(generation), None);
    report(&mut session, SendspinTransportPhase::Streaming, 0, None);
    offer(&mut session, &[Stop], None);
    // A stop is local. It drops a command that has not left, and the closed source offers nothing.
    // The owner takes commands on every pass, so a ninth waiting command is refused.
    for index in 0..8 {
        let id = format!("waiting-{index}");
        applied(&mut session, &id, Some("player-1"), upstream("stop"));
    }
    let busy = ErrorCode::SourceBusy;
    refused(&mut session, "full", upstream("stop"), busy);
    let stop = json!({"method":"sessions.stop"});
    applied(&mut session, "local-stop", Some("player-1"), stop);
    assert_eq!(session.take_sendspin_upstream(generation), None);
    let closed = session.sendspin_snapshot().observation.unwrap();
    let ended = SendspinUpstream {
        controller: true,
        ..Default::default()
    };
    assert_eq!(closed.upstream, ended);
    rejected(&mut session, "ended", None, upstream("stop"), stale);
}

#[test]
fn a_restored_offer_never_revives_a_withdrawn_request() {
    use SendspinUpstreamCommand::{Next, Pause, Seek};
    let mut session = controlled();
    let generation = session.sendspin_connection().unwrap().generation;
    report(&mut session, SendspinTransportPhase::Streaming, 0, None);
    let all = [Next, Seek, Pause];
    offer(&mut session, &all, Some(1000));
    applied(&mut session, "next", Some("player-1"), upstream("next"));
    applied(&mut session, "edge", Some("player-1"), seek(500));
    applied(&mut session, "past", Some("player-1"), seek(501));
    applied(&mut session, "pause", Some("player-1"), upstream("pause"));
    offer(&mut session, &[Seek, Pause], Some(500));
    offer(&mut session, &all, Some(1000));
    for (command, position_ms) in [(Seek, Some(500)), (Pause, None)] {
        assert_eq!(
            session.take_sendspin_upstream(generation),
            Some(SendspinUpstreamRequest {
                command,
                position_ms
            })
        );
    }
    assert_eq!(session.take_sendspin_upstream(generation), None);
    let unsent = |session: &Session| {
        let state = session.snapshot();
        let observed = session.sendspin_snapshot().observation.unwrap();
        assert_eq!(
            state.observation.sendspin().unwrap().upstream,
            observed.upstream
        );
        observed.upstream.unsent
    };
    assert_eq!(unsent(&session), 2);
    let mut update = SendspinSourceObservation::new(SendspinTransportPhase::Streaming, 480);
    update.upstream.unsent = 3;
    session.observe_sendspin(generation, update).unwrap();
    assert_eq!(unsent(&session), 5);
    report(&mut session, SendspinTransportPhase::Reconnecting, 0, None);
    let fence = session.sendspin_connection().unwrap();
    let mut restored = SendspinSourceObservation::new(SendspinTransportPhase::AwaitingStream, 0);
    restored.reconnects = 1;
    let event = SendspinSourceEvent {
        epochs: fence.epochs,
        observation: restored,
        error: None,
    };
    session
        .advance_sendspin(generation, event, session.snapshot().monotonic_ns + 1)
        .unwrap();
    assert_eq!(unsent(&session), 0);
}

#[test]
fn a_local_session_sends_nothing_upstream() {
    let mut session = controlled();
    report(&mut session, SendspinTransportPhase::Streaming, 0, None);
    offer(&mut session, &[SendspinUpstreamCommand::Next], None);
    let generation = session.sendspin_connection().unwrap().generation;
    // The local queue takes the output. The retiring connection still exists, with its last offer.
    let receipt = submit(&mut session, "local", Some("local-1"), local_start(true));
    assert_ne!(receipt.status, ReceiptStatus::Rejected, "{receipt:?}");
    let local = Some(earph_core::control::SourceKind::LocalFile);
    assert_eq!(session.snapshot().source, local);
    let queue = session.queue_snapshot();
    let unsupported = ErrorCode::CapabilityUnsupported;
    let next = upstream("next");
    rejected(&mut session, "next", Some("local-1"), next, unsupported);
    assert_eq!(session.take_sendspin_upstream(generation), None);
    assert_eq!(session.queue_snapshot(), queue);
    // An owner without any session refuses as well.
    let mut idle = configured();
    let stale = ErrorCode::StaleSession;
    rejected(&mut idle, "idle", None, upstream("next"), stale);
}

#[test]
fn the_controller_role_is_off_unless_the_start_asks_for_it() {
    use SendspinUpstreamCommand::Next;
    let mut session = started();
    assert!(!session.sendspin_connection().unwrap().controller);
    report(&mut session, SendspinTransportPhase::Streaming, 0, None);
    // Even an offer changes nothing: this session declared no controller role.
    offer(&mut session, &[Next], None);
    let state = serde_json::to_value(session.snapshot()).unwrap();
    assert_eq!(state["sendspin_playback"]["upstream"]["controller"], false);
    let unsupported = ErrorCode::CapabilityUnsupported;
    refused(&mut session, "next", upstream("next"), unsupported);
    let generation = session.sendspin_connection().unwrap().generation;
    assert_eq!(session.take_sendspin_upstream(generation), None);

    let mut session = controlled();
    // A reconnect reads the choice from the fence of the session.
    assert!(session.sendspin_connection().unwrap().controller);
    // Core writes the choice into every observation, also into one that the source made.
    report(&mut session, SendspinTransportPhase::Reconnecting, 0, None);
    let state = serde_json::to_value(session.snapshot()).unwrap();
    assert_eq!(state["sendspin_playback"]["upstream"]["controller"], true);
}

#[test]
fn a_changed_offer_raises_the_revision_and_frame_progress_does_not() {
    use SendspinUpstreamCommand::{Next, Pause};
    let mut session = controlled();
    report(&mut session, SendspinTransportPhase::Streaming, 0, None);
    let marks = |session: &Session| {
        let state = session.snapshot();
        (state.revision, state.event_sequence)
    };
    let before = marks(&session);
    offer(&mut session, &[Next], None);
    assert_eq!(marks(&session), (before.0 + 1, before.1 + 1));
    // The same offer again is progress only.
    offer(&mut session, &[Next], None);
    assert_eq!(marks(&session), (before.0 + 1, before.1 + 1));
    offer(&mut session, &[Next, Pause], None);
    assert_eq!(marks(&session), (before.0 + 2, before.1 + 2));
    // An event that carries a new offer raises them as well. This one withdraws every command.
    report(&mut session, SendspinTransportPhase::Streaming, 480, None);
    assert_eq!(marks(&session), (before.0 + 3, before.1 + 3));
}

#[test]
fn a_cover_query_is_bound_to_the_displayed_connection_and_generation() {
    use earph_core::queue::TrackCover;
    use std::sync::Arc;

    let (mut session, _) = started_by();
    report(
        &mut session,
        SendspinTransportPhase::AwaitingStream,
        0,
        None,
    );
    let fence = session.sendspin_connection().unwrap();
    let album = Arc::new(TrackCover::from_pixels(1, 1, &[33, 55, 77, 255]).unwrap());
    session.observe_sendspin_display(fence, None, Some(album.clone()));
    let id = session.snapshot().sendspin_cover_id.unwrap();
    let request = json!({"method":"sources.sendspin.cover","cover_id":id});
    let query = submit(
        &mut session,
        "read-album",
        Some("player-1"),
        request.clone(),
    );
    assert_eq!(query.status, ReceiptStatus::Applied);
    assert_eq!(
        serde_json::to_value(query.result).unwrap(),
        json!({"kind":"sendspin_cover","value":album})
    );
    assert!(
        !serde_json::to_string(&session.snapshot())
            .unwrap()
            .contains(album.rgba.as_ref())
    );
    session.observe_sendspin_display(fence, None, None);
    rejected(
        &mut session,
        "old-album",
        Some("player-1"),
        request,
        ErrorCode::StaleRevision,
    );
}

#[test]
fn read_replay_expires_only_the_retired_server_display_and_preserves_request_ids() {
    use earph_core::{queue::TrackCover, sendspin_control::SendspinNowPlaying};
    use std::sync::Arc;
    let mut session = started();
    report(&mut session, SendspinTransportPhase::Streaming, 960, None);
    let plain = wire(&session, "plain-state", None, json!({"method":"state.get"}));
    let plain_result = serde_json::to_value(session.submit(plain.clone())).unwrap();
    let fence = session.sendspin_connection().unwrap();
    let track = SendspinNowPlaying {
        title: Some("Private track".into()),
        artist: None,
        album: None,
        position_ms: Some(21),
        duration_ms: None,
    };
    let image = |red| Arc::new(TrackCover::from_pixels(1, 1, &[red, 0, 0, 255]).unwrap());
    session.observe_sendspin_display(fence, Some(track.clone()), Some(image(24)));
    let first_state = wire(&session, "first-state", None, json!({"method":"state.get"}));
    let cover = wire(
        &session,
        "first-cover",
        Some("player-1"),
        json!({"method":"sources.sendspin.cover","cover_id":1}),
    );
    for request in [&first_state, &cover] {
        let first = session.submit(request.clone());
        assert_eq!(first.status, ReceiptStatus::Applied);
        assert_eq!(
            serde_json::to_value(&first).unwrap(),
            serde_json::to_value(session.submit(request.clone())).unwrap()
        );
    }
    session.observe_sendspin_display(fence, Some(track), Some(image(44)));
    for request in [&first_state, &cover] {
        let old = session.submit(request.clone());
        assert_eq!(old.error.map(|e| e.code), Some(ErrorCode::StaleRevision));
        assert!(old.result.is_none());
    }
    let last = wire(&session, "last-state", None, json!({"method":"state.get"}));
    assert!(
        serde_json::to_string(&session.submit(last.clone()))
            .unwrap()
            .contains("Private track")
    );
    applied(
        &mut session,
        "leave",
        Some("player-1"),
        json!({"method":"sessions.stop"}),
    );
    assert_eq!(
        session.submit(last).error.map(|e| e.code),
        Some(ErrorCode::StaleRevision)
    );
    assert_eq!(
        serde_json::to_value(session.submit(plain)).unwrap(),
        plain_result
    );
    let collision = wire(&session, "first-cover", None, json!({"method":"state.get"}));
    assert_eq!(
        session.submit(collision).error.map(|e| e.code),
        Some(ErrorCode::AssetInvalid)
    );
}
