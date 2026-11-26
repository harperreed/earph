// ABOUTME: Counts thread-local heap operations in actual DSD owner periods at a private file output.
// ABOUTME: Separates warmed source packing from the rest of the native owner iteration.
#[test]
fn measure_carrier_periods_in_the_dsd_owner() {
    use earph_step_allocations::tracked;
    use std::collections::BTreeMap;

    let Some(directory) = isolate("worker::dsd::tests::measure_carrier_periods_in_the_dsd_owner")
    else {
        return;
    };
    let bytes: Vec<u8> = (0..(31 * 4 * 32 + 28))
        .map(|i| ((i * 7 + i / 3) % 251) as u8)
        .collect();
    let path = directory.join("source.dff");
    std::fs::write(&path, containers::dff(&bytes, 2_822_400)).unwrap();
    let (settings, entries, view) = fixture(&[path], "capture");
    let (events, _receiver) = mpsc::sync_channel(256);
    let mut owner = DsdPlayback::prepare(
        settings,
        entries,
        Arc::default(),
        view,
        Arc::default(),
        &events,
    )
    .unwrap();
    owner.settings.snapshot.muted = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut histogram = BTreeMap::new();
    let mut packets = 0;
    while owner.accepted.position != owner.accepted.total {
        assert!(Instant::now() < deadline);
        let prior = owner.accepted.position;
        let (ready, pack) = tracked(|| owner.fill_pending(&events));
        assert!(!ready.unwrap());
        if owner.pending.is_none() {
            continue;
        }
        let (_, submit) = tracked(|| {
            owner
                .step_authorized(&events, &SubmissionAuthority::SoftwareCapture)
                .unwrap()
        });
        assert!(owner.pending.is_none());
        let frames = (owner.accepted.position - prior) / 16;
        let class = if packets == 0 {
            "first"
        } else if frames == 31 {
            "steady"
        } else {
            "short"
        };
        *histogram
            .entry((
                class,
                frames,
                pack.allocations,
                pack.frees,
                submit.allocations,
                submit.frees,
            ))
            .or_insert(0) += 1;
        packets += 1;
    }
    while !owner
        .step_authorized(&events, &SubmissionAuthority::SoftwareCapture)
        .unwrap()
    {
        assert!(Instant::now() < deadline);
    }
    let capture = std::fs::read(directory.join("capture.dop")).unwrap();
    assert_eq!(capture.len(), bytes.len() / 4 * 6);
    for (index, (frame, source)) in capture
        .chunks_exact(6)
        .zip(bytes.chunks_exact(4))
        .enumerate()
    {
        let marker = if index % 2 == 0 { 5 } else { 250 };
        assert_eq!(
            frame,
            &[source[2], source[0], marker, source[3], source[1], marker]
        );
    }
    assert_eq!(packets, 33);
    for (key, count) in &histogram {
        println!("DSD_OWNER_PERIOD {key:?} {count}");
    }
    assert!(
        histogram.keys().all(|key| key.0 == "first" || key.2 == 0),
        "carrier packing allocated after warmup: {histogram:?}"
    );
}
