// ABOUTME: Count Rust heap operations across local seek and prepared graph transactions.
// ABOUTME: Include completion polls and keep setup, observer reads and scheduler waits outside the counts.
#[test]
fn measure_warmed_pcm_seek_and_graph_replacement() {
    use earph_step_allocations::tracked;

    fn measure(
        name: &str,
        playback: &mut Playback,
        events: &SyncSender<Event>,
        begin: impl FnOnce(&mut Playback) -> Result<(), EngineError>,
    ) {
        let deadline = Instant::now() + Duration::from_secs(3);
        eprintln!("MEASURE begin {name}");
        let (result, dispatch) = tracked(|| begin(playback));
        result.unwrap();
        let mut total = dispatch;
        while playback.seeking.is_some() {
            let (completed, counts) = tracked(|| playback.poll_local_seek(events));
            total.allocations += counts.allocations;
            total.frees += counts.frees;
            if !completed.unwrap() {
                assert!(Instant::now() < deadline);
                thread::park_timeout(deadline.saturating_duration_since(Instant::now()));
            }
        }
        eprintln!(
            "MEASURE end {name} alloc={} free={} dispatch={}/{}",
            total.allocations, total.frees, dispatch.allocations, dispatch.frees
        );
    }

    let (mut playback, events, receiver) = prepared_nonzero_frames(16_384);
    playback.settings.snapshot.muted = false;
    playback.set_gain().unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while playback.stream_position < 256 {
        assert!(!playback.step(&events).unwrap());
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    let warm = playback.stream_position;
    receiver.try_iter().for_each(drop);
    let mut seek = playback.settings.clone();
    seek.snapshot.epochs = seek.snapshot.epochs.next_stream().unwrap();
    seek.snapshot.transport = TransportState::Paused;
    seek.snapshot.muted = true;
    seek.playing = false;
    measure("seek", &mut playback, &events, |source| {
        source.begin_reposition(seek, Some(17), &events, true)
    });
    assert_eq!(playback.source_position, 17);
    assert!(
        receiver
            .try_iter()
            .any(|event| matches!(event, Event::Paused { .. }))
    );

    for name in ["first_graph", "replace_graph"] {
        let observation = playback.observe().unwrap();
        let (settings, activation, pipeline) = prepare_activation(&playback.settings, &observation);
        let old = playback.installed_graph_epoch;
        measure(name, &mut playback, &events, |source| {
            source.begin_graph_activation(settings, activation, pipeline, &events)
        });
        assert_eq!(playback.installed_graph_epoch, old + 1);
        playback.settings.snapshot.graph_epoch = playback.installed_graph_epoch;
        receiver.try_iter().for_each(drop);
    }
    eprintln!(
        "MEASURE verified warmed_frames={warm} seek=17 graph_epoch={}",
        playback.installed_graph_epoch
    );
}
