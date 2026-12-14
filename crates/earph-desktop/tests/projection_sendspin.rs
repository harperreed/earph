// ABOUTME: Decodes state.get receipts from an in-process Sendspin owner.
// ABOUTME: Checks absent, unknown and measured formats without an output or network connection.
mod common;
mod network_fixture;
use earph_core::{
    audio::{ChannelLayout, PcmFormat, PcmRepresentation},
    control::{ControlLimits, ReceiptStatus},
    ids::{OwnerId, SessionId, ZoneId},
    network_source::SourceFormatFact,
    sendspin_source::{SendspinSourceEvent, SendspinSourceObservation, SendspinTransportPhase},
    session::Session,
};
use earph_desktop::{Reply, decode_reply};
use serde_json::{Value, json};

fn state(owner: &mut Session, id: &str) -> Value {
    let request = network_fixture::command(owner, id, json!({"method":"state.get"}));
    json!({"receipt":owner.submit(request)})
}

fn started(controller: bool) -> Session {
    let mut owner = Session::new_owner(
        ZoneId::new("main").unwrap(),
        OwnerId::new("sendspin-owner").unwrap(),
        ControlLimits::default(),
    );
    owner.enable_local_playback();
    owner.enable_sendspin();
    for (id, payload) in [
        (
            "select",
            json!({"method":"output.select","output":{"backend":"alsa","route":"system","endpoint":"in-memory","device_id":"dac","profile_id":"profile","period_frames":64,"buffer_frames":256,"volume_mode":"software","fidelity":"compatible_conversion"}}),
        ),
        (
            "consent",
            json!({"method":"output.consent","device_id":"dac","profile_id":"profile"}),
        ),
    ] {
        let request = network_fixture::command(&owner, id, payload);
        assert_eq!(owner.submit(request).status, ReceiptStatus::Applied);
    }
    let mut start = network_fixture::command(
        &owner,
        "start",
        json!({"method":"sources.sendspin.start","device_id":"dac","controller":controller}),
    );
    start.session_id = Some(SessionId::new("player-1").unwrap());
    assert_eq!(owner.submit(start).status, ReceiptStatus::Accepted);
    owner
}

fn observe(owner: &mut Session, observation: SendspinSourceObservation, id: &str) -> Value {
    let connection = owner.sendspin_connection().unwrap();
    owner
        .advance_sendspin(
            connection.generation,
            SendspinSourceEvent {
                epochs: connection.epochs,
                observation,
                error: None,
            },
            owner.snapshot().monotonic_ns + 1,
        )
        .unwrap();
    state(owner, id)
}

#[test]
fn failed_connection_end_reaches_native_state_and_retry_waits_for_retirement() {
    use earph_core::sendspin_source::SendspinConnectionEnd;
    let mut owner = started(false);
    let fence = owner.sendspin_connection().unwrap();
    let mut observation = SendspinSourceObservation::new(SendspinTransportPhase::Closed, 0);
    observation.last_end = Some(SendspinConnectionEnd::UpgradeRefused);
    observation.last_end_code = Some(403);
    owner
        .advance_sendspin(
            fence.generation,
            SendspinSourceEvent {
                epochs: fence.epochs,
                observation,
                error: Some(earph_core::ErrorCode::AuthDenied),
            },
            owner.snapshot().monotonic_ns + 1,
        )
        .unwrap();
    let closing = projected(&state(&mut owner, "closing"));
    let seen = &closing["sendspin_playback"];
    assert_eq!(seen["last_end"], "upgrade_refused");
    assert_eq!(seen["last_end_code"], 403);
    assert_ne!(closing["sendspin_retry_ready"], true);
    owner
        .complete_sendspin_retirement(fence.generation, owner.snapshot().monotonic_ns + 1)
        .unwrap();
    assert_eq!(
        projected(&state(&mut owner, "retired"))["sendspin_retry_ready"],
        true
    );
    let mut local = owner.clone();
    let append = network_fixture::command(
        &local,
        "append-local",
        json!({"method":"queue.append","path":"next.flac"}),
    );
    assert_eq!(local.submit(append).status, ReceiptStatus::Applied);
    let mut start = network_fixture::command(
        &local,
        "start-local",
        json!({"method":"sessions.start","source":"local_file","device_id":"dac","takeover":false,"seekable":true}),
    );
    start.session_id = Some(SessionId::new("local-session").unwrap());
    assert_eq!(local.submit(start).status, ReceiptStatus::Accepted);
    let basis = local.snapshot();
    local
        .fail_local_playback(
            basis.epochs,
            basis.monotonic_ns + 1,
            earph_core::EngineError::new(
                earph_core::ErrorCode::DeviceUnavailable,
                "local output unavailable",
            ),
        )
        .unwrap();
    let unrelated = projected(&state(&mut local, "local-failure"));
    assert_eq!(unrelated["transport"], "failed");
    assert_ne!(unrelated["sendspin_retry_ready"], true);

    owner.require_sendspin_credential_recovery();
    assert_ne!(
        projected(&state(&mut owner, "uncertain"))["sendspin_retry_ready"],
        true
    );
}

