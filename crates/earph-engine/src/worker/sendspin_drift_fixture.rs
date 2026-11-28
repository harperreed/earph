// ABOUTME: Drives Sendspin drift through the authenticated peer, playback worker, and ALSA file output.
// ABOUTME: Advances media time only after the worker has processed the audio due at the current tick.
use super::*;
use crate::worker::sendspin_tests::{
    CHUNK_FRAMES, OUTPUT_TIME, peer::PlayerPeer, player_connection, server_public, wait,
};
use earph_sendspin::timing::{Action as ClockAction, Binding, ServerTime, TimePolicy, TimeSync};
use std::time::Instant;

struct FixtureClock {
    domain: MonotonicDomain,
    origin: Instant,
}

impl PlaybackClock for FixtureClock {
    fn now_us(&self) -> Result<i64, EngineError> {
        match OUTPUT_TIME.get() {
            Some(now) => Ok((now - self.origin).as_micros().try_into().unwrap()),
            None => self.domain.now_us(),
        }
    }
}

/// A burst of symmetric probes gives the fixture a stable one-to-one clock mapping.
fn media_mapping(binding: Binding, now: i64) -> UsableMapping {
    let mut sync = TimeSync::new(
        binding,
        TimePolicy::new(250_000, 10_000_000, 60_000_000).unwrap(),
    );
    for index in 0..8 {
        let sent = now - (8 - index) * 10_000;
        let ClockAction::PrepareProbe(token) = sync.poll(sent).unwrap().action else {
            panic!("the clock probe must be ready");
        };
        sync.probe_started(token, sent).unwrap();
        sync.reply(
            token,
            ServerTime {
                client_transmitted: sent,
                server_received: sent + 1,
                server_transmitted: sent + 1,
            },
            sent + 2,
        )
        .unwrap();
    }
    sync.usable_mapping(now).unwrap()
}

pub(in crate::worker) enum Scenario {
    Drift { correct: bool },
    ClearAfterAnchor,
    RestartDuringValidation,
    PrecisionChangeWithActiveGraph { stop_fails: bool },
}

pub(in crate::worker) fn play(
    settings: Settings,
    pcm: &[u8],
    scenario: Scenario,
) -> SendspinTiming {
    let (listener, domain, mut network, handle) = player_connection();
    let binding = Binding::new(server_public(), 1, 1);
    let origin = Instant::now();
    let (events, _reports) = std::sync::mpsc::sync_channel(16);
    let flags = Flags {
        initial_format: earph_sendspin::player::StreamFormat::PCM,
        cancel: Arc::new(AtomicBool::new(false)),
        shutting_down: Arc::new(AtomicBool::new(false)),
        correct_drift: matches!(scenario, Scenario::Drift { correct: true }),
    };
    let observation = Arc::new(SendspinProgress::new(SendspinSourceObservation::new(
        SendspinTransportPhase::Preparing,
        0,
    )));
    let mut source = SendspinPlayback::prepare(
        settings,
        handle,
        FixtureClock { domain, origin },
        PlayerBinding::new(binding, 1, 1),
        (observation, flags),
        &events,
    )
    .unwrap();
    let server = thread::spawn(move || {
        let mut peer = PlayerPeer::accept(&listener);
        assert_eq!(peer.activate_player()["available"], true);
        peer
    });
    wait("the authenticated peer activates playback", || {
        assert!(!source.step().unwrap());
        server.is_finished()
    });
    let mut peer = server.join().unwrap();
    peer.start_stream();
    wait("the worker receives stream/start", || {
        matches!(source.poll_inputs().unwrap(), PeriodInput::Ready { .. })
            && source.reducer.timeline.stream_active()
    });

    if matches!(scenario, Scenario::RestartDuringValidation) {
        graph_preview_across_restart(&mut source, &mut peer);
    }
    if let Scenario::PrecisionChangeWithActiveGraph { stop_fails } = scenario {
        graph_refuses_changed_precision(&mut source, &mut peer, stop_fails);
        network.retire().unwrap();
        OUTPUT_TIME.set(None);
        return source.published.timing;
    }
    // The peer still delivers every chunk over its socket. Only media time is stepped.
    // Keep server time beyond the startup mapping already seen by the timeline.
    let start = peer.server_now_us();
    let mapping = media_mapping(binding, start);
    let mut now = start;
    let mut chunks = pcm.chunks(CHUNK_FRAMES * 4).peekable();
    let lead_us = match scenario {
        Scenario::Drift { .. } => 300_000,
        _ => 200_000,
    };
    let mut next_send = start;
    loop {
        OUTPUT_TIME.set(Some(origin + Duration::from_micros(now as u64)));
        source.advance(mapping).unwrap();
        if now == next_send
            && let Some(chunk) = chunks.next()
        {
            let before = source.reducer.timeline.usage().allocated_frames;
            peer.send_chunk(now + lead_us, chunk);
            wait("the worker admits this chunk", || {
                matches!(source.poll_inputs().unwrap(), PeriodInput::Ready { .. })
                    && source.reducer.timeline.usage().allocated_frames > before
            });
            next_send += 25_000;
        }
        // Each successful write consumes pending work. A full output waits for the next tick.
        loop {
            let before = source.submitted_frames;
            if !source.write(Some(mapping)).unwrap() || source.submitted_frames == before {
                break;
            }
        }
        if chunks.peek().is_none() && source.reducer.timeline.usage().allocated_frames == 0 {
            break;
        }
        now += 250;
        assert!(
            now - start < (pcm.len() / 4) as i64 * 1_000_000 / 48_000 + 1_000_000,
            "the worker did not finish within the fixture's media time"
        );
    }
    if matches!(scenario, Scenario::ClearAfterAnchor) {
        // The output still holds the idle silence, anchor pad and first chunk at this instant.
        peer.clear_stream(None);
        wait("the worker handles the full clear", || {
            matches!(source.poll_inputs().unwrap(), PeriodInput::Ready { .. })
                && source.clear_held_frames.is_some()
        });
    }
    peer.close();
    network.retire().unwrap();
    assert_eq!(
        source.observer.observation().terminal,
        Some(DriverError::PeerClosed)
    );
    source.close(None).unwrap();
    OUTPUT_TIME.set(None);
    source.published.timing
}

