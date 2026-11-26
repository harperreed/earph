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

    // The peer still delivers every chunk over its socket. Only media time is stepped.
    // Keep server time beyond the startup mapping already seen by the timeline.
    let start = peer.server_now_us();
    let mapping = media_mapping(binding, start);
    let mut now = start;
    let mut chunks = pcm.chunks(CHUNK_FRAMES * 4).peekable();
    let lead_us = match scenario {
        Scenario::Drift { .. } => 300_000,
        Scenario::ClearAfterAnchor => 200_000,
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
