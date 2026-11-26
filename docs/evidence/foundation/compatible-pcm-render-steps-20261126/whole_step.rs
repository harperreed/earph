// ABOUTME: Measure complete renderer calls across two compatible WAVs on private ALSA file output.
// ABOUTME: Track the queue reservation, successor preparation, source switch and submitted samples.
#[test]
fn measure_complete_local_pcm_steps() {
    use earph_core::queue::LocalQueue;
    use earph_step_allocations::tracked;
    use std::collections::BTreeMap;
    use std::fs;
    use std::io::Write;

    const FIRST: usize = 32_769;
    const SECOND: usize = 65_536;
    let (mut settings, fixture) = local_source_fixture(1);
    let template = Path::new(&fixture.entries()[0].path);
    let root = template.parent().unwrap();
    let mut paths = Vec::new();
    let mut expected = Vec::new();
    for (name, frames, base, sign) in [
        ("first", FIRST, 1_200i16, 1),
        ("second", SECOND, 4_200i16, -1),
    ] {
        let dir = root.join(name);
        fs::create_dir(&dir).unwrap();
        let path = dir.join("nonzero.wav");
        write_nonzero_wave(template, &path, frames);
        let mut wave = fs::read(&path).unwrap();
        for (i, stereo) in wave[44..].chunks_exact_mut(4).enumerate() {
            let left = sign * (base + (i % 53) as i16);
            let right = sign * (base + 1_000 + (i % 97) as i16);
            stereo[..2].copy_from_slice(&left.to_le_bytes());
            stereo[2..].copy_from_slice(&right.to_le_bytes());
        }
        fs::write(&path, &wave).unwrap();
        expected.extend_from_slice(&wave[44..]);
        paths.push(path);
    }

    let mut queue = LocalQueue::default();
    let first = queue.append(paths[0].to_str().unwrap()).unwrap();
    settings.snapshot.active_entry_id = Some(first.clone());
    settings.snapshot.muted = false;
    settings.snapshot.software_gain_zero = false;
    settings.snapshot.software_gain_db = 0.0;
    settings.snapshot.gain_ramp_frames = 0;
    let epochs = settings.snapshot.epochs;
    let cancel = Arc::new(AtomicBool::new(false));
    let pool = local_decode::Decoders::new().unwrap();
    // Hold one actual decoder with the independent fixture WAV. Release it after four EOF polls.
    let mut occupied_reader = pool.open(
        1,
        template.to_str().unwrap().to_owned(),
        epochs,
        cancel.clone(),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while occupied_reader.ready().unwrap().is_none() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    let mut occupied_reader = Some(occupied_reader);
    let view = Arc::new(Mutex::new(PlanView::default()));
    view.lock().unwrap().publish(queue.snapshot());
    let (events, received) = mpsc::sync_channel(1024);
    let mut playback = Playback::prepare(
        settings,
        queue.snapshot().entries,
        &mut Some(pool),
        cancel,
        view.clone(),
        Arc::default(),
        &events,
    )
    .unwrap();
    assert!(playback.pipeline.is_none());
    received.try_iter().for_each(drop);

    let mut second = None;
    let mut groups = BTreeMap::new();
    let mut transition_counts = [0; 4];
    let mut held_polls = 0;
    let mut host_reads = 0;
    let mut done = false;
    eprintln!("EARPH_STEP_BEGIN");
    for n in 0..(FIRST + SECOND) {
        let before = playback.stream_position;
        if second.is_none() && before >= 1_024 {
            second = Some(queue.append(paths[1].to_str().unwrap()).unwrap());
            view.lock().unwrap().publish(queue.snapshot());
        }
        let first_active = playback.current.local_entry().unwrap().id == first;
        let had_opening = playback.opening.is_some();
        let had_next = playback.next.is_some();
        let phase = playback.phase;
        let had_packet = playback.current.packet.is_some();
        let refill = !had_packet && phase == RenderPhase::Feeding;
        std::io::stderr()
            .write_all(format!("EARPH_PERIOD_BEGIN {n} {refill}\n").as_bytes())
            .unwrap();
        let (result, counts) = tracked(|| playback.step(&events));
        done = result.unwrap();
        let after = playback.stream_position;
        let written = after - before;
        let switched = first_active && playback.current.local_entry().unwrap().id != first;
        let first_successor_write = before <= FIRST as u64 && after > FIRST as u64;
        let reserved = !had_opening && !had_next && playback.opening.is_some();
        let ready = had_opening && (playback.next.is_some() || switched);
        let pending = playback.waiting_for_source && written == 0;
        let held_at_eof = occupied_reader.is_some() && pending && before == FIRST as u64;
        let class = if reserved {
            "reserve_successor"
        } else if ready && switched {
            "ready_and_switch"
        } else if ready {
            "successor_ready"
        } else if switched {
            "switch_track"
        } else if first_successor_write {
            "first_successor_write"
        } else if held_at_eof {
            "held_successor_pending"
        } else if pending {
            "source_pending"
        } else if phase == RenderPhase::BackendDrain {
            "backend_drain"
        } else if phase == RenderPhase::GraphTail {
            "graph_tail"
        } else if written == 0 {
            "eof_or_idle"
        } else if before == 0 {
            "first_write"
        } else if !had_packet {
            "refill_and_write"
        } else if playback.current.packet.is_none() {
            "cached_write_and_release"
        } else {
            "cached_write"
        };
        std::io::stderr()
            .write_all(format!("EARPH_PERIOD_END {n} {class}\n").as_bytes())
            .unwrap();
        let (mut observed_reservation, mut observed_ready) = (false, false);
        for event in received.try_iter() {
            match event {
                Event::Reserved {
                    active,
                    next: Some(ref next),
                    ..
                } => {
                    assert_eq!(active, first);
                    assert_eq!(Some(next), second.as_ref());
                    observed_reservation = true;
                }
                Event::Item {
                    id,
                    status: PreparationStatus::Ready { total_frames, .. },
                    ..
                } => {
                    assert_eq!(Some(&id), second.as_ref());
                    assert_eq!(total_frames, SECOND as u64);
                    observed_ready = true;
                }
                Event::Failed { error, .. } => panic!("local join failed: {error:?}"),
                _ => {}
            }
        }
        assert_eq!((reserved, ready), (observed_reservation, observed_ready));
        eprintln!(
            "JOIN_STEP {n} {} {} {before} {after} {reserved} {ready} {switched} {first_successor_write} {pending}",
            counts.allocations, counts.frees
        );
        for (count, flag) in
            transition_counts
                .iter_mut()
                .zip([reserved, ready, switched, first_successor_write])
        {
            *count += usize::from(flag);
        }
        if held_at_eof {
            held_polls += 1;
            if held_polls == 4 {
                drop(occupied_reader.take());
            }
        }
        let group = groups
            .entry((class, counts.allocations, counts.frees))
            .or_insert((0, 0));
        group.0 += 1;
        group.1 += written;
        if written > 0 && (n % 32 == 0 || first_successor_write || after == (FIRST + SECOND) as u64)
        {
            let (seen_epochs, sample) = playback.progress.take().unwrap();
            assert_eq!(seen_epochs, playback.epochs());
            let pcm = sample.pcm().unwrap();
            assert_eq!(pcm.submitted_frames, after);
            assert_eq!(
                pcm.source_entry_id,
                playback.current.local_entry().unwrap().id
            );
            host_reads += 1;
        }
        if done {
            break;
        }
    }
    eprintln!("EARPH_STEP_END");
    assert!(done);
    assert_eq!(transition_counts, [1; 4]);
    assert_eq!(held_polls, 4);
    assert_eq!(playback.phase, RenderPhase::Finished);
    assert_eq!(playback.epochs(), epochs);
    let submitted = playback.last_counters.submitted;
    assert_eq!(submitted, (FIRST + SECOND) as u64);
    drop(playback);
    let capture = fs::read(root.join("output.pcm")).unwrap();
    assert_eq!(capture.len(), expected.len());
    assert!(
        capture == expected,
        "native samples differed across compatible join"
    );
    for ((class, allocs, frees), (steps, frames)) in groups {
        eprintln!("EARPH_GROUP {class} {allocs} {frees} {steps} {frames}");
    }
    eprintln!("EARPH_TOTAL {submitted} {host_reads}");
}
