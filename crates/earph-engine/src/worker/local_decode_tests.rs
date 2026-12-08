// ABOUTME: Exercises local decoder ownership through the ordinary bounded source handoff.
// ABOUTME: Uses a real stereo impulse while one decoder lane holds a different source.
use super::{local_decode::*, *};

fn impulse() -> String {
    format!(
        "{}/../../docs/evidence/dsp/offline-20261124/impulse.wav",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn until<T>(mut poll: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(value) = poll() {
            return value;
        }
        assert!(Instant::now() < deadline, "local source did not advance");
        thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn discarded_track_labels_live_until_the_decoder_retires() {
    let source = tests::owned_silence_waves(1).pop().unwrap();
    let mut wave = std::fs::read(&source).unwrap();
    wave.extend_from_slice(b"LIST\x18\0\0\0INFOINAM\x0c\0\0\0Night Ferry\0");
    let riff_len = (wave.len() - 8) as u32;
    wave[4..8].copy_from_slice(&riff_len.to_le_bytes());
    std::fs::write(&source, wave).unwrap();
    let pool = Decoders::new().unwrap();
    let mut reader = pool.open(
        0,
        source.to_str().unwrap().to_owned(),
        Epochs::default(),
        Arc::new(AtomicBool::new(false)),
    );
    let ready = until(|| reader.ready().unwrap());
    let labels = ready.labels.as_ref().unwrap();
    assert_eq!(labels.title.as_deref(), Some("Night Ferry"));
    let retired = Arc::downgrade(labels);
    drop(ready);
    assert!(
        retired.upgrade().is_some(),
        "discarding Ready freed track labels on the renderer"
    );
    drop(reader);
    until(|| retired.upgrade().is_none().then_some(()));
}

#[test]
fn held_lane_leaves_other_pcm_seekable_and_skips_a_cancelled_successor() {
    let pool = Decoders::new().unwrap();
    let live = Arc::new(AtomicBool::new(false));
    let epochs = Epochs::default().next_session().unwrap();
    let mut held = pool.open(0, impulse(), epochs, live.clone());
    let local_decode::Ready {
        total_frames: frames,
        first,
        ..
    } = until(|| held.ready().unwrap());
    assert_eq!(frames, 8);
    assert_eq!(first.unwrap().integer_sample(0), Some(4096));
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut stale = pool.open(0, impulse(), epochs, cancelled.clone());
    assert!(stale.ready().unwrap().is_none());
    let mut current = pool.open(1, impulse(), epochs, live.clone());
    let first = until(|| current.ready().unwrap()).first;
    assert_eq!(first.unwrap().integer_sample(1), Some(-2048));
    until(|| matches!(current.poll().unwrap(), Poll::End).then_some(()));
    let sought = epochs.next_stream().unwrap();
    current.begin_seek(1, sought).unwrap();
    until(|| current.poll_seek().unwrap().then_some(()));
    let block = until(|| match current.poll().unwrap() {
        Poll::Pending => None,
        Poll::Block(packet) => Some(packet),
        Poll::End => panic!("seek lost the suffix"),
    });
    assert_eq!(
        (
            block.header().epochs,
            block.header().frame_position,
            block.header().frame_count
        ),
        (sought, 1, 7)
    );
    assert_eq!(block.integer_sample(0), Some(0));
    drop(block);
    cancelled.store(true, Ordering::Release);
    assert_eq!(
        stale.ready().unwrap_err().code,
        ErrorCode::OperationCancelled
    );
    drop(stale);
    let mut replacement = pool.open(0, impulse(), sought, live);
    assert!(replacement.ready().unwrap().is_none());
    drop(held);
    let first = until(|| replacement.ready().unwrap()).first;
    let block = first.unwrap();
    assert_eq!(
        (block.header().epochs, block.integer_sample(0)),
        (sought, Some(4096))
    );
}

#[test]
fn unresponsive_file_work_keeps_its_slot_after_shutdown_and_leaves_an_idle_lane_usable() {
    let pool = Decoders::new().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let epochs = Epochs::default().next_session().unwrap();
    let mut held = pool.open(0, impulse(), epochs, cancel.clone());
    let (entered, release, exited) = held.hold_open();
    assert!(held.ready().unwrap().is_none());
    entered.recv_timeout(Duration::from_secs(2)).unwrap();
    drop(held);
    assert_eq!(pool.available(&cancel).unwrap(), 1);
    let mut next = pool.open(1, impulse(), epochs, cancel.clone());
    let (entered_second, release_second, exited_second) = next.hold_open();
    assert!(next.ready().unwrap().is_none());
    entered_second.recv_timeout(Duration::from_secs(2)).unwrap();
    drop(next);
    assert_eq!(
        pool.available(&cancel).unwrap_err().code,
        ErrorCode::SourceBusy
    );
    let (done, finished) = mpsc::sync_channel(1);
    let closer = thread::spawn(move || {
        drop(pool);
        done.send(()).unwrap();
    });
    let released = finished.recv_timeout(Duration::from_secs(2));
    drop(release);
    drop(release_second);
    closer.join().unwrap();
    assert!(
        released.is_ok(),
        "owner shutdown waited for blocked source I/O"
    );
    exited.recv_timeout(Duration::from_secs(2)).unwrap();
    exited_second.recv_timeout(Duration::from_secs(2)).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn held_successor_keeps_the_active_pcm_playing_and_joins_the_exact_samples_after_release() {
    use std::fs;
    let (mut settings, queue) = tests::local_source_fixture(2);
    let entries = queue.snapshot().entries;
    let mut expected = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let mut wav = fs::read(&entry.path).unwrap();
        for (i, sample) in wav[44..].as_chunks_mut::<2>().0.iter_mut().enumerate() {
            sample.copy_from_slice(&((index as i16 + 1) * 1000 + i as i16).to_le_bytes());
        }
        expected.extend_from_slice(&wav[44..]);
        fs::write(&entry.path, wav).unwrap();
    }
    settings.snapshot.software_gain_zero = false;
    settings.snapshot.software_gain_db = 0.0;
    settings.snapshot.gain_ramp_frames = 0;
    let pool = Decoders::new().unwrap();
    let epochs = settings.snapshot.epochs;
    let cancel = Arc::new(AtomicBool::new(false));
    let mut held = pool.open(1, impulse(), epochs, cancel.clone());
    until(|| held.ready().unwrap());
    let view = Arc::new(Mutex::new(PlanView::default()));
    view.lock().unwrap().replace_entries(entries.clone());
    let (events, _receiver) = mpsc::sync_channel(64);
    let capture = Path::new(&entries[0].path).with_file_name("output.pcm");
    let mut play = Playback::prepare(
        settings,
        entries.clone(),
        &mut Some(pool),
        cancel,
        view.clone(),
        Arc::default(),
        &events,
    )
    .unwrap();
    until(|| {
        assert!(!play.step(&events).unwrap());
        (play.waiting_for_source && play.stream_position == 65).then_some(())
    });
    assert_eq!(play.phase, RenderPhase::Feeding);
    assert_eq!(view.lock().unwrap().reserved.as_ref(), Some(&entries[1].id));
    assert_eq!(play.current.local_entry().unwrap().id, entries[0].id);
    drop(held);
    until(|| play.step(&events).unwrap().then_some(()));
    assert_eq!(play.last_counters.submitted, 130);
    drop(play);
    assert_eq!(fs::read(capture).unwrap(), expected);
}

#[cfg(target_os = "linux")]
#[test]
fn playback_fixtures_are_removed_after_a_test_thread_returns_or_panics() {
    let parent = tempfile::tempdir().unwrap();
    let sibling = parent.path().join("keep");
    std::fs::write(&sibling, b"untouched").unwrap();
    for fail in [false, true] {
        thread::scope(|scope| {
            let result = scope
                .spawn(|| {
                    let path = crate::fixture_dir::fixture_dir_in(parent.path());
                    std::fs::write(path.join("capture.pcm"), [0; 16]).unwrap();
                    assert!(!fail, "exercise cleanup during unwinding");
                })
                .join();
            assert_eq!(result.is_err(), fail);
        });
        assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 1);
        assert_eq!(std::fs::read(&sibling).unwrap(), b"untouched");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn live_local_gain_retires_the_previous_settings_on_the_host() {
    let (mut initial, queue) = tests::local_source_fixture(2);
    initial.snapshot.software_gain_zero = false;
    initial.snapshot.software_gain_db = 0.0;
    initial.snapshot.gain_ramp_frames = 0;
    let mut quieter = initial.clone();
    quieter.snapshot.software_gain_db = -6.0206;
    let previous = sendspin_tests::track_settings(&mut initial);

    let queue = queue.snapshot();
    for entry in &queue.entries {
        let mut wav = std::fs::read(&entry.path).unwrap();
        for sample in wav[44..].as_chunks_mut::<2>().0 {
            sample.copy_from_slice(&8192_i16.to_le_bytes());
        }
        std::fs::write(&entry.path, wav).unwrap();
    }
    let capture = Path::new(&queue.entries[0].path).with_file_name("output.pcm");
    let pool = Decoders::new().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut held = pool.open(1, impulse(), initial.snapshot.epochs, cancel.clone());
    until(|| held.ready().unwrap());
    let mut worker = Worker::with_decoders(64, Some(pool));
    worker.view.lock().unwrap().publish(queue.clone());
    worker
        .send(Action::Start {
            settings: initial,
            entries: queue.entries,
            cancel,
        })
        .unwrap();
    until(|| {
        let (_, observation) = worker.progress.take()?;
        (observation.pcm()?.submitted_frames == 65).then_some(())
    });
    worker.send(Action::Settings(quieter)).unwrap();
    until(|| (worker.queued.load(Ordering::Acquire) == 0).then_some(()));
    drop(held);
    until(|| match worker.events.try_recv().ok()? {
        Event::Completed { observation, .. } => {
            assert_eq!(observation.pcm().unwrap().submitted_frames, 130);
            Some(())
        }
        Event::Failed { error, .. } => panic!("local playback failed: {error}"),
        _ => None,
    });

    let expected = [8192_i16, 4096]
        .map(|sample| sample.to_le_bytes().repeat(65 * 2))
        .concat();
    assert_eq!(std::fs::read(capture).unwrap(), expected);
    assert!(
        previous.upgrade().is_some(),
        "playback destroyed the previous settings before host reclamation"
    );
    worker.reclaim_settings();
    assert!(previous.upgrade().is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn real_pcm_worker_stops_and_shuts_down_with_a_stalled_retired_file() {
    let pool = Decoders::new().unwrap();
    let (mut settings, queue) = tests::local_source_fixture(2);
    settings.snapshot.muted = true;
    let epochs = settings.snapshot.epochs;
    let mut held = pool.open(0, impulse(), epochs, Arc::new(AtomicBool::new(false)));
    let (entered, release, exited) = held.hold_open();
    assert!(held.ready().unwrap().is_none());
    entered.recv_timeout(Duration::from_secs(2)).unwrap();
    drop(held);
    let mut worker = Worker::with_decoders(64, Some(pool));
    let queue = queue.snapshot();
    worker.view.lock().unwrap().publish(queue.clone());
    worker
        .send(Action::Start {
            settings: settings.clone(),
            entries: queue.entries,
            cancel: Arc::new(AtomicBool::new(false)),
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let event = worker
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        if matches!(event, Event::Ready { .. }) {
            break;
        }
        assert!(!matches!(event, Event::Failed { .. }));
    }
    let stop = RequestId::new("stop-during-decoder-retirement").unwrap();
    settings.snapshot.epochs = epochs.next_stream().unwrap();
    settings.snapshot.operation = Some(stop);
    worker
        .send(Action::Stop(StopRequest {
            request_id: settings.snapshot.operation.clone().unwrap(),
            settings: settings.clone(),
        }))
        .unwrap();
    loop {
        let event = worker
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        if let Event::Stopped {
            epochs,
            observation,
            ..
        } = event
        {
            assert_eq!(epochs, settings.snapshot.epochs);
            assert_eq!(observation.unwrap().pcm().unwrap().submitted_frames, 0);
            break;
        }
        assert!(!matches!(
            event,
            Event::StopFailed { .. } | Event::Failed { .. }
        ));
    }
    worker.send(Action::Shutdown).unwrap();
    let (closed, finished) = mpsc::sync_channel(1);
    let closer = thread::spawn(move || {
        drop(worker);
        closed.send(()).unwrap();
    });
    let result = finished.recv_timeout(Duration::from_secs(2));
    drop(release);
    closer.join().unwrap();
    assert!(
        result.is_ok(),
        "the real PCM worker waited for deferred file teardown"
    );
    exited.recv_timeout(Duration::from_secs(2)).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn an_unavailable_successor_lane_drains_the_current_track_and_reports_busy() {
    let (settings, queue) = tests::local_source_fixture(2);
    let entries = queue.snapshot().entries;
    let view = Arc::new(Mutex::new(PlanView::default()));
    view.lock().unwrap().replace_entries(entries.clone());
    let pool = Decoders::new().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut held = pool.open(1, impulse(), settings.snapshot.epochs, cancel.clone());
    until(|| held.ready().unwrap());
    let (events, receiver) = mpsc::sync_channel(64);
    let mut playback = Playback::prepare(
        settings,
        entries.clone(),
        &mut Some(pool),
        cancel,
        view,
        Arc::default(),
        &events,
    )
    .unwrap();
    let error = until(|| playback.step(&events).err());
    assert_eq!(error.code, ErrorCode::SourceBusy);
    assert_eq!(playback.last_counters.submitted, 65);
    assert!(receiver.try_iter().any(|event| matches!(event, Event::Item { id, status: PreparationStatus::Failed{code: ErrorCode::SourceBusy}, .. } if id == entries[1].id)));
}

#[test]
fn retired_reader_leaves_no_unread_reply_in_the_next_lanes_epoch() {
    let pool = Decoders::new().unwrap();
    let first_epoch = Epochs::default().next_session().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut retired = pool.open(0, impulse(), first_epoch, cancel.clone());
    let first = until(|| retired.ready().unwrap()).first;
    let held = first.unwrap();

    let second_epoch = first_epoch.next_stream().unwrap();
    let mut replacement = pool.open(0, impulse(), second_epoch, cancel.clone());
    drop(retired);
    // The first reader has an unread EOF and its returned packet is still in use.
    assert!(replacement.ready().unwrap().is_none());
    let pending = pool.open(0, impulse(), first_epoch, cancel);
    drop(pending);
    drop(held);

    let first = until(|| replacement.ready().unwrap()).first;
    let first = first.unwrap();
    assert_eq!(first.header().epochs, second_epoch);
    assert_eq!(first.header().frame_count, 8);
    assert_eq!(first.integer_sample(0), Some(4096));
    until(|| matches!(replacement.poll().unwrap(), Poll::End).then_some(()));
    let sought = second_epoch.next_stream().unwrap();
    replacement.begin_seek(2, sought).unwrap();
    until(|| replacement.poll_seek().unwrap().then_some(()));
    let suffix = until(|| match replacement.poll().unwrap() {
        Poll::Block(block) => Some(block),
        Poll::Pending => None,
        Poll::End => panic!("replacement consumed a stale EOF"),
    });
    assert_eq!(
        (suffix.header().epochs, suffix.header().frame_count),
        (sought, 6)
    );
}