fn projected(reply: &Value) -> Value {
    let bytes = serde_json::to_vec(reply).unwrap();
    let projected = decode_reply(bytes.clone()).unwrap_or_else(|error| {
        let state_error = serde_json::from_value::<earph_desktop::StateView>(
            reply["receipt"]["result"]["value"].clone(),
        )
        .err();
        panic!(
            "actual Core state.get must project: {}; {state_error:?}",
            error.detail
        )
    });
    assert_eq!(projected.bytes(), bytes);
    let Reply::Receipt(receipt) = projected else {
        panic!("expected receipt")
    };
    serde_json::to_value(receipt.state().unwrap()).unwrap()
}

#[test]
fn sendspin_owner_projects_unknown_and_streaming_formats_independently() {
    let mut owner = started(false);
    let waiting = SendspinSourceObservation::new(SendspinTransportPhase::AwaitingStream, 0);
    let reply = observe(&mut owner, waiting, "waiting");
    let view = projected(&reply);
    assert_eq!(
        view["sendspin_playback"]["original_format"]["unknown_reason"],
        "not_declared"
    );
    assert_eq!(
        view["sendspin_playback"]["received_format"]["unknown_reason"],
        "no_stream"
    );
    assert_eq!(
        view["sendspin_playback"]["output_format"]["unknown_reason"],
        "no_output"
    );

    let mut stream = SendspinSourceObservation::new(SendspinTransportPhase::Streaming, 2048);
    stream.timing.anchored = true;
    stream.timing.last_error_us = Some(-400);
    stream.timing.underruns = 2;
    stream.server_volume = 65;
    stream.processing = Some(earph_core::sendspin_source::SendspinProcessingObservation {
        graph_epoch: 3,
        saturation_count: 1200,
    });
    stream.received_format = SourceFormatFact::known(
        PcmFormat::new(48000, ChannelLayout::Stereo, PcmRepresentation::Signed24).unwrap(),
    );
    stream.output_format = SourceFormatFact::known(
        PcmFormat::new(96000, ChannelLayout::Stereo, PcmRepresentation::Signed16).unwrap(),
    );
    let reply = observe(&mut owner, stream, "streaming");
    let view = projected(&reply);
    let observed = &view["sendspin_playback"];
    assert_eq!(observed["phase"], "streaming");
    assert_eq!(observed["submitted_frames"], 2048);
    assert_eq!(observed["timing"]["last_error_us"], -400);
    assert_eq!(observed["timing"]["underruns"], 2);
    assert_eq!(observed["server_volume"], 65);
    assert_eq!(observed["server_muted"], false);
    assert_eq!(observed["processing"], json!(stream.processing));
    assert_eq!(observed["original_format"], json!(stream.original_format));
    assert_eq!(observed["received_format"], json!(stream.received_format));
    assert_eq!(observed["output_format"], json!(stream.output_format));
    assert!(view["audible_position_frames"].is_null());
}

