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
    StaleGraphCommit,
}

pub(in crate::worker) struct Connection {
    source: SendspinPlayback<FixtureClock>,
    peer: PlayerPeer,
    network: earph_network::sendspin::SendspinWorker,
    reports: std::sync::mpsc::Receiver<Event>,
}

impl Connection {
    pub(in crate::worker) fn start(settings: Settings, correct_drift: bool) -> Self {
        let (listener, domain, network, handle) = player_connection();
        let binding = Binding::new(server_public(), 1, 1);
        let origin = Instant::now();
        let (events, reports) = std::sync::mpsc::sync_channel(16);
        let flags = Flags {
            initial_format: earph_sendspin::player::StreamFormat::PCM,
            cancel: Arc::new(AtomicBool::new(false)),
            shutting_down: Arc::new(AtomicBool::new(false)),
            correct_drift,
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
            crate::worker::sendspin_tests::assert_player_declaration(peer.activate_player(), 150);
            peer
        });
        wait("the authenticated peer activates playback", || {
            assert!(!source.step().unwrap());
            server.is_finished()
        });
        let mut peer = server.join().unwrap();
        wait("the source awaits its first stream", || {
            assert!(!source.step().unwrap());
            source.published.phase == SendspinTransportPhase::AwaitingStream
        });
        peer.start_stream();
        wait("the worker receives stream/start", || {
            matches!(source.poll_inputs().unwrap(), PeriodInput::Ready { .. })
                && source.reducer.timeline.stream_active()
        });

        Self {
            source,
            peer,
            network,
            reports,
        }
    }

    /// The socket uses wall time. Only the media timestamps, scheduler and output follow this clock.
    pub(in crate::worker) fn media(&mut self) -> Media<'_> {
        Media::new(self)
    }

    pub(in crate::worker) fn finish(mut self) -> SendspinTiming {
        self.peer.close();
        self.network.retire().unwrap();
        let transport = self.source.observer.observation();
        assert!(transport.joined);
        assert_eq!(transport.terminal, Some(DriverError::PeerClosed));
        self.source.close(None).unwrap();
        assert_eq!(self.source.published.phase, SendspinTransportPhase::Closed);
        OUTPUT_TIME.set(None);
        self.source.published.timing
    }
}

pub(in crate::worker) fn exercise_settings(mut initial: Settings) {
    let mut next = initial.clone();
    let original = crate::worker::sendspin_tests::track_settings(&mut initial);
    let mut connection = Connection::start(initial, false);
    let source = &mut connection.source;
    let epochs = source.settings.snapshot.epochs;
    next.snapshot.epochs = epochs.next_stream().unwrap();
    next.snapshot.software_gain_db = -6.0;
    next.snapshot.gain_ramp_frames = 2;
    let (returned, host) = std::sync::mpsc::sync_channel(1);
    source.apply_settings(next, &returned).unwrap();
    assert!(
        original.upgrade().is_some(),
        "the host must retain the displaced settings"
    );
    drop(host.try_recv().unwrap());
    assert!(original.upgrade().is_none());
    assert_eq!(source.settings.snapshot.epochs, epochs);
    let mut samples = [1.0; 4];
    source.gain.process_f64(&mut samples, 2).unwrap();
    let gain = 10.0_f64.powf(-6.0 / 20.0);
    assert_eq!(
        samples,
        [(1.0 + gain) / 2.0, (1.0 + gain) / 2.0, gain, gain]
    );
    for muted in [true, false] {
        let mut stale = source.settings.clone();
        stale.snapshot.epochs = epochs.next_session().unwrap();
        stale.snapshot.software_gain_db = -20.0;
        stale.snapshot.gain_ramp_frames = 0;
        stale.snapshot.muted = muted;
        let rejected = stale.snapshot.zone_id.as_str().as_ptr();
        source.apply_settings(stale, &returned).unwrap();
        let retired = host.try_recv().unwrap();
        assert_eq!(retired.snapshot.zone_id.as_str().as_ptr(), rejected);
        assert_eq!(source.settings.snapshot.epochs, epochs);
        assert!(source.settings.snapshot.muted);
        assert_eq!(source.settings.snapshot.software_gain_db, -6.0);
        assert_eq!(source.settings.snapshot.gain_ramp_frames, 2);
    }
    connection.finish();
}

pub(in crate::worker) struct Media<'a> {
    connection: &'a mut Connection,
    mapping: UsableMapping,
    now: i64,
    sent_frames: u64,
}

impl<'a> Media<'a> {
    fn new(connection: &'a mut Connection) -> Self {
        // Stream/start and activation used the real clock. Begin beyond their server timestamps.
        let now = connection.peer.server_now_us();
        let mapping = media_mapping(connection.source.reducer.binding.clock(), now);
        let media = Self {
            connection,
            mapping,
            now,
            sent_frames: 0,
        };
        OUTPUT_TIME.set(Some(media.instant(now)));
        media
    }