fn graph_request(
    source: &SendspinPlayback<FixtureClock>,
    validate_only: bool,
) -> (SessionSnapshot, earph_core::graph_control::GraphJobRequest) {
    use earph_core::graph_control::{GraphBinding, GraphJobRequest};
    use serde_json::json;
    let state = {
        let mut state = source.settings.snapshot.clone();
        state.source = Some(earph_core::control::SourceKind::Sendspin);
        state.observation = source.observed(SendspinTransportPhase::Streaming).into();
        state
    };
    let quantum = state.output.as_ref().unwrap().period_frames;
    let port = json!({"domain":"pcm","precision":"float64","sample_rate_hz":48000,
        "channels":"stereo","max_quantum_frames":quantum});
    let intent = serde_json::from_value(json!({
        "graph":{"schema_version":1,"output":"out",
            "nodes":[{"id":"in","format":port,"kind":{"kind":"input"}},
                {"id":"out","format":port,"kind":{"kind":"output"}}],
            "edges":[{"from":"in","to":"out","from_port":0,"to_port":0}]},
        "processing":{"kind":"float64","quantization":"round_ties_away_saturate_no_dither"}
    }))
    .unwrap();
    let request = GraphJobRequest {
        request_id: earph_core::ids::RequestId::new("stream-preview").unwrap(),
        binding: GraphBinding {
            owner_id: state.owner_id.clone().unwrap(),
            session_id: state.session_id.clone().unwrap(),
            epochs: state.epochs,
            device_epoch: state.device_epoch,
            expected_revision: state.revision,
        },
        intent: Arc::new(intent),
        validate_only,
        deadline_monotonic_ns: state.monotonic_ns + 5_000_000_000,
        active_native_format: None,
        renderer_application: None,
        profile_application: None,
    };
    (state, request)
}