#[test]
fn desktop_preserves_the_stereo_meter_and_rejects_incomplete_bands() {
    use earph_core::sendspin_source::SendspinMeter;
    let mut owner = started(false);
    let mut stream = SendspinSourceObservation::new(SendspinTransportPhase::Streaming, 0);
    let empty = observe(&mut owner, stream, "empty");
    assert!(
        projected(&empty)["sendspin_playback"]
            .get("meter")
            .is_none()
    );
    stream.submitted_frames = 2400;
    stream.meter = Some(SendspinMeter {
        bands_dbfs: std::array::from_fn(|i| i as i8 - 40),
        rms_dbfs: [-30, -27],
        peak_dbfs: [-18, -12],
    });
    owner
        .observe_sendspin(owner.sendspin_connection().unwrap().generation, stream)
        .unwrap();
    let mut reply = state(&mut owner, "meter");
    assert_eq!(
        projected(&reply)["sendspin_playback"]["meter"],
        json!(stream.meter)
    );
    for count in [39, 41] {
        reply["receipt"]["result"]["value"]["sendspin_playback"]["meter"]["bands_dbfs"] =
            json!(vec![-30; count]);
        assert!(decode_reply(serde_json::to_vec(&reply).unwrap()).is_err());
    }
}

#[test]
fn sendspin_projection_keeps_omitted_facts_and_rejects_contradictory_observations() {
    let mut owner = started(false);
    let reply = observe(
        &mut owner,
        SendspinSourceObservation::new(SendspinTransportPhase::AwaitingStream, 0),
        "waiting",
    );
    let mut legacy = reply.clone();
    for key in ["original_format", "received_format", "output_format"] {
        legacy["receipt"]["result"]["value"]["sendspin_playback"]
            .as_object_mut()
            .unwrap()
            .remove(key);
    }
    let view = projected(&legacy);
    assert!(view["sendspin_playback"].get("received_format").is_none());
    legacy["receipt"]["result"]["value"]
        .as_object_mut()
        .unwrap()
        .remove("sendspin_playback");
    assert!(projected(&legacy).get("sendspin_playback").is_none());

    let mut bad = reply.clone();
    bad["receipt"]["result"]["value"]["sendspin_playback"]["received_format"]["unknown_reason"] =
        Value::Null;
    assert!(decode_reply(serde_json::to_vec(&bad).unwrap()).is_err());
    bad["receipt"]["result"]["value"]["sendspin_playback"] = Value::Null;
    assert!(decode_reply(serde_json::to_vec(&bad).unwrap()).is_err());
    let mut http = state(&mut network_fixture::ready(None), "http");
    http["receipt"]["result"]["value"]["sendspin_playback"] =
        reply["receipt"]["result"]["value"]["sendspin_playback"].clone();
    assert!(decode_reply(serde_json::to_vec(&http).unwrap()).is_err());
}

fn server_offer(owner: &mut Session, next: bool) -> Value {
    use earph_core::sendspin_control::SendspinUpstreamCommand::{Next, Seek};
    if owner.sendspin_snapshot().observation.is_none() {
        observe(
            owner,
            SendspinSourceObservation::new(SendspinTransportPhase::AwaitingStream, 0),
            "awaiting",
        );
    }
    let mut offer = owner.sendspin_snapshot().observation.unwrap();
    if next {
        offer.upstream.commands.insert(Next);
        offer.upstream.commands.insert(Seek);
        offer.upstream.seek_max_ms = Some(42_000);
    } else {
        offer.upstream = Default::default();
    }
    owner
        .observe_sendspin(owner.sendspin_connection().unwrap().generation, offer)
        .unwrap();
    state(owner, if next { "server-offer" } else { "withdrawn" })
}

#[test]
fn desktop_preserves_the_active_server_offer_and_its_seek_units() {
    let mut owner = started(true);
    let view = projected(&server_offer(&mut owner, true));
    let upstream = &view["sendspin_playback"]["upstream"];
    assert_eq!(upstream["controller"], true);
    assert_eq!(upstream["commands"], json!(["next", "seek"]));
    assert_eq!(upstream["seek_max_ms"], 42_000);
}

