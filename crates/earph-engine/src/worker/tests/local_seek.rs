// ABOUTME: Holds a real local decoder seek while ordinary controls and cancellations reach the worker.
// ABOUTME: Checks exact target acknowledgements and graph order on a private software output.
use super::*;

fn muted_worker_for_seek() -> (Worker, Settings, Vec<QueueEntry>, PlaybackObservation) {
    let (mut state, queue) = local_source_fixture(1);
    state.snapshot.muted = true;
    let entries = queue.snapshot().entries;
    let mut worker = Worker::spawn();
    worker.view.lock().unwrap().publish(queue.snapshot());
    worker
        .send(Action::Start {
            settings: state.clone(),
            entries: entries.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let event = worker
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        if let Event::Ready { observation, .. } = event {
            return (worker, state, entries, observation.pcm().unwrap().clone());
        }
    }
}

fn hold_worker_seek(worker: &mut Worker) -> local_decode::HeldRead {
    let (reply, gate) = mpsc::sync_channel(1);
    worker.send(Action::HoldNextPcmSeek(reply)).unwrap();
    gate.recv_timeout(Duration::from_secs(2)).unwrap()
}

#[test]
fn seek_after_a_held_graph_replacement_keeps_its_target_and_acknowledgement_order() {
    let (mut worker, state, _, observation) = muted_worker_for_seek();
    let (first, activate, pipeline) = prepare_activation(&state, &observation);
    worker
        .send(Action::ActivateGraph {
            settings: first.clone(),
            activation: activate,
            pipeline,
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut state = first;
    let observation = loop {
        let event = worker
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        if let Event::GraphActivated(ack) = event {
            break ack.observation;
        }
    };
    state.snapshot.graph_epoch += 1;
    let (held, release, exited) = hold_worker_seek(&mut worker);
    let (replacement, activation, pipeline) = prepare_activation(&state, &observation);
    let replacing = activation.request_id.clone();
    worker
        .send(Action::ActivateGraph {
            settings: replacement.clone(),
            activation,
            pipeline,
        })
        .unwrap();
    held.recv_timeout(Duration::from_secs(2)).unwrap();
    let mut seek = replacement;
    seek.snapshot.epochs = seek.snapshot.epochs.next_stream().unwrap();
    seek.snapshot.graph_epoch += 1;
    let epochs = seek.snapshot.epochs;
    worker
        .send(Action::Seek {
            settings: seek,
            position: 17,
        })
        .unwrap();
    while let Ok(event) = worker.events.try_recv() {
        assert!(!matches!(
            event,
            Event::Paused { .. } | Event::GraphActivated(_)
        ));
    }
    release.send(()).unwrap();
    exited.recv_timeout(Duration::from_secs(2)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut installed = false;
    loop {
        let event = worker
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        match event {
            Event::GraphActivated(ack) => {
                assert_eq!(ack.request_id, replacing);
                installed = true;
            }
            Event::Paused {
                epochs: seen,
                observation,
            } => {
                assert!(installed);
                assert_eq!(seen, epochs);
                assert_eq!(observation.pcm().unwrap().source_position_frames, 17);
                break;
            }
            Event::Failed { error, .. } => panic!("control failed: {error:?}"),
            _ => {}
        }
    }
}
#[test]
fn decoder_seek_failure_reports_the_source_error_without_acknowledging_the_target() {
    let (mut worker, mut state, _, _) = muted_worker_for_seek();
    state.snapshot.epochs = state.snapshot.epochs.next_stream().unwrap();
    let epochs = state.snapshot.epochs;
    worker
        .send(Action::Seek {
            settings: state,
            position: 66,
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match worker
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            Event::Failed {
                epochs: observed,
                error,
                ..
            } => {
                assert_eq!(observed, epochs);
                assert_eq!(error.code, ErrorCode::AssetInvalid);
                break;
            }
            Event::Paused { .. } => panic!("failed seek acknowledged a position"),
            _ => {}
        }
    }
}

#[test]
fn seek_without_a_live_source_keeps_requested_ids_or_reports_an_unbound_failure() {
    let (mut state, _) = local_source_fixture(1);
    state.snapshot.owner_id = Some(OwnerId::new("é".repeat(64)).unwrap());
    state.snapshot.session_id = Some(SessionId::new("ñ".repeat(64)).unwrap());
    state.snapshot.active_entry_id = Some(QueueEntryId::new("entry-from-request").unwrap());
    state.snapshot.graph_epoch = 7;
    state.snapshot.device_epoch = 3;
    for missing in [None, Some("session"), Some("entry")] {
        let mut settings = state.clone();
        if missing == Some("session") {
            settings.snapshot.session_id = None;
        }
        if missing == Some("entry") {
            settings.snapshot.active_entry_id = None;
        }
        let mut worker = Worker::spawn();
        worker
            .send(Action::Seek {
                settings,
                position: 17,
            })
            .unwrap();
        let event = worker.events.recv_timeout(Duration::from_secs(2)).unwrap();
        let Event::Failed {
            epochs,
            token,
            error,
            observation,
        } = event
        else {
            panic!("expected a failed seek");
        };
        assert_eq!(epochs, state.snapshot.epochs);
        assert_eq!(error, ENDED);
        assert!(observation.is_none());
        if missing.is_some() {
            assert!(token.is_none());
        } else {
            let token = token.unwrap();
            assert_eq!(token.owner_id, state.snapshot.owner_id);
            assert_eq!(Some(token.session_id), state.snapshot.session_id);
            assert_eq!(Some(token.final_entry_id), state.snapshot.active_entry_id);
            assert_eq!(token.origin_epochs, epochs);
            assert_eq!(token.graph_epoch, 7);
            assert_eq!(token.device_epoch, 3);
        }
    }
}

#[test]
fn stop_takeover_and_shutdown_wake_a_held_seek_with_another_command_queued() {
    for operation in ["stop", "takeover", "shutdown"] {
        let (mut worker, mut state, entries, _) = muted_worker_for_seek();
        let (held, release, exited) = hold_worker_seek(&mut worker);
        state.snapshot.epochs = state.snapshot.epochs.next_stream().unwrap();
        let seeking = state.snapshot.epochs;
        worker
            .send(Action::Seek {
                settings: state.clone(),
                position: 17,
            })
            .unwrap();
        held.recv_timeout(Duration::from_secs(2)).unwrap();
        state.snapshot.epochs = state.snapshot.epochs.next_stream().unwrap();
        let second = state.snapshot.epochs;
        let queued_seek = Action::Seek {
            settings: state.clone(),
            position: 29,
        };
        assert!(!queued_seek.is_safety());
        worker.send(queued_seek).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        match operation {
            "shutdown" => {
                worker.send(Action::Shutdown).unwrap();
                while !worker.join.as_ref().unwrap().is_finished() {
                    assert!(
                        Instant::now() < deadline,
                        "shutdown waited for held decoder"
                    );
                    thread::yield_now();
                }
            }
            "stop" => {
                state.snapshot.epochs = state.snapshot.epochs.next_stream().unwrap();
                worker
                    .send(Action::Stop(StopRequest {
                        request_id: RequestId::new("stop-during-seek").unwrap(),
                        settings: state.clone(),
                    }))
                    .unwrap();
                loop {
                    let event = worker
                        .events
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .unwrap();
                    match event {
                        Event::Stopped { epochs, .. } => {
                            assert_eq!(epochs, state.snapshot.epochs);
                            break;
                        }
                        Event::Paused { epochs, .. } if epochs == seeking || epochs == second => {
                            panic!("cancelled seek acknowledged")
                        }
                        Event::StopFailed { error, .. } => panic!("stop failed: {error:?}"),
                        _ => {}
                    }
                }
            }
            _ => {
                state.snapshot.epochs = state.snapshot.epochs.next_session().unwrap();
                worker
                    .send(Action::Start {
                        settings: state.clone(),
                        entries,
                        cancel: Arc::new(AtomicBool::new(false)),
                    })
                    .unwrap();
                loop {
                    let event = worker
                        .events
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .unwrap();
                    match event {
                        Event::Ready { epochs, .. } => {
                            assert_eq!(epochs, state.snapshot.epochs);
                            break;
                        }
                        Event::Paused { epochs, .. } if epochs == seeking || epochs == second => {
                            panic!("replaced seek acknowledged")
                        }
                        _ => {}
                    }
                }
            }
        }
        release.send(()).unwrap();
        exited.recv_timeout(Duration::from_secs(2)).unwrap();
    }
}

#[test]
fn pcm_seek_returns_to_the_worker_before_the_decoder_acknowledges() {
    let (mut playback, events, receiver) = prepared_nonzero_frames(4096);
    let Reader::Local { source, .. } = &mut playback.current.file else {
        unreachable!()
    };
    let (held, release, exited) = source.hold_next_seek();
    receiver.try_iter().for_each(drop);
    let mut settings = playback.settings.clone();
    settings.snapshot.epochs = settings.snapshot.epochs.next_stream().unwrap();
    settings.snapshot.muted = true;
    settings.playing = false;
    let (returned, wait) = mpsc::sync_channel(1);
    let control = thread::spawn(move || {
        held.recv_timeout(Duration::from_secs(2)).unwrap();
        let returned_before_release = wait.recv_timeout(Duration::from_secs(1)).is_ok();
        release.send(()).unwrap();
        exited.recv_timeout(Duration::from_secs(2)).unwrap();
        returned_before_release
    });
    playback
        .begin_reposition(settings, Some(17), &events, true)
        .unwrap();
    let _ = returned.try_send(());
    assert!(
        control.join().unwrap(),
        "seek held the renderer until the decoder was released"
    );
    assert!(
        !receiver
            .try_iter()
            .any(|event| matches!(event, Event::Paused { .. }))
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        assert!(Instant::now() < deadline);
        assert!(!playback.step(&events).unwrap());
        if let Some(observation) = receiver.try_iter().find_map(|event| match event {
            Event::Paused { observation, .. } => Some(observation),
            _ => None,
        }) {
            assert_eq!(observation.pcm().unwrap().source_position_frames, 17);
            break;
        }
        thread::yield_now();
    }
}