/// Holds a real validation result at the consumer until the peer has replaced its stream.
fn graph_preview_across_restart(
    source: &mut SendspinPlayback<FixtureClock>,
    peer: &mut PlayerPeer,
) {
    let (state, request) = graph_request(source, true);
    let mut graphs = crate::graph::GraphService::spawn(None).unwrap();
    let cancel = source.flags.cancel.clone();
    let probe_revision = |peer: &mut PlayerPeer, source: &mut SendspinPlayback<FixtureClock>| {
        peer.send_chunk(peer.server_now_us(), &[0; 4]);
        wait("the timeline receives the one-frame format probe", || {
            matches!(source.poll_inputs().unwrap(), PeriodInput::Ready { .. })
                && source.reducer.timeline.usage().allocated_frames == 1
        });
        let chunk = source.reducer.timeline.take_chunk().unwrap();
        let revision = chunk.format_revision();
        source.reducer.timeline.release_chunk(chunk).unwrap();
        revision
    };
    let old_revision = probe_revision(peer, source);
    let old_input = source.graph_input(&cancel).unwrap();
    graphs
        .submit_with_input(
            request.clone(),
            state.clone(),
            cancel.clone(),
            Some(old_input.clone()),
        )
        .unwrap();
    peer.start_stream();
    assert!(probe_revision(peer, source) > old_revision);
    let current = source.graph_input(&cancel).unwrap();
    assert_eq!(old_input.format, current.format);
    let mut stale = None;
    wait("the retired stream validation settles", || {
        stale = graphs.try_completion();
        stale.is_some()
    });
    assert_eq!(
        stale.unwrap().result.err().unwrap().code,
        ErrorCode::StaleSession
    );
    graphs
        .submit_with_input(request, state, cancel, Some(current))
        .unwrap();
    wait("the replacement stream validates on a fresh read", || {
        graphs.try_completion().is_some_and(|result| {
            let ready = result.result.unwrap();
            assert!(ready.pipeline.is_none());
            true
        })
    });
}

fn graph_refuses_changed_precision(
    source: &mut SendspinPlayback<FixtureClock>,
    peer: &mut PlayerPeer,
    stop_fails: bool,
) {
    use earph_core::{graph_control::GraphPrepared, ids::PreparedGraphId};
    let (state, request) = graph_request(source, false);
    let mut graphs = crate::graph::GraphService::spawn(None).unwrap();
    let cancel = source.flags.cancel.clone();
    let input = source.graph_input(&cancel).unwrap();
    graphs
        .submit_with_input(request.clone(), state, cancel, Some(input.clone()))
        .unwrap();
    let mut ready = None;
    wait("the 16-bit graph is ready to activate", || {
        ready = graphs
            .try_completion()
            .map(|completion| completion.result.unwrap());
        ready.is_some()
    });
    let ready = ready.unwrap();
    let mut settings = source.settings.clone();
    settings.snapshot.muted = true;
    settings.snapshot.epochs = request.binding.epochs.next_stream().unwrap();
    let activation = GraphActivationRequest {
        renderer_application: None,
        request_id: request.request_id,
        previous_binding: request.binding,
        epochs: settings.snapshot.epochs,
        prepared: GraphPrepared {
            token: PreparedGraphId::new("sendspin-precision-test").unwrap(),
            expires_monotonic_ns: u64::MAX,
            preview: ready.preview,
        },
    };
    source
        .activate_graph(settings, activation, ready.pipeline.unwrap())
        .unwrap();
    peer.start_stream_at_depth(24);
    peer.send_chunk(peer.server_now_us() + 300_000, &[0xff; 6]);
    let mut error = None;
    wait("the active graph refuses the new precision", || {
        error = source.step().err();
        error.is_some()
    });
    assert_eq!(error.unwrap().code, ErrorCode::FormatUnsupported);
    assert!(!input.current());
    assert!(source.pipeline.is_some());
    let stopped = source.close(error);
    if stop_fails {
        assert_eq!(stopped.unwrap_err().code, ErrorCode::OutputFault);
        assert_eq!(source.published.last_end, None);
    } else {
        stopped.unwrap();
        assert_eq!(
            source.published.last_end,
            Some(SendspinConnectionEnd::FilterFormatChanged)
        );
    }
    assert_eq!(
        source.published.received_format,
        SourceFormatFact::known(native_format(StreamFormat::PCM24))
    );
    assert_eq!(
        source.published.output_format,
        SourceFormatFact::unknown(SourceFormatUnknown::NoOutput)
    );
}
