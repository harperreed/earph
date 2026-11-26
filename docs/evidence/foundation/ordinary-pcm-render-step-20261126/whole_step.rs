// ABOUTME: Measures whole ordinary local PCM worker steps on private file output.
// ABOUTME: Classifies packet refills and retirement apart from cached-period writes.
#[test]
fn measure_complete_local_pcm_steps() {
    use earph_step_allocations::tracked;
    use std::collections::BTreeMap;
    use std::io::Write;
    use std::path::Path;

    const FRAMES: usize = 98_305;
    let (mut playback, events, _receiver) = prepared_nonzero_frames(FRAMES);
    assert!(playback.pipeline.is_none());
    let input = Path::new(&playback.current.local_entry().unwrap().path).to_owned();
    let output = input.with_file_name("output.pcm");
    playback.settings.snapshot.muted = false;
    playback.settings.snapshot.software_gain_zero = false;
    playback.settings.snapshot.software_gain_db = 0.0;
    playback.settings.snapshot.gain_ramp_frames = 0;
    playback.set_gain().unwrap();
    let mut groups = BTreeMap::new();
    let mut submitted = 0;
    let mut host_reads = 0;
    let mut finished = false;
    eprintln!("EARPH_STEP_BEGIN");
    for step in 0..FRAMES {
        let packet_before = playback.current.packet.is_some();
        let phase = playback.phase;
        let before = playback.stream_position;
        let refill = !packet_before && phase == RenderPhase::Feeding;
        // Write trace markers outside the measured interval so native calls map to this step.
        std::io::stderr()
            .write_all(format!("EARPH_PERIOD_BEGIN {step} {refill}\n").as_bytes())
            .unwrap();
        let (result, counts) = tracked(|| playback.step(&events));

        finished = result.unwrap();
        let written = playback.stream_position - before;
        let packet_after = playback.current.packet.is_some();
        let interval = match (phase, packet_before, packet_after, written) {
            (RenderPhase::Feeding, _, _, 0) if playback.phase == RenderPhase::GraphTail => "eof",
            (RenderPhase::Feeding, _, _, 0) => "wait",
            (RenderPhase::Feeding, true, true, _) if before == 0 => "first_write",
            (RenderPhase::Feeding, true, true, _) => "cached_write",
            (RenderPhase::Feeding, true, false, _) => "cached_write_and_release",
            (RenderPhase::Feeding, false, true, _) => "refill_and_write",
            (RenderPhase::Feeding, false, false, _) => "refill_write_and_release",
            (RenderPhase::GraphTail, ..) => "graph_tail",
            (RenderPhase::BackendDrain, ..) => "backend_drain",
            _ => panic!("unexpected phase {phase:?}"),
        };
        std::io::stderr()
            .write_all(format!("EARPH_PERIOD_END {step} {interval}\n").as_bytes())
            .unwrap();
        let group = groups
            .entry((interval, counts.allocations, counts.frees))
            .or_insert((0, 0));
        group.0 += 1;
        group.1 += written;
        submitted += written;
        if written > 0 && (step % 32 == 0 || submitted == FRAMES as u64) {
            let (epochs, sample) = playback
                .progress
                .take()
                .expect("published output counters");
            let pcm = sample.pcm().unwrap();
            assert_eq!(epochs, playback.epochs());
            assert_eq!(pcm.submitted_frames, submitted);
            // A decoded packet can extend beyond the native submission frontier.
            assert!((submitted..=FRAMES as u64).contains(&pcm.source_position_frames));
            host_reads += 1;
        }
        if finished {
            break;
        }
    }
    eprintln!("EARPH_STEP_END");
    assert!(finished);
    assert_eq!(playback.phase, RenderPhase::Finished);
    assert_eq!(submitted, FRAMES as u64);
    assert_eq!(playback.last_counters.submitted, submitted);
    drop(playback);
    let wav = std::fs::read(input).unwrap();
    let capture = std::fs::read(output).unwrap();
    assert_eq!(capture.len(), FRAMES * 4);
    assert!(capture == wav[44..]);
    assert!(
        capture
            .as_chunks::<2>()
            .0
            .iter()
            .all(|sample| i16::from_le_bytes(*sample) == 8192)
    );
    for ((class, allocs, frees), (steps, frames)) in groups {
        eprintln!("EARPH_GROUP {class} {allocs} {frees} {steps} {frames}");
    }
    eprintln!("EARPH_TOTAL {submitted} {host_reads}");
}