    pub(in crate::worker) fn now(&self) -> i64 {
        self.now
    }

    fn instant(&self, timestamp: i64) -> Instant {
        self.connection.source.clock.origin + Duration::from_micros(timestamp.try_into().unwrap())
    }

    fn render(&mut self) {
        let source = &mut self.connection.source;
        source.advance(self.mapping).unwrap();
        loop {
            let before = source.submitted_frames;
            if !source.write(Some(self.mapping)).unwrap() || source.submitted_frames == before {
                break;
            }
        }
    }

    fn advance_to(&mut self, timestamp: i64) {
        while self.now < timestamp {
            self.render();
            self.now = timestamp.min(self.now + 250);
            OUTPUT_TIME.set(Some(self.instant(self.now)));
        }
    }

    pub(in crate::worker) fn idle(&mut self, duration: Duration) {
        self.advance_to(self.now + i64::try_from(duration.as_micros()).unwrap());
        self.render();
    }

    pub(in crate::worker) fn observed(&mut self) -> SendspinSourceObservation {
        let source = &mut self.connection.source;
        wait("the worker publishes its observation", || {
            let PeriodInput::Ready { player, .. } = source.poll_inputs().unwrap() else {
                return false;
            };
            source.publish(player).unwrap();
            true
        });
        source.published
    }

    pub(in crate::worker) fn clear(&mut self) {
        self.connection.peer.clear_stream_at(self.now, None);
        let source = &mut self.connection.source;
        wait("the worker handles the full clear", || {
            matches!(source.poll_inputs().unwrap(), PeriodInput::Ready { .. })
                && source.clear_held_frames.is_some()
        });
    }

    fn admit(&mut self, chunk: &[u8], timestamp: i64) {
        let source = &mut self.connection.source;
        let before = source.reducer.timeline.usage().allocated_frames;
        self.connection.peer.send_chunk(timestamp, chunk);
        wait("the worker admits this chunk", || {
            matches!(source.poll_inputs().unwrap(), PeriodInput::Ready { .. })
                && source.reducer.timeline.usage().allocated_frames > before
        });
        self.sent_frames += (chunk.len() / 4) as u64;
    }

    /// Let the worker see the chunk early, then withhold its next tick until after the target.
    pub(in crate::worker) fn wake_late(&mut self, chunk: &[u8], lead_us: i64, late_us: i64) -> i64 {
        let target = self.now + lead_us;
        self.admit(chunk, target);
        self.render();
        self.now = target + late_us;
        OUTPUT_TIME.set(Some(self.instant(self.now)));
        self.render();
        target
    }

    /// Sends 25 ms packets at the configured cadence. A live source can catch up after a gap.
    fn stream(&mut self, pcm: &[u8], timestamp: i64, send_at: i64, cadence_us: i64) {
        for (i, chunk) in pcm.chunks(CHUNK_FRAMES * 4).enumerate() {
            self.advance_to(send_at + i as i64 * cadence_us);
            self.admit(chunk, timestamp + i as i64 * 25_000);
            self.render();
        }
        let deadline = timestamp + (pcm.len() / 4) as i64 * 1_000_000 / 48_000 + 1_000_000;
        while self
            .connection
            .source
            .reducer
            .timeline
            .usage()
            .allocated_frames
            != 0
        {
            assert!(
                self.now < deadline,
                "the worker did not place all sent audio in media time"
            );
            self.advance_to(self.now + 250);
            self.render();
        }
        let placed = self.observed();
        let timing = placed.timing;
        assert_eq!(
            placed.submitted_frames + timing.dropped_frames + timing.correction_dropped_frames,
            self.sent_frames
                + timing.inserted_silence_frames
                + timing.idle_silence_frames
                + timing.correction_repeated_frames,
            "the output accounts for every sent frame",
        );
    }

    pub(in crate::worker) fn burst(&mut self, pcm: &[u8], lead_us: i64) -> Instant {
        let first = self.now + lead_us;
        self.stream(pcm, first, self.now, 5_000);
        self.instant(first)
    }

