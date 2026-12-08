// ABOUTME: Drives the playback owner step by step across a queue format change on the null device.
// ABOUTME: Covers cancel, pause, seek, mute, and a graph conflict around the output reopen.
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
    view.lock().unwrap().replace_entries(entries.clone());
    let (events, receiver) = mpsc::sync_channel(1024);
    let playback = Playback::prepare(
        settings,
        entries,
        &mut None,
        Arc::new(AtomicBool::new(false)),
        view,
        Arc::default(),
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
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if done(playback) {
            return Ok(false);
        }
        if playback.step(events)? {
            return Ok(true);
        }
        assert!(
            Instant::now() < deadline,
            "playback timed out in {:?} at frame {} (waiting for source: {})",
            playback.phase,
            playback.stream_position,
            playback.waiting_for_source
        );
        if playback.waiting_for_source {
            thread::sleep(Duration::from_millis(1));
        }
    }
}
fn reopened(playback: &Playback) -> bool {
    playback.format().sample_rate_hz() == 44_100
}
fn closed(playback: &Playback) -> bool {
    playback.phase == RenderPhase::Reconfiguring
}
/// The settings that the session sends after it gave the change its next stream epoch.
fn next_epoch(playback: &Playback) -> Settings {
    let mut settings = playback.settings.clone();
    settings.snapshot.epochs = settings.snapshot.epochs.next_stream().unwrap();
    settings
}

#[test]
fn a_failed_route_change_leaves_the_old_device_closed() {
    let (mut playback, events, reader) = rate_change();
    reader.try_iter().for_each(drop);
    let mut settings = next_epoch(&playback);
    // A Linux fixture cannot open the Core Audio backend.
    settings.snapshot.output.as_mut().unwrap().backend =
        earph_core::control::OutputBackend::CoreAudio;
    let error = playback.change_output(settings, 0, &events).unwrap_err();
    assert_eq!(error.code, ErrorCode::CapabilityUnsupported);
    assert!(playback.output.suspend(playback.epochs()).is_err());
    assert!(
        !reader.try_iter().any(|event| matches!(
            event,
            Event::Item {
                status: PreparationStatus::Failed { .. },
                ..
            }
        )),
        "an unavailable output must not invalidate the track"
    );
}

#[test]
fn a_cancel_while_the_output_is_closed_for_a_format_change_opens_no_output() {
    let (mut playback, events, receiver) = rate_change();
    assert!(!step_until(&mut playback, &events, closed).unwrap());
    // The worker holds the closed output until the session answers.
    for _ in 0..8 {
        assert!(!playback.step(&events).unwrap());
    }
    playback.cancel.store(true, Ordering::Release);
    let late = next_epoch(&playback);
    playback.apply_settings(late, &events).unwrap();
    assert!(playback.step(&events).unwrap());
    let events: Vec<_> = receiver.try_iter().collect();
    let closing = |event: &Event| matches!(event, Event::Reconfiguring { .. });
    let reported = events.iter().position(closing).unwrap();
    let opened = |event: &Event| matches!(event, Event::Ready { .. } | Event::Paused { .. });
    assert!(!events[reported..].iter().any(opened));
    assert!(!reopened(&playback));
    // The first output stays closed: a closed ALSA output cannot suspend.
    let epochs = playback.epochs();
    assert!(playback.output.suspend(epochs).is_err());
    assert_eq!(playback.failure_observation().submitted_frames, 65);
}

#[test]
fn a_control_that_meets_the_closed_output_reopens_it_in_the_next_epoch() {
    for control in ["settings", "mute", "pause", "seek"] {
        let (mut playback, events, receiver) = rate_change();
        let entries = playback.view.lock().unwrap().owned_entries();
        let original = playback.settings.clone();
        assert!(!step_until(&mut playback, &events, closed).unwrap());
        receiver.try_iter().for_each(drop);
        let mut next = next_epoch(&playback);
        match control {
            "mute" => {
                // The mute left before the session saw the close. It opens nothing.
                let mut muted = original.clone();
                muted.snapshot.muted = true;
                playback.apply_settings(muted, &events).unwrap();
                assert!(closed(&playback) && receiver.try_recv().is_err());
                next.snapshot.muted = true;
                playback.apply_settings(next.clone(), &events).unwrap();
            }
            "pause" => {
                next.playing = false;
                playback
                    .reposition(next.clone(), None, &events, true)
                    .unwrap();
            }
            "seek" => playback
                .reposition(next.clone(), Some(17), &events, true)
                .unwrap(),
            _ => playback.apply_settings(next.clone(), &events).unwrap(),
        }
        let (epochs, held) = receiver
            .try_iter()
            .find_map(|event| match event {
                Event::Ready {
                    epochs,
                    observation,
                }
                | Event::Paused {
                    epochs,
                    observation,
                } => Some((epochs, observation.pcm().unwrap().clone())),
                _ => None,
            })
            .unwrap();
        // A seek targets the drained track. Everything else continues the queue.
        let (entry, position, rate) = if control == "seek" {
            (0, 17, 48_000)
        } else {
            (1, 0, 44_100)
        };
        assert_eq!(epochs, next.snapshot.epochs, "{control}");
        assert_eq!(held.source_entry_id, entries[entry].id, "{control}");
        assert_eq!(held.source_position_frames, position);
        assert_eq!(held.format.sample_rate_hz(), rate);
        assert_eq!(held.submitted_frames, 0);
        assert_eq!(playback.period.header().epochs, next.snapshot.epochs);
        if matches!(control, "mute" | "pause") {
            for _ in 0..8 {
                assert!(!playback.step(&events).unwrap());
            }
            assert_eq!(playback.stream_position, 0);
            next.playing = true;
            next.snapshot.muted = false;
            playback.apply_settings(next, &events).unwrap();
        }
        if control == "seek" {
            // The rest of the drained track plays, and the output closes for the change again.
            assert!(!step_until(&mut playback, &events, closed).unwrap());
            assert_eq!(playback.last_counters.submitted, 48);
            let again = next_epoch(&playback);
            playback.apply_settings(again, &events).unwrap();
        }
        assert!(step_until(&mut playback, &events, |_| false).unwrap());
        assert_eq!(playback.phase, RenderPhase::Finished);
        assert!(reopened(&playback));
        assert_eq!(playback.last_counters.submitted, 65);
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
