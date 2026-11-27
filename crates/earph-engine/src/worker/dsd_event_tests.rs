// ABOUTME: Checks the worker's production event capacity against the largest local DSD queue.
// ABOUTME: Reads the original preparation and Stop receipts only after the worker exits.
use super::*;

fn wait_for(predicate: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !predicate() {
        assert!(
            Instant::now() < deadline,
            "worker did not reach the expected state"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn shutdown_preserves_a_full_dsd_queue_and_its_bound_stop() {
    let Some(directory) = dsd_tests::isolate(
        "worker::dsd_event_tests::shutdown_preserves_a_full_dsd_queue_and_its_bound_stop",
    ) else {
        return;
    };
    let path = directory.join("silent.dff");
    std::fs::write(&path, dsd_tests::containers::dff(&[0x69; 248], 2_822_400)).unwrap();
    let (settings, entries, _) = dsd_tests::fixture(&vec![path; 256], "capture");
    let mut worker = Worker::spawn();
    worker.view.lock().unwrap().replace_entries(entries.clone());
    // Leave one host slot for source preparation. The process never polls its event receiver.
    for stream in 1..HOST_EVENT_CAPACITY {
        wait_for(|| worker.has_capacity_for(true, 1));
        let mut prior = settings.clone();
        prior.snapshot.epochs.stream = stream as u64;
        worker
            .send(Action::Stop(StopRequest {
                request_id: RequestId::new(format!("prior-{stream}")).unwrap(),
                settings: prior,
            }))
            .unwrap();
    }
    wait_for(|| worker.has_capacity_for(false, 1));
    worker
        .send(Action::Start {
            settings: settings.clone(),
            entries: entries.clone(),
            cancel: Arc::default(),
        })
        .unwrap();
    wait_for(|| !worker.event_pressure.allows(false, 1));
    let stop = RequestId::new("stop-after-queue-preparation").unwrap();
    worker
        .send(Action::Stop(StopRequest {
            request_id: stop.clone(),
            settings: settings.clone(),
        }))
        .unwrap();
    wait_for(|| worker.queued.load(Ordering::Acquire) == 0);
    worker.announce_shutdown();
    worker.send(Action::Shutdown).unwrap();
    wait_for(|| worker.join.as_ref().unwrap().is_finished());

    for stream in 1..HOST_EVENT_CAPACITY {
        assert!(
            matches!(worker.events.try_recv(), Ok(Event::Stopped {epochs, ..}) if epochs.stream == stream as u64)
        );
    }
    let source = &settings.snapshot;
    let ready_item = |entry: &QueueEntry| {
        assert!(matches!(worker.events.try_recv(), Ok(Event::Item {
            epochs, id, status: PreparationStatus::DsdReady { .. }, labels: None, cover: None
        }) if epochs == source.epochs && id == entry.id));
    };
    for entry in &entries {
        ready_item(entry);
    }
    // Opening the selected decoder publishes its actual format again, then reserves its successor.
    ready_item(&entries[0]);
    assert!(
        matches!(worker.events.try_recv(), Ok(Event::Reserved {epochs, active, next: Some(next)})
        if epochs == source.epochs && active == entries[0].id && next == entries[1].id)
    );
    ready_item(&entries[1]);
    assert!(
        matches!(worker.events.try_recv(), Ok(Event::Ready { epochs, observation: LocalPlaybackObservation::Dsd(facts)})
        if epochs == source.epochs && facts.source_entry_id == entries[0].id && facts.output.is_none())
    );
    let Event::Failed {
        token: Some(token),
        error,
        observation: Some(LocalPlaybackObservation::Dsd(facts)),
        ..
    } = worker.events.try_recv().unwrap()
    else {
        panic!("expected the DSD pressure failure")
    };
    assert_eq!(error, event_delivery::EXHAUSTED);
    assert!(token.matches_source(source));
    assert_eq!(token.origin_epochs, source.epochs);
    assert_eq!(token.final_entry_id, entries[0].id);
    assert_eq!(facts.source_position_bits, 0);
    assert!(facts.output.is_none());
    assert!(
        matches!(worker.events.try_recv(), Ok(Event::StopFailed {request, token: bound, error, ..})
        if request.request_id == stop && bound == token && request.matches_source(&token) && error == event_delivery::EXHAUSTED)
    );
    assert!(matches!(
        worker.events.try_recv(),
        Err(TryRecvError::Disconnected)
    ));
    assert!(!directory.join("capture.dop").exists());
}