    /// Cut a live stream with both a partially written packet and whole packets still queued.
    pub(in crate::worker) fn cut_live(
        &mut self,
        old: &[u8],
        replacement: &[u8],
    ) -> (std::ops::Range<usize>, usize) {
        const LEAD_US: i64 = 200_000;
        let start = self.now;
        let (packets, remainder) = old.as_chunks::<{ CHUNK_FRAMES * 4 }>();
        assert!(remainder.is_empty());
        for (index, packet) in packets.iter().enumerate() {
            let send_at = start + index as i64 * 25_000;
            self.advance_to(send_at);
            self.admit(packet, send_at + LEAD_US);
            self.render();
        }
        let before = self.now;
        let accepted = loop {
            self.idle(Duration::from_micros(250));
            let state = self.observed();
            let padding = state.timing.idle_silence_frames + state.timing.inserted_silence_frames;
            let accepted = state.submitted_frames - padding;
            if !accepted.is_multiple_of(CHUNK_FRAMES as u64) {
                break accepted;
            }
            assert!(
                self.now - before < 25_000,
                "expected a partially written packet"
            );
        };
        assert!(self.sent_frames - accepted > CHUNK_FRAMES as u64);
        let cursor = self
            .connection
            .source
            .progress()
            .unwrap()
            .restart_cursor
            .unwrap();
        let elapsed_us = u64::try_from(self.now - (start + LEAD_US)).unwrap();
        let first_frame = cursor - elapsed_us * 48_000 / 1_000_000;
        self.clear();
        assert!(self.observed().timing.clear_held_frames.unwrap() > 0);
        // Only the accepted prefix survives the clear in the fixture's frame accounting.
        self.sent_frames = accepted;
        self.stream(replacement, self.now + LEAD_US, self.now, 25_000);
        self.idle(Duration::from_millis(225));
        let replacement_frame = cursor + (LEAD_US as u64 * 48_000 / 1_000_000);
        (
            first_frame as usize..(first_frame + accepted) as usize,
            replacement_frame as usize,
        )
    }

    pub(in crate::worker) fn live(&mut self, pcm: &[u8], timestamp: i64) -> i64 {
        self.stream(pcm, timestamp, timestamp - 300_000, 25_000);
        timestamp + (pcm.len() / 4) as i64 * 1_000_000 / 48_000
    }
}

pub(in crate::worker) fn play(
    settings: Settings,
    pcm: &[u8],
    scenario: Scenario,
) -> SendspinTiming {
    let mut connection = Connection::start(
        settings,
        matches!(scenario, Scenario::Drift { correct: true }),
    );
    if matches!(scenario, Scenario::RestartDuringValidation) {
        graph_preview_across_restart(&mut connection.source, &mut connection.peer);
    }
    if matches!(
        scenario,
        Scenario::PrecisionChangeWithActiveGraph { .. } | Scenario::StaleGraphCommit
    ) {
        exercise_graph_commit(&mut connection, scenario);
        connection.network.retire().unwrap();
        return connection.source.published.timing;
    }
    let mut media = connection.media();
    let lead = if matches!(scenario, Scenario::Drift { .. }) {
        300_000
    } else {
        200_000
    };
    media.stream(pcm, media.now + lead, media.now, 25_000);
    if matches!(scenario, Scenario::ClearAfterAnchor) {
        media.clear();
    }
    connection.finish()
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

fn exercise_graph_commit(connection: &mut Connection, scenario: Scenario) {
    use earph_core::{graph_control::GraphPrepared, ids::PreparedGraphId};
    let source = &mut connection.source;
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
    // Give the command sole ownership so a premature drop on the playback thread is observable.
    let preview = Arc::new((*ready.preview).clone());
    let command_preview = Arc::downgrade(&preview);
    let mut activation = GraphActivationRequest {
        renderer_application: None,
        request_id: request.request_id,
        previous_binding: request.binding,
        epochs: settings.snapshot.epochs,
        prepared: GraphPrepared {
            token: PreparedGraphId::new("sendspin-precision-test").unwrap(),
            expires_monotonic_ns: u64::MAX,
            preview,
        },
    };
    let stale = matches!(scenario, Scenario::StaleGraphCommit);
    let returned_zone = if stale {
        activation.previous_binding.epochs = activation.epochs;
        &settings.snapshot.zone_id
    } else {
        &source.settings.snapshot.zone_id
    }
    .as_str()
    .as_ptr();
    let epochs = activation.epochs;
    let id = activation.request_id.clone();
    source
        .activate_graph(settings, activation, ready.pipeline.unwrap())
        .unwrap();
    assert!(
        command_preview.upgrade().is_some(),
        "the playback worker must return graph command storage to the host"
    );
    let (returned, result) = connection
        .reports
        .try_iter()
        .find_map(|event| match event {
            Event::SendspinGraphFinished {
                _settings,
                activation,
                result,
            } => {
                assert_eq!(activation.epochs, epochs);
                assert_eq!(activation.request_id, id);
                Some((_settings, result))
            }
            _ => None,
        })
        .expect("graph command completion");
    assert_eq!(returned.snapshot.zone_id.as_str().as_ptr(), returned_zone);
    assert!(
        command_preview.upgrade().is_none(),
        "reading the receipt releases the command"
    );
    let Scenario::PrecisionChangeWithActiveGraph { stop_fails } = scenario else {
        assert_eq!(result.err().unwrap().code, ErrorCode::StaleSession);
        assert!(source.pipeline.is_none());
        return;
    };
    assert!(result.is_ok());
    let peer = &mut connection.peer;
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