#[test]
fn desktop_preserves_server_queue_modes_and_authorized_commands() {
    use earph_core::sendspin_control::{
        SendspinRepeat,
        SendspinUpstreamCommand::{RepeatOne, Unshuffle},
    };
    let mut owner = started(true);
    let mut observation = SendspinSourceObservation::new(SendspinTransportPhase::AwaitingStream, 0);
    observation.upstream.shuffle = Some(true);
    observation.upstream.repeat = Some(SendspinRepeat::All);
    observation.upstream.commands.insert(Unshuffle);
    observation.upstream.commands.insert(RepeatOne);
    let view = projected(&observe(&mut owner, observation, "modes"));
    let upstream = &view["sendspin_playback"]["upstream"];
    assert_eq!(upstream["shuffle"], true);
    assert_eq!(upstream["repeat"], "all");
    assert_eq!(upstream["commands"], json!(["unshuffle", "repeat_one"]));
}

#[test]
fn desktop_routes_only_offered_server_actions_and_rejects_a_replaced_owner() {
    use earph_core::{
        control::Command,
        sendspin_control::SendspinUpstreamCommand::{Next, Seek},
    };
    use earph_desktop::{
        StateView,
        gui::{GuiController, UiIntent},
    };
    use std::{
        sync::Arc,
        thread,
        time::{Duration, Instant},
    };
    let mut sendspin = started(true);
    let offered = server_offer(&mut sendspin, true);
    let withdrawn = server_offer(&mut sendspin, false);
    let basis = |r: &Value| -> Arc<StateView> {
        Arc::new(serde_json::from_value(r["receipt"]["result"]["value"].clone()).unwrap())
    };
    let mut current = common::Owner::start();
    let mut gui = GuiController::new();
    gui.handle(UiIntent::Attach {
        runtime: current.runtime.to_str().unwrap().into(),
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !gui.control_edit_available() {
        gui.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    for (state, command, position_ms) in [(&withdrawn, Next, None), (&offered, Seek, Some(42_001))]
    {
        gui.handle(UiIntent::ControlEdit {
            basis: basis(state),
            command: Command::SendspinCommand {
                command,
                position_ms,
            },
        });
        assert!(
            gui.action_error().is_some_and(|e| e.contains("offer")),
            "{:?}",
            gui.action_error()
        );
    }
    gui.handle(UiIntent::ControlEdit {
        basis: basis(&offered),
        command: Command::SendspinCommand {
            command: Next,
            position_ms: None,
        },
    });
    assert!(gui.action_error().is_none(), "{:?}", gui.action_error());
    while gui.action_error().is_none() {
        gui.tick(Instant::now());
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    assert!(gui.action_error().unwrap().contains("changed"));
    assert!(gui.receipts().all(|r| !matches!(
        r.request.envelope().payload,
        Command::SendspinCommand { .. }
    )));
    current.stop();
}

#[test]
fn remote_cover_pixels_travel_only_in_the_fenced_cover_query() {
    use earph_core::queue::TrackCover;
    use earph_desktop::ResultView;
    use std::sync::Arc;

    let mut owner = started(false);
    observe(
        &mut owner,
        SendspinSourceObservation::new(SendspinTransportPhase::AwaitingStream, 0),
        "waiting-cover",
    );
    let fence = owner.sendspin_connection().unwrap();
    let pixels = [11, 99, 233, 255].repeat(96 * 96);
    let cover = Arc::new(TrackCover::from_pixels(96, 96, &pixels).unwrap());
    owner.observe_sendspin_display(fence, None, Some(cover.clone()));
    let snapshot = projected(&state(&mut owner, "state-cover"));
    assert!(!snapshot.to_string().contains(cover.rgba.as_ref()));
    let mut request = network_fixture::command(
        &owner,
        "read-cover",
        json!({
            "method":"sources.sendspin.cover","cover_id":snapshot["sendspin_cover_id"]
        }),
    );
    request.session_id = Some(SessionId::new("player-1").unwrap());
    let receipt = owner.submit(request);
    assert_eq!(receipt.status, ReceiptStatus::Applied);
    let reply = decode_reply(serde_json::to_vec(&json!({"receipt":receipt})).unwrap()).unwrap();
    let Reply::Receipt(reply) = reply else {
        panic!("missing owner receipt")
    };
    let Some(ResultView::SendspinCover(image)) = reply.result else {
        panic!("missing remote cover")
    };
    assert_eq!(image.pixels().unwrap(), pixels);
}
