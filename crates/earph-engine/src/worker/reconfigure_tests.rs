// ABOUTME: Drives the playback owner step by step across a queue format change on the null device.
// ABOUTME: Covers cancel, pause, mute, and a graph conflict around the muted output reopen.
use super::{tests::*, *};

/// Prepares a two-track queue whose second track changes the sample rate.
fn rate_change() -> (Playback, SyncSender<Event>, Receiver<Event>) {
    let (settings, queue) = local_source_fixture(2);
    let entries = queue.snapshot().entries;
    let mut bytes = std::fs::read(&entries[1].path).unwrap();
    bytes[24..28].copy_from_slice(&44_100_u32.to_le_bytes());
    bytes[28..32].copy_from_slice(&176_400_u32.to_le_bytes());
    std::fs::write(&entries[1].path, bytes).unwrap();
    let view = Arc::new(Mutex::new(PlanView::default()));
    view.lock().unwrap().entries = entries.clone();
    let (events, receiver) = mpsc::sync_channel(1024);
    let playback = Playback::prepare(
        settings,
        entries,
        Arc::new(AtomicBool::new(false)),
        view,
        Arc::new(Mutex::new(None)),
        &events,
    )
    .unwrap();
    (playback, events, receiver)
}
/// Steps until `done` holds or the source ends, and returns how the last step ended.
fn step_until(
    playback: &mut Playback,
    events: &SyncSender<Event>,
    done: impl Fn(&Playback) -> bool,
) -> Result<bool, EngineError> {
    for _ in 0..10_000 {
        if done(playback) {
            return Ok(false);
        }
        if playback.step(events)? {
            return Ok(true);
        }
    }
    panic!("playback made no progress");
}
fn reopened(playback: &Playback) -> bool {
    playback.format().sample_rate_hz() == 44_100
}

#[test]
fn a_cancel_while_the_output_is_closed_for_a_format_change_opens_no_output() {
    let (mut playback, events, receiver) = rate_change();
    let (gate, reached, release) = preparation_gate();
    install_preparation_gate(gate);
    let cancel = playback.cancel.clone();
    let stop = thread::spawn(move || {
        reached.recv_timeout(Duration::from_secs(5)).unwrap();
        cancel.store(true, Ordering::Release);
        drop(release);
    });
    assert!(step_until(&mut playback, &events, |_| false).unwrap());
    stop.join().unwrap();
    let events: Vec<_> = receiver.try_iter().collect();
    let closed = events
        .iter()
        .position(|event| matches!(event, Event::Reconfiguring { .. }))
        .unwrap();
    assert!(
        !events[closed..]
            .iter()
            .any(|event| matches!(event, Event::Ready { .. }))
    );
    assert!(!reopened(&playback));
    // The first output stays closed: a closed ALSA output cannot suspend.
    let epochs = playback.epochs();
    assert!(playback.output.suspend(epochs).is_err());
    assert_eq!(playback.failure_observation().submitted_frames, 65);
}

#[test]
fn a_pause_or_mute_around_a_format_change_holds_and_then_finishes_the_queue() {
    for (before_change, pause) in [(false, true), (false, false), (true, true)] {
        let (mut playback, events, receiver) = rate_change();
        let entries = playback.view.lock().unwrap().entries.clone();
        let original = playback.settings.clone();
        let at_boundary = |playback: &Playback| {
            if before_change {
                playback.phase == RenderPhase::BackendDrain && playback.next.is_some()
            } else {
                reopened(playback)
            }
        };
        assert!(!step_until(&mut playback, &events, at_boundary).unwrap());
        // The reopen itself changes neither the mute nor the level.
        assert_eq!(playback.settings.snapshot, original.snapshot);
        receiver.try_iter().for_each(drop);
        let mut hold = original.clone();
        if pause {
            hold.snapshot.epochs = hold.snapshot.epochs.next_stream().unwrap();
            hold.playing = false;
            playback
                .reposition(hold.clone(), None, &events, true)
                .unwrap();
        } else {
            hold.snapshot.muted = true;
            playback.apply_settings(hold.clone(), &events).unwrap();
        }
        let held = receiver
            .try_iter()
            .find_map(|event| match event {
                Event::Paused { observation, .. } => Some(observation.pcm().unwrap().clone()),
                _ => None,
            })
            .unwrap();
        let (entry, position) = if before_change { (0, 65) } else { (1, 0) };
        assert_eq!(held.source_entry_id, entries[entry].id);
        assert_eq!(held.source_position_frames, position);
        assert_eq!(held.submitted_frames, 0);
        for _ in 0..8 {
            assert!(!playback.step(&events).unwrap());
        }
        assert_eq!(playback.stream_position, 0);
        hold.playing = true;
        hold.snapshot.muted = false;
        playback.apply_settings(hold, &events).unwrap();
        assert!(step_until(&mut playback, &events, |_| false).unwrap());
        assert_eq!(playback.phase, RenderPhase::Finished);
        assert!(reopened(&playback));
        assert_eq!(playback.last_counters.submitted, 65);
        let reopens = receiver
            .try_iter()
            .filter(|event| matches!(event, Event::Reconfiguring { .. }));
        assert_eq!(reopens.count(), usize::from(before_change));
    }
}

#[test]
fn a_format_change_under_pcm_processing_refuses_the_next_track_after_the_current_one_drains() {
    let (mut playback, events, receiver) = rate_change();
    let refused = playback.view.lock().unwrap().entries[1].id.clone();
    playback.settings.pcm_processing = true;
    let error = step_until(&mut playback, &events, |_| false).unwrap_err();
    assert_eq!(error.code, ErrorCode::FidelityPolicyConflict);
    assert_eq!(playback.last_counters.submitted, 65);
    assert!(!reopened(&playback));
    let events: Vec<_> = receiver.try_iter().collect();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::Reconfiguring { .. }))
    );
    assert!(events.iter().any(|event| matches!(
        event,
        Event::Item { id, status: PreparationStatus::Failed { code }, .. }
            if *id == refused && *code == ErrorCode::FidelityPolicyConflict
    )));
}
