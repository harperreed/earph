// ABOUTME: Measure complete real DSD owner steps through one live compatible queue append.
// ABOUTME: Compare both source identities, the carrier markers and every byte across the switch.
#[test]
fn measure_late_dsd_track_switch() {
    use earph_step_allocations::{take_sections, tracked};
    use std::fs;

    let Some(directory) = isolate("worker::dsd::tests::measure_late_dsd_track_switch") else {
        return;
    };
    let known: Vec<u8> = (0..4102)
        .flat_map(|i| [(i % 251) as u8, (255 - i % 239) as u8])
        .collect();
    let paths = [directory.join("a.dff"), directory.join("b.dff")];
    let successor: Vec<_> = known.iter().map(|byte| !byte).collect();
    for (path, bytes) in paths.iter().zip([&known, &successor]) {
        fs::write(path, containers::dff(bytes, 2_822_400)).unwrap();
    }
    let (settings, entries, view) = fixture(&paths, "capture");
    let a = entries[0].id.clone();
    let b = entries[1].id.clone();
    let initial = vec![entries[0].clone()];
    view.lock().unwrap().replace_entries(initial.clone());
    let (events, _receiver) = mpsc::sync_channel(512);
    let mut owner = DsdPlayback::prepare(
        settings,
        initial,
        Arc::default(),
        view.clone(),
        Arc::default(),
        &events,
    )
    .unwrap();
    owner.settings.snapshot.muted = false;
    let mut append = Some(entries);
    let mut first_b = None;
    let mut switch = None;
    let mut steps = 0;
    let thread_io = fs::File::open("/proc/thread-self/io").unwrap();
    let mut warmed_reads = None;
    let span_capacity = owner.spans.capacity();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(Instant::now() < deadline);
        let before = owner.output.as_ref().map_or(0, |o| o.submitted());
        let before_current_b = owner.current.entry.id == b;
        let before_accept_b = owner.accepted.entry.id == b;
        let before_spans = owner.spans.len();
        let before_capacity = owner.spans.capacity();
        let before_opening = owner.opening.is_some();
        let before_next = owner.next.is_some();
        let appended = before >= 10 * 31 && append.is_some();
        if appended {
            view.lock().unwrap().replace_entries(append.take().unwrap());
        }
        let (finished, costs) =
            tracked(|| owner.step_authorized(&events, &SubmissionAuthority::SoftwareCapture));
        let sections = take_sections();
        let finished = finished.unwrap();
        let after = owner.output.as_ref().map_or_else(
            || {
                owner
                    .last_boundary
                    .as_ref()
                    .map_or(0, |b| b.submitted_carrier_frames)
            },
            |o| o.submitted(),
        );
        if before == 0 && after != 0 {
            warmed_reads = Some(crate::worker::dsd_tests::thread_reads(&thread_io));
        }
        let switched = !before_current_b && owner.current.entry.id == b;
        let accepted_b = !before_accept_b && owner.accepted.entry.id == b;
        let kind = if finished {
            "terminal"
        } else if switched {
            assert_eq!(switch.replace(steps), None);
            assert_eq!((before, after), (2051, 2051));
            assert_eq!((before_spans, owner.spans.len()), (1, 2));
            assert_eq!(owner.accepted.entry.id, a);
            "switch"
        } else if accepted_b {
            assert!(switch.is_some());
            assert_eq!(first_b.replace(steps), None);
            assert_eq!(owner.accepted.position, (after - 2051) * 16);
            "first-b"
        } else if appended {
            "reserve"
        } else if !before_next && owner.next.is_some() {
            "ready"
        } else if before_opening && owner.opening.is_some() {
            "opening"
        } else if after == before {
            "pending"
        } else if before == 0 {
            "first-a"
        } else {
            "write"
        };
        assert_eq!(before_capacity, owner.spans.capacity());
        let [
            lookup,
            opening,
            poll,
            retire_opening,
            span,
            retire_track,
            cursor,
        ] = sections;
        let encode = |(calls, c): (usize, earph_step_allocations::AllocationCounts)| {
            format!("{calls}/{}/{}", c.allocations, c.frees)
        };
        println!(
            "DSD_JOIN {steps} {kind} {before} {after} {} {} {} {} {} {} {} {} {}",
            costs.allocations,
            costs.frees,
            encode(lookup),
            encode(opening),
            encode(poll),
            encode(retire_opening),
            encode(span),
            encode(retire_track),
            encode(cursor)
        );
        steps += 1;
        if finished {
            break;
        }
    }
    let reads = crate::worker::dsd_tests::thread_reads(&thread_io) - warmed_reads.unwrap() - 1;
    println!("DSD_JOIN_STORAGE capacity={span_capacity} warmed_renderer_reads={reads}");
    assert_eq!(reads, 0);
    assert!(append.is_none() && switch.is_some() && first_b.is_some());
    let end = owner.observe().unwrap();
    assert_eq!(end.source_entry_id, b);
    assert_eq!(end.source_position_bits, 2051 * 16);
    assert_eq!(
        end.last_boundary.as_ref().unwrap().submitted_carrier_frames,
        4102
    );
    let wire = fs::read(directory.join("capture.dop")).unwrap();
    assert_eq!(wire.len(), 4102 * 6);
    for (index, (received, source)) in wire
        .chunks_exact(6)
        .zip(known.chunks_exact(4).chain(successor.chunks_exact(4)))
        .enumerate()
    {
        let marker = [5, 250][index % 2];
        assert_eq!(
            received,
            &[source[2], source[0], marker, source[3], source[1], marker]
        );
    }
}
