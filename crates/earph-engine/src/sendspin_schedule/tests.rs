// ABOUTME: Checks the Sendspin scheduling decisions against hand-computed frame and microsecond values.
// ABOUTME: Covers anchoring, locked error statistics, gaps, drift measurement and correction, idle silence pacing, and numeric faults.
use super::*;

const RATE: u32 = 48_000;

fn chunk(target_us: i64, now_us: i64, delay_frames: Option<u64>) -> ChunkFacts {
    ChunkFacts {
        target_us,
        mapping_revision: 1,
        frames: 480,
        now_us,
        delay_frames,
        gap_frames: 0,
        report_step_frames: None,
    }
}

fn write(prepend_silence_frames: u64, skip_frames: u64) -> Decision {
    Decision::Write {
        prepend_silence_frames,
        skip_frames,
        repeat_frames: 0,
    }
}

/// Anchors exactly on time, so later chunks exercise the locked state.
fn locked(rate: u32) -> Scheduler {
    let mut scheduler = Scheduler::new(rate).unwrap();
    assert_eq!(scheduler.decide(chunk(0, 0, None)), Ok(write(0, 0)));
    scheduler
}

#[test]
fn early_chunk_waits_until_the_pad_window_and_never_past_the_target() {
    let mut scheduler = Scheduler::new(RATE).unwrap();
    // 100 ms early: wait until 5 ms remain.
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 900_000, None)),
        Ok(Decision::Wait { until_us: 995_000 })
    );
    // One microsecond over the limit still makes progress.
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 994_999, None)),
        Ok(Decision::Wait { until_us: 995_000 })
    );
    // One delay frame is 20.8333 us: 94_979.1667 us of excess rounds up to 94_980.
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 900_000, Some(1))),
        Ok(Decision::Wait { until_us: 994_980 })
    );
    // The widest representable lead still ends before the target.
    assert_eq!(
        scheduler.decide(chunk(i64::MAX, i64::MIN, None)),
        Ok(Decision::Wait {
            until_us: i64::MAX - 5_000
        })
    );
    assert!(!scheduler.snapshot().anchored);
    // At the wake time the lead is 4_999.1667 us: 239.96 frames round to 240.
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 994_980, Some(1))),
        Ok(write(240, 0))
    );
    assert!(scheduler.snapshot().anchored);
    assert_eq!(scheduler.snapshot().inserted_silence_frames, 240);
}

#[test]
fn short_lead_pads_to_the_nearest_frame() {
    // (lead in us, expected frames) at 48 kHz, where one frame is 20.8333 us.
    for (lead_us, frames) in [
        (5_000, 240), // the limit itself pads
        (31, 1),      // 1.488 frames
        (32, 2),      // 1.536 frames
        (10, 0),      // 0.48 frames
        (11, 1),      // 0.528 frames
    ] {
        let mut scheduler = Scheduler::new(RATE).unwrap();
        assert_eq!(
            scheduler.decide(chunk(1_000_000, 1_000_000 - lead_us, None)),
            Ok(write(frames, 0)),
            "lead {lead_us}"
        );
        assert_eq!(scheduler.snapshot().inserted_silence_frames, frames);
    }
    // At 50 kHz one frame is 20 us, so 10 us and 30 us are exact ties and round up.
    for (lead_us, frames) in [(10, 1), (30, 2), (9, 0)] {
        let mut scheduler = Scheduler::new(50_000).unwrap();
        assert_eq!(
            scheduler.decide(chunk(1_000_000, 1_000_000 - lead_us, None)),
            Ok(write(frames, 0)),
            "lead {lead_us}"
        );
    }
}

#[test]
fn late_chunk_drops_whole_chunks_then_frames() {
    let mut scheduler = Scheduler::new(RATE).unwrap();
    // 15 ms late is 720 frames: the whole 480-frame chunk goes.
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 1_015_000, None)),
        Ok(Decision::DropChunk)
    );
    assert!(!scheduler.snapshot().anchored);
    assert_eq!(scheduler.snapshot().dropped_frames, 480);
    // The next chunk starts 10 ms later, so it is 5 ms late: 240 frames.
    assert_eq!(
        scheduler.decide(chunk(1_010_000, 1_015_000, None)),
        Ok(write(0, 240))
    );
    assert!(scheduler.snapshot().anchored);
    assert_eq!(scheduler.snapshot().dropped_frames, 720);
}

#[test]
fn late_frames_round_up() {
    // (late us, expected decision) for a 480-frame chunk.
    for (late_us, expected) in [
        (0, write(0, 0)),
        (1, write(0, 1)),              // 0.048 frames
        (21, write(0, 2)),             // 1.008 frames
        (9_979, write(0, 479)),        // 478.992 frames
        (10_000, Decision::DropChunk), // exactly the whole chunk
    ] {
        let mut scheduler = Scheduler::new(RATE).unwrap();
        assert_eq!(
            scheduler.decide(chunk(1_000_000, 1_000_000 + late_us, None)),
            Ok(expected),
            "late {late_us}"
        );
    }
}

#[test]
fn delay_counts_once_and_unknown_delay_is_zero_and_flagged() {
    let mut scheduler = Scheduler::new(RATE).unwrap();
    assert!(!scheduler.snapshot().delay_known);
    // 10 ms before the target with no reported delay: wait.
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 990_000, None)),
        Ok(Decision::Wait { until_us: 995_000 })
    );
    assert!(!scheduler.snapshot().delay_known);
    // 240 delay frames are 5 ms, which leaves a 5 ms lead: 240 frames of silence.
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 990_000, Some(240))),
        Ok(write(240, 0))
    );
    assert!(scheduler.snapshot().delay_known);
    // Locked: (1_004_000 + 10_000) - 1_010_000 = 4_000.
    assert_eq!(
        scheduler.decide(chunk(1_010_000, 1_004_000, Some(480))),
        Ok(write(0, 0))
    );
    assert_eq!(scheduler.snapshot().last_error_us, Some(4_000));
}

#[test]
fn the_installed_filter_moves_the_anchor_once_with_or_without_a_device_reading() {
    let mut scheduler = Scheduler::new(RATE).unwrap();
    scheduler.set_processing_delay(256);
    // A 480-frame lead minus the FIR's 256 frames leaves 224 frames to pad.
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 990_000, None)),
        Ok(write(224, 0))
    );
    assert!(!scheduler.snapshot().delay_known);
    scheduler.reset();
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 990_000, Some(96))),
        Ok(write(128, 0))
    );
    scheduler.set_processing_delay(0);
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 990_000, Some(240))),
        Ok(write(240, 0))
    );
}

#[test]
fn mapping_revision_change_is_recorded_without_a_new_anchor() {
    let mut scheduler = Scheduler::new(RATE).unwrap();
    assert_eq!(scheduler.snapshot().mapping_revision, None);
    let first = ChunkFacts {
        mapping_revision: 7,
        ..chunk(1_000_000, 1_000_000, None)
    };
    assert_eq!(scheduler.decide(first), Ok(write(0, 0)));
    assert_eq!(scheduler.snapshot().mapping_revision, Some(7));
    // The new revision moves the target 2 ms; the chunk still writes contiguously.
    let second = ChunkFacts {
        mapping_revision: 8,
        ..chunk(1_012_000, 1_010_000, None)
    };
    assert_eq!(scheduler.decide(second), Ok(write(0, 0)));
    let snapshot = scheduler.snapshot();
    assert!(snapshot.anchored);
    assert_eq!(snapshot.mapping_revision, Some(8));
    assert_eq!(snapshot.start_error_us, Some(-2_000));
    assert_eq!(
        (snapshot.inserted_silence_frames, snapshot.dropped_frames),
        (0, 0)
    );
}

#[test]
fn monotonic_clamp_never_decreases() {
    let mut clamp = MonotonicClamp::default();
    let outputs = [10, 5, 12, 11, -3, i64::MAX, i64::MIN].map(|value| clamp.clamp(value));
    assert_eq!(outputs, [10, 10, 12, 12, 12, i64::MAX, i64::MAX]);
    assert_eq!(MonotonicClamp::default().clamp(-9), -9);
}

#[test]
fn short_gap_becomes_silence_and_long_gap_anchors_again() {
    let mut scheduler = locked(RATE);
    // 4_800 frames are exactly 100 ms. The first frame leaves after that silence.
    let short = ChunkFacts {
        gap_frames: 4_800,
        ..chunk(1_200_000, 1_100_000, None)
    };
    assert_eq!(scheduler.decide(short), Ok(write(4_800, 0)));
    let snapshot = scheduler.snapshot();
    assert!(snapshot.anchored);
    assert_eq!(snapshot.inserted_silence_frames, 4_800);
    assert_eq!(snapshot.start_error_us, Some(0));
    // One frame more than 100 ms anchors again against the chunk's own target.
    let long = ChunkFacts {
        gap_frames: 4_801,
        ..chunk(2_000_000, 1_900_000, None)
    };
    assert_eq!(
        scheduler.decide(long),
        Ok(Decision::Wait {
            until_us: 1_995_000
        })
    );
    let snapshot = scheduler.snapshot();
    assert!(!snapshot.anchored);
    assert_eq!(snapshot.start_error_us, None);
    assert_eq!(snapshot.last_error_us, Some(0));
    assert_eq!(snapshot.inserted_silence_frames, 4_800);
}

#[test]
fn errors_track_start_last_and_maximum_across_a_reset() {
    let mut scheduler = locked(RATE);
    assert_eq!(scheduler.snapshot().start_error_us, None);
    assert_eq!(scheduler.snapshot().last_error_us, None);
    for (target_us, now_us) in [(10_000, 10_300), (20_000, 19_300), (30_000, 30_200)] {
        assert_eq!(
            scheduler.decide(chunk(target_us, now_us, None)),
            Ok(write(0, 0))
        );
    }
    let snapshot = scheduler.snapshot();
    assert_eq!(snapshot.start_error_us, Some(300));
    assert_eq!(snapshot.last_error_us, Some(200));
    assert_eq!(snapshot.max_abs_error_us, 700);

    scheduler.reset();
    let snapshot = scheduler.snapshot();
    assert!(!snapshot.anchored);
    assert_eq!(snapshot.start_error_us, None);
    assert_eq!(snapshot.last_error_us, Some(200));
    assert_eq!(snapshot.max_abs_error_us, 700);

    // Anchoring pads 48 frames (1 ms) and records no error of its own.
    assert_eq!(
        scheduler.decide(chunk(41_000, 40_000, None)),
        Ok(write(48, 0))
    );
    assert_eq!(scheduler.snapshot().start_error_us, None);
    assert_eq!(
        scheduler.decide(chunk(51_000, 50_950, None)),
        Ok(write(0, 0))
    );
    let snapshot = scheduler.snapshot();
    assert_eq!(snapshot.start_error_us, Some(-50));
    assert_eq!(snapshot.last_error_us, Some(-50));
    assert_eq!(snapshot.max_abs_error_us, 700);
    assert_eq!(snapshot.inserted_silence_frames, 48);
    assert_eq!(snapshot.correction.as_str(), "none");
    assert_eq!(snapshot.qualification.as_str(), "unqualified");
}

#[test]
fn locked_error_rounds_to_the_nearest_microsecond_away_from_zero() {
    // One delay frame at 48 kHz is 20.8333 us.
    let mut scheduler = locked(RATE);
    scheduler.decide(chunk(10_000, 10_000, Some(1))).unwrap();
    assert_eq!(scheduler.snapshot().last_error_us, Some(21));
    scheduler.decide(chunk(20_000, 19_958, Some(1))).unwrap();
    assert_eq!(scheduler.snapshot().last_error_us, Some(-21)); // -21.1667
    // One delay frame at 400 kHz is 2.5 us: both ties leave zero.
    let mut scheduler = locked(400_000);
    scheduler.decide(chunk(10_000, 10_000, Some(1))).unwrap();
    assert_eq!(scheduler.snapshot().last_error_us, Some(3));
    scheduler.decide(chunk(20_000, 19_995, Some(1))).unwrap();
    assert_eq!(scheduler.snapshot().last_error_us, Some(-3)); // -2.5
}

#[test]
fn zero_rate_and_overflow_return_errors() {
    assert_eq!(Scheduler::new(0).err(), Some(ScheduleError::ZeroSampleRate));

    // At 1 Hz, u64::MAX delay frames are far more microseconds than i64 holds.
    let mut scheduler = locked(1);
    let before = scheduler.snapshot();
    assert_eq!(
        scheduler.decide(chunk(0, 0, Some(u64::MAX))),
        Err(ScheduleError::Overflow)
    );
    // A failed decision changes nothing.
    assert_eq!(scheduler.snapshot(), before);

    // The dropped-frame counter is full after one drop, so the next drop overflows it.
    let mut scheduler = Scheduler::new(u32::MAX).unwrap();
    let hopeless = ChunkFacts {
        frames: u64::MAX,
        ..chunk(i64::MIN, i64::MAX, Some(u64::MAX))
    };
    assert_eq!(scheduler.decide(hopeless), Ok(Decision::DropChunk));
    assert_eq!(scheduler.snapshot().dropped_frames, u64::MAX);
    let before = scheduler.snapshot();
    assert_eq!(
        scheduler.decide(ChunkFacts {
            frames: 1,
            ..hopeless
        }),
        Err(ScheduleError::Overflow)
    );
    assert_eq!(scheduler.snapshot(), before);
}

#[test]
fn anchors_count_each_anchored_write_and_no_wait_or_dropped_chunk() {
    let mut scheduler = Scheduler::new(RATE).unwrap();
    // A wait and a wholly late chunk take no anchor.
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 900_000, None)),
        Ok(Decision::Wait { until_us: 995_000 })
    );
    assert_eq!(
        scheduler.decide(chunk(0, 1_000_000, None)),
        Ok(Decision::DropChunk)
    );
    assert_eq!(scheduler.snapshot().anchors, 0);
    assert_eq!(scheduler.decide(chunk(0, 0, None)), Ok(write(0, 0)));
    assert_eq!(scheduler.snapshot().anchors, 1);
    // A locked chunk and a short gap keep the first anchor.
    let short = ChunkFacts {
        gap_frames: 480,
        ..chunk(20_000, 10_000, None)
    };
    assert_eq!(scheduler.decide(short), Ok(write(480, 0)));
    assert_eq!(scheduler.snapshot().anchors, 1);
    // A reset alone takes no anchor. The next written chunk does, padded or trimmed.
    scheduler.reset();
    assert_eq!(scheduler.snapshot().anchors, 1);
    assert_eq!(scheduler.decide(chunk(1_000, 0, None)), Ok(write(48, 0)));
    assert_eq!(scheduler.snapshot().anchors, 2);
    let long = ChunkFacts {
        gap_frames: 4_801,
        ..chunk(2_000_000, 2_001_000, None)
    };
    assert_eq!(scheduler.decide(long), Ok(write(0, 48)));
    assert_eq!(scheduler.snapshot().anchors, 3);
}

/// Keeps 30 ms in an output that plays 48 frames each millisecond.
#[test]
fn first_lead_is_the_head_start_of_the_first_chunk_after_each_reset_before_the_delay() {
    let mut scheduler = Scheduler::new(RATE).unwrap();
    let snapshot = scheduler.snapshot();
    assert_eq!(snapshot.first_lead_us, None);
    assert_eq!(snapshot.min_first_lead_us, None);
    assert_eq!(snapshot.first_wait_us, None);
    assert_eq!(snapshot.max_first_wait_us, 0);
    // 100 ms of head start. The 4_800 delay frames use all of it, and the first lead excludes them.
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 900_000, Some(4_800))),
        Ok(write(0, 0))
    );
    let snapshot = scheduler.snapshot();
    assert_eq!(snapshot.first_lead_us, Some(100_000));
    assert_eq!(snapshot.min_first_lead_us, Some(100_000));
    // No sight preceded this decision, so it waited for nothing.
    assert_eq!(snapshot.first_wait_us, Some(0));
    // A locked chunk changes nothing.
    assert_eq!(
        scheduler.decide(chunk(1_010_000, 950_000, Some(2_880))),
        Ok(write(0, 0))
    );
    assert_eq!(scheduler.snapshot().first_lead_us, Some(100_000));
    // A reset keeps the last value until the next chunk replaces it.
    scheduler.reset();
    assert_eq!(scheduler.snapshot().first_lead_us, Some(100_000));
    // A late first chunk has a negative head start. Only the first decision counts.
    assert_eq!(
        scheduler.decide(chunk(2_000_000, 2_030_000, None)),
        Ok(Decision::DropChunk)
    );
    assert_eq!(
        scheduler.decide(chunk(2_050_000, 2_030_000, None)),
        Ok(Decision::Wait {
            until_us: 2_045_000
        })
    );
    let snapshot = scheduler.snapshot();
    assert_eq!(snapshot.first_lead_us, Some(-30_000));
    assert_eq!(snapshot.min_first_lead_us, Some(-30_000));
    // A larger head start replaces the last value and keeps the minimum.
    scheduler.reset();
    assert_eq!(
        scheduler.decide(chunk(3_000_000, 2_640_000, None)),
        Ok(Decision::Wait {
            until_us: 2_995_000
        })
    );
    let snapshot = scheduler.snapshot();
    assert_eq!(snapshot.first_lead_us, Some(360_000));
    assert_eq!(snapshot.min_first_lead_us, Some(-30_000));
}

#[test]
fn a_sight_records_the_head_start_before_the_first_decision_and_the_wait_between_them() {
    let mut scheduler = Scheduler::new(RATE).unwrap();
    // The chunk arrives 360 ms early. The output starts for 400 ms, so no decision runs meanwhile.
    scheduler.sight(1_360_000, 1_000_000);
    // A later sight of the waiting chunk changes nothing.
    scheduler.sight(1_360_000, 1_200_000);
    let snapshot = scheduler.snapshot();
    assert_eq!(snapshot.first_lead_us, Some(360_000));
    assert_eq!(snapshot.first_wait_us, None);
    // The first decision finds the chunk 40 ms late: 1_920 of its frames are gone.
    assert_eq!(
        scheduler.decide(ChunkFacts {
            frames: 4_800,
            ..chunk(1_360_000, 1_400_000, None)
        }),
        Ok(write(0, 1_920))
    );
    let snapshot = scheduler.snapshot();
    assert_eq!(snapshot.first_lead_us, Some(360_000));
    assert_eq!(snapshot.first_wait_us, Some(400_000));
    assert_eq!(snapshot.max_first_wait_us, 400_000);
    // A shorter wait after the next reset replaces the last value and keeps the maximum.
    scheduler.reset();
    scheduler.sight(2_300_000, 2_000_000);
    assert_eq!(
        scheduler.decide(chunk(2_300_000, 2_010_000, None)),
        Ok(Decision::Wait {
            until_us: 2_295_000
        })
    );
    // Only the first decision after the sight measures the wait.
    assert_eq!(
        scheduler.decide(chunk(2_300_000, 2_295_000, None)),
        Ok(write(240, 0))
    );
    let snapshot = scheduler.snapshot();
    assert_eq!(snapshot.first_lead_us, Some(300_000));
    assert_eq!(snapshot.min_first_lead_us, Some(300_000));
    assert_eq!(snapshot.first_wait_us, Some(10_000));
    assert_eq!(snapshot.max_first_wait_us, 400_000);
}

#[test]
fn a_long_gap_and_an_extreme_lead_also_record_a_first_lead() {
    let mut scheduler = locked(RATE);
    assert_eq!(scheduler.snapshot().first_lead_us, Some(0));
    // A long gap anchors again, so its chunk is the first of a new attempt.
    let long = ChunkFacts {
        gap_frames: 4_801,
        ..chunk(2_000_000, 1_900_000, None)
    };
    assert_eq!(
        scheduler.decide(long),
        Ok(Decision::Wait {
            until_us: 1_995_000
        })
    );
    assert_eq!(scheduler.snapshot().first_lead_us, Some(100_000));
    // A head start beyond the integer range saturates and fails no decision.
    scheduler.reset();
    assert_eq!(
        scheduler.decide(chunk(i64::MAX, i64::MIN, None)),
        Ok(Decision::Wait {
            until_us: i64::MAX - 5_000
        })
    );
    assert_eq!(scheduler.snapshot().first_lead_us, Some(i64::MAX));
    assert_eq!(scheduler.snapshot().min_first_lead_us, Some(0));
}

fn pacer() -> SilencePacer {
    SilencePacer::new(RATE, 1_440).unwrap()
}

#[test]
fn idle_silence_fills_an_empty_output_to_the_depth_and_then_follows_the_clock() {
    let mut pacer = pacer();
    assert_eq!(pacer.owed(0, None, false), 1_440);
    pacer.accepted(0, 1_440);
    assert_eq!(pacer.owed(0, None, false), 0);
    // 10 ms plays 480 frames.
    assert_eq!(pacer.owed(10_000, None, false), 480);
    // 19_999 us remain: 959.952 frames round up to 960 held frames.
    assert_eq!(pacer.owed(10_001, None, false), 480);
    // 19_979 us remain: 958.992 frames round up to 959 held frames.
    assert_eq!(pacer.owed(10_021, None, false), 481);
    pacer.accepted(10_000, 480);
    assert_eq!(pacer.owed(10_000, None, false), 0);
    // An output that played everything is empty, however long ago that was.
    assert_eq!(pacer.owed(5_000_000, None, false), 1_440);
    pacer.accepted(5_000_000, 100);
    assert_eq!(pacer.owed(5_000_000, None, false), 1_340);
    assert_eq!(
        SilencePacer::new(0, 1_440).err(),
        Some(ScheduleError::ZeroSampleRate)
    );
}

#[test]
fn audio_written_ahead_of_the_clock_owes_no_idle_silence_until_it_has_played() {
    let mut pacer = pacer();
    // One second of audio reaches an output without a clock at once.
    pacer.accepted(0, 48_000);
    assert_eq!(pacer.owed(900_000, None, false), 0);
    assert_eq!(pacer.owed(970_000, None, false), 0);
    assert_eq!(pacer.owed(980_000, None, false), 480);
    assert_eq!(pacer.owed(1_000_000, None, false), 1_440);
}

#[test]
fn a_reported_depth_corrects_the_estimate_and_a_zero_report_does_not() {
    let mut pacer = pacer();
    pacer.accepted(0, 1_440);
    // The output started late and still holds 80 ms.
    pacer.correct(0, 3_840);
    assert_eq!(pacer.owed(50_000, None, false), 0);
    assert_eq!(pacer.owed(60_000, None, false), 480);
    // The output clock ran fast and holds only 10 ms.
    pacer.correct(60_000, 480);
    assert_eq!(pacer.owed(60_000, None, false), 960);
    // An output without a clock reports zero right after a write. Only the clock paces it.
    pacer.accepted(60_000, 960);
    pacer.correct(60_000, 0);
    assert_eq!(pacer.owed(60_000, None, false), 0);
    pacer.reset();
    assert_eq!(pacer.owed(60_000, None, false), 1_440);
}

#[test]
fn idle_silence_fits_before_the_limit_of_a_waiting_head_chunk() {
    let pacer = pacer();
    // 5 ms fit 240 frames.
    assert_eq!(pacer.owed(1_000, Some(6_000), false), 240);
    // 20 us fit 0.96 frames, so no whole frame fits.
    assert_eq!(pacer.owed(1_000, Some(1_020), false), 0);
    assert_eq!(pacer.owed(1_000, Some(1_021), false), 1);
    assert_eq!(pacer.owed(1_000, Some(500), false), 0);
    assert_eq!(pacer.owed(1_000, Some(10_000_000), false), 1_440);
    assert_eq!(pacer.owed(i64::MIN, Some(i64::MAX), false), 1_440);
}

#[test]
fn contiguous_audio_gets_idle_silence_only_below_two_thirds_of_the_depth() {
    let mut pacer = pacer();
    pacer.accepted(0, 1_440);
    // A short dip between two chunks moves no audio.
    assert_eq!(pacer.owed(5_000, None, true), 0);
    // 960 held frames are exactly two thirds.
    assert_eq!(pacer.owed(10_000, None, true), 0);
    assert_eq!(pacer.owed(10_000, None, false), 480);
    // 958.992 frames round up to 959 held frames, so the output starves.
    assert_eq!(pacer.owed(10_021, None, true), 481);
    assert_eq!(pacer.owed(10_021, Some(10_021 + 5_000), true), 240);
}

#[test]
fn a_reported_device_latency_within_the_limit_joins_the_counted_delay() {
    let latency = LatencyAdmission::new(RATE, Some(9_600));
    assert_eq!(latency.reported_frames(), Some(9_600));
    assert!(latency.applied());
    // The output holds 1_536 frames, and the device reports 200 ms behind them.
    assert_eq!(latency.delay_frames(Some(1_536)), Some(11_136));
    assert_eq!(latency.delay_frames(Some(0)), Some(9_600));
    // An unknown counted delay stays unknown.
    assert_eq!(latency.delay_frames(None), None);
    assert_eq!(latency.delay_frames(Some(u64::MAX)), Some(u64::MAX));
    // One second is the limit, and the limit itself applies.
    assert!(LatencyAdmission::new(RATE, Some(48_000)).applied());
    // A device that reports zero latency adds nothing, and the report still applies.
    let zero = LatencyAdmission::new(RATE, Some(0));
    assert!(zero.applied());
    assert_eq!(zero.delay_frames(Some(7)), Some(7));
}

#[test]
fn an_unknown_or_absurd_device_latency_is_reported_and_never_applied() {
    let unknown = LatencyAdmission::new(RATE, None);
    assert_eq!(unknown.reported_frames(), None);
    assert!(!unknown.applied());
    assert_eq!(unknown.delay_frames(Some(5)), Some(5));
    assert_eq!(unknown.lead_time_ms(), 0);
    // One frame beyond one second.
    for absurd in [48_001, u64::MAX] {
        let latency = LatencyAdmission::new(RATE, Some(absurd));
        assert_eq!(latency.reported_frames(), Some(absurd));
        assert!(!latency.applied());
        assert_eq!(latency.delay_frames(Some(5)), Some(5));
        assert_eq!(latency.delay_frames(None), None);
        assert_eq!(latency.lead_time_ms(), 0);
    }
    // 44_101 frames exceed one second at 44.1 kHz and fit inside it at 48 kHz.
    assert!(!LatencyAdmission::new(44_100, Some(44_101)).applied());
    assert!(LatencyAdmission::new(RATE, Some(44_101)).applied());
    // No rate turns frames into time, so nothing applies.
    assert!(!LatencyAdmission::new(0, Some(1)).applied());
    assert_eq!(LatencyAdmission::new(0, Some(1)).lead_time_ms(), 0);
}

#[test]
fn the_applied_device_latency_rounds_up_to_whole_lead_milliseconds() {
    let lead = |frames| LatencyAdmission::new(RATE, Some(frames)).lead_time_ms();
    assert_eq!(lead(0), 0);
    assert_eq!(lead(1), 1);
    assert_eq!(lead(48), 1);
    // 49 frames last 1.0208 ms.
    assert_eq!(lead(49), 2);
    assert_eq!(lead(9_600), 200);
    assert_eq!(lead(48_000), 1_000);
}

#[test]
fn a_device_latency_longer_than_the_server_lead_drops_audio_until_the_lead_covers_it() {
    let mut scheduler = Scheduler::new(RATE).unwrap();
    let latency = LatencyAdmission::new(RATE, Some(9_600));
    // The output holds 32 ms of idle silence, and the device reports 200 ms: 232 ms of delay.
    let delay = latency.delay_frames(Some(1_536));
    // A chunk that arrives 150 ms ahead is 82 ms late, so every such chunk drops.
    assert_eq!(
        scheduler.decide(chunk(150_000, 0, delay)),
        Ok(Decision::DropChunk)
    );
    assert_eq!(scheduler.snapshot().dropped_frames, 480);
    assert!(!scheduler.snapshot().anchored);
    // A lead of 150 ms plus the latency leaves 118 ms: wait until 5 ms remain.
    let ahead_us = (150 + latency.lead_time_ms() as i64) * 1_000;
    assert_eq!(ahead_us, 350_000);
    assert_eq!(
        scheduler.decide(chunk(ahead_us, 0, delay)),
        Ok(Decision::Wait { until_us: 113_000 })
    );
    // At the wake time the chunk anchors behind 240 frames of silence and drops nothing more.
    assert_eq!(
        scheduler.decide(chunk(ahead_us, 113_000, delay)),
        Ok(write(240, 0))
    );
    assert!(scheduler.snapshot().anchored);
    assert_eq!(scheduler.snapshot().dropped_frames, 480);
}

#[test]
fn a_late_locked_chunk_is_counted_and_still_writes_with_its_error_recorded() {
    let mut scheduler = locked(RATE);
    // 20 ms late is the limit: the chunk writes and counts as on time.
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 1_020_000, None)),
        Ok(write(0, 0))
    );
    assert_eq!(scheduler.snapshot().late_chunks, 0);
    // One microsecond more is late. The chunk still writes, and the anchor stays.
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 1_020_001, None)),
        Ok(write(0, 0))
    );
    // A known delay changes nothing: 10 ms behind plus 20 ms of held frames is 30 ms late.
    assert_eq!(
        scheduler.decide(chunk(1_000_000, 1_010_000, Some(960))),
        Ok(write(0, 0))
    );
    let snapshot = scheduler.snapshot();
    assert_eq!(snapshot.late_chunks, 2);
    assert!(snapshot.anchored);
    assert_eq!(snapshot.anchors, 1);
    assert_eq!(snapshot.dropped_frames, 0);
    assert_eq!(snapshot.last_error_us, Some(30_000));
    assert_eq!(snapshot.max_abs_error_us, 30_000);
    // The first lead still belongs to the anchor.
    assert_eq!(snapshot.first_lead_us, Some(0));
    // An early chunk is never late.
    assert_eq!(
        scheduler.decide(chunk(2_000_000, 1_000_000, None)),
        Ok(write(0, 0))
    );
    assert_eq!(scheduler.snapshot().late_chunks, 2);
}

/// The declared lead time is 150 ms, so the limit is the frames of 150 ms.
#[test]
fn an_unbounded_output_buffer_holds_at_most_the_declared_lead_time() {
    assert_eq!(REQUIRED_LEAD_TIME_MS, 150);
    assert_eq!(unbounded_buffer_limit_frames(RATE), 7200);
    // A fraction of a frame rounds down, so the buffer never exceeds the lead.
    assert_eq!(unbounded_buffer_limit_frames(44_100), 6615);
    assert_eq!(unbounded_buffer_limit_frames(11_025), 1653);
}

/// One 25 ms chunk of 1200 frames that meets a clocked output `error_us` late.
/// A locked chunk records `(now + delay) - target`, so the error goes into `now`.
/// The output's report is exact: it has no step.
fn clocked(index: i64, error_us: i64) -> ChunkFacts {
    ChunkFacts {
        frames: 1200,
        report_step_frames: Some(0),
        ..chunk(index * 25_000, index * 25_000 + error_us, Some(0))
    }
}

/// Feeds `chunks` clocked chunks with one error and returns the decisions.
fn feed(scheduler: &mut Scheduler, first: i64, chunks: i64, error_us: i64) -> Vec<Decision> {
    (first..first + chunks)
        .map(|index| scheduler.decide(clocked(index, error_us)).unwrap())
        .collect()
}

/// Feeds chunks that each lie `step_us` beyond the filtered error, until the drift reaches `drift_us`.
/// Each such chunk of 25 ms moves the estimate by a twentieth of the step. Returns the next index.
fn climb(scheduler: &mut Scheduler, first: i64, step_us: i64, drift_us: i64) -> i64 {
    let mut index = first;
    while scheduler.snapshot().drift_error_us != Some(drift_us) {
        let snapshot = scheduler.snapshot();
        let error_us = snapshot.drift_baseline_us.unwrap() + snapshot.drift_error_us.unwrap();
        scheduler
            .decide(clocked(index, error_us + step_us))
            .unwrap();
        index += 1;
        assert!(index < first + 10_000, "the drift must reach {drift_us}");
    }
    index
}

fn corrected(skip_frames: u64, repeat_frames: u64) -> Decision {
    Decision::Write {
        prepend_silence_frames: 0,
        skip_frames,
        repeat_frames,
    }
}

/// A locked scheduler that may correct, with a baseline of zero from one window of exact chunks.
fn correcting() -> Scheduler {
    let mut scheduler = locked(RATE);
    scheduler.set_drift_correction(true);
    feed(&mut scheduler, 1, 20, 0);
    assert_eq!(scheduler.snapshot().drift_error_us, Some(0));
    scheduler
}

#[test]
fn drift_is_the_move_of_the_mean_error_from_its_first_window() {
    let mut scheduler = locked(RATE);
    assert_eq!(scheduler.snapshot().drift_mode.as_str(), "off");
    // An output without a clock gives no estimate, whatever its error.
    scheduler.decide(chunk(25_000, 25_900, Some(0))).unwrap();
    assert_eq!(scheduler.snapshot().last_error_us, Some(900));
    assert_eq!(scheduler.snapshot().drift_error_us, None);
    assert_eq!(scheduler.snapshot().drift_mode.as_str(), "off");
    // The first window of 500 ms is 20 of these chunks. Its plain mean is the baseline: (200 + 400) / 2.
    // A constant error is no drift, so the single reading that placed the anchor decides nothing.
    for index in 2..21 {
        let error_us = if index % 2 == 0 { 200 } else { 400 };
        scheduler.decide(clocked(index, error_us)).unwrap();
        assert_eq!(scheduler.snapshot().drift_error_us, None, "{index}");
    }
    scheduler.decide(clocked(21, 400)).unwrap();
    let snapshot = scheduler.snapshot();
    assert_eq!(snapshot.drift_baseline_us, Some(300));
    assert_eq!(snapshot.drift_error_us, Some(0));
    assert_eq!(snapshot.drift_mode.as_str(), "measuring");
    // After the window each chunk weighs one twentieth: 300 + (500 - 300) / 20.
    scheduler.decide(clocked(22, 500)).unwrap();
    assert_eq!(scheduler.snapshot().drift_error_us, Some(10));
    // A longer chunk weighs by its frames: 310 + (510 - 310) * 2400 / 24000.
    let long = ChunkFacts {
        frames: 2400,
        ..clocked(23, 510)
    };
    scheduler.decide(long).unwrap();
    let snapshot = scheduler.snapshot();
    assert_eq!(snapshot.drift_error_us, Some(30));
    assert_eq!(snapshot.drift_baseline_us, Some(300));
    assert_eq!(snapshot.max_abs_drift_error_us, 30);

    // A reset keeps the last drift readable, and the next anchor starts a new filter and a new baseline.
    scheduler.reset();
    assert_eq!(scheduler.snapshot().drift_error_us, Some(30));
    assert_eq!(scheduler.decide(clocked(40, 0)), Ok(write(0, 0)));
    scheduler.decide(clocked(41, -60)).unwrap();
    assert_eq!(scheduler.snapshot().drift_error_us, None);
    assert_eq!(scheduler.snapshot().drift_baseline_us, None);
    assert_eq!(scheduler.snapshot().max_abs_drift_error_us, 30);
}

#[test]
fn a_scheduler_that_was_not_asked_to_correct_measures_and_changes_no_frame() {
    let mut scheduler = locked(RATE);
    feed(&mut scheduler, 1, 20, 0);
    // The drift climbs to 1.5 ms, far outside the band of 0.4 ms.
    let index = climb(&mut scheduler, 21, 2_000, 1_500);
    // One window of errors 80 ms away is a new position, beyond the 51 ms that soft correction recovers.
    let decisions = feed(&mut scheduler, index, 40, 81_500);
    let snapshot = scheduler.snapshot();
    assert_eq!(snapshot.drift_error_us, Some(81_500));
    assert_eq!(snapshot.max_abs_drift_error_us, 81_500);
    // The scheduler reports that condition once, and acts on nothing.
    assert_eq!((snapshot.resync_conditions, snapshot.resyncs), (1, 0));
    assert_eq!(snapshot.anchors, 1);
    assert!(decisions.iter().all(|decision| *decision == write(0, 0)));
    assert_eq!(snapshot.drift_mode.as_str(), "measuring");
    assert_eq!(snapshot.correction.as_str(), "none");
    assert_eq!(snapshot.correction_refusal, None);
    assert_eq!(snapshot.dropped_frames, 0);
}

#[test]
fn an_outlier_leaves_the_estimate_until_one_window_of_them_moves_it() {
    let mut scheduler = locked(RATE);
    feed(&mut scheduler, 1, 20, 200);
    // A stalled worker writes four chunks late. The filter takes none of them.
    for (index, late_us) in [(21, 100_000), (22, 75_000), (23, 50_000), (24, 2_201)] {
        assert_eq!(
            scheduler.decide(clocked(index, late_us)),
            Ok(write(0, 0)),
            "late {late_us}"
        );
        assert_eq!(scheduler.snapshot().drift_error_us, Some(0));
    }
    assert_eq!(scheduler.snapshot().max_abs_error_us, 100_000);
    // An error 2 ms from the estimate is the last one that counts: (2200 - 200) / 20.
    scheduler.decide(clocked(25, 2_200)).unwrap();
    assert_eq!(scheduler.snapshot().drift_error_us, Some(100));
    // 19 chunks at a new position are 475 ms, and change nothing. The twentieth makes it the estimate.
    feed(&mut scheduler, 26, 19, 30_200);
    assert_eq!(scheduler.snapshot().drift_error_us, Some(100));
    scheduler.decide(clocked(45, 30_200)).unwrap();
    assert_eq!(scheduler.snapshot().drift_error_us, Some(30_000));
    assert_eq!(scheduler.snapshot().drift_baseline_us, Some(200));
    assert_eq!(scheduler.snapshot().anchors, 1);
}

#[test]
fn correction_starts_beyond_400_us_of_drift_and_stops_within_100_us() {
    let mut scheduler = correcting();
    assert_eq!(scheduler.snapshot().drift_mode.as_str(), "correcting");
    // The drift climbs to the edge of the band, and no frame changes.
    for (index, error_us, drift_us) in [
        (21, 2_000, 100),
        (22, 2_100, 200),
        (23, 2_200, 300),
        (24, 2_300, 400),
    ] {
        assert_eq!(scheduler.decide(clocked(index, error_us)), Ok(write(0, 0)));
        assert_eq!(scheduler.snapshot().drift_error_us, Some(drift_us));
    }
    assert_eq!(scheduler.snapshot().correction.as_str(), "none");
    // 400 + (420 - 400) / 20 leaves the band. Late audio drops one frame of 20.8333 us.
    assert_eq!(scheduler.decide(clocked(25, 420)), Ok(corrected(1, 0)));
    assert_eq!(scheduler.snapshot().drift_error_us, Some(401));
    assert_eq!(scheduler.snapshot().correction.as_str(), "drop_frames");
    // The estimate takes each dropped frame at once, and correction runs on inside the band.
    // 380.17 - 1880.17 / 20 = 286.16, then 177.06.
    for (index, drift_us) in [(26, 286), (27, 177)] {
        assert_eq!(
            scheduler.decide(clocked(index, -1_500)),
            Ok(corrected(1, 0))
        );
        assert_eq!(scheduler.snapshot().drift_error_us, Some(drift_us));
    }
    // 73 us is within the release band, so correction stops.
    assert_eq!(scheduler.decide(clocked(28, -1_500)), Ok(write(0, 0)));
    assert_eq!(scheduler.snapshot().drift_error_us, Some(73));
    assert_eq!(scheduler.snapshot().correction.as_str(), "none");
    // It stays off up to the engage band: 363 us passes, where 286 us dropped a frame before.
    for (index, error_us, drift_us) in [(29, 2_000, 170), (30, 2_100, 266), (31, 2_200, 363)] {
        assert_eq!(scheduler.decide(clocked(index, error_us)), Ok(write(0, 0)));
        assert_eq!(scheduler.snapshot().drift_error_us, Some(drift_us));
    }
    let snapshot = scheduler.snapshot();
    // Correction frames stay apart from late frames and silence.
    assert_eq!(
        (snapshot.dropped_frames, snapshot.inserted_silence_frames),
        (0, 0)
    );
    assert_eq!((snapshot.anchors, snapshot.resyncs), (1, 0));
    // A reset ends the correction state.
    scheduler.reset();
    assert_eq!(scheduler.snapshot().correction.as_str(), "none");
}

#[test]
fn early_audio_repeats_a_frame_and_a_constant_error_changes_none() {
    // One window and many more at a constant 600 us: the baseline holds it, and nothing is drift.
    let mut scheduler = locked(RATE);
    scheduler.set_drift_correction(true);
    assert!(
        feed(&mut scheduler, 1, 400, -600)
            .iter()
            .all(|decision| *decision == write(0, 0))
    );
    assert_eq!(scheduler.snapshot().drift_baseline_us, Some(-600));
    assert_eq!(scheduler.snapshot().drift_error_us, Some(0));
    // The audio moves early from there. -400 us is the edge of the band, and -500 us repeats one frame.
    for (index, drift_us) in [(401, -100), (402, -200), (403, -300), (404, -400)] {
        let error_us = -600 + drift_us + 100 - 2_000;
        assert_eq!(scheduler.decide(clocked(index, error_us)), Ok(write(0, 0)));
        assert_eq!(scheduler.snapshot().drift_error_us, Some(drift_us));
    }
    assert_eq!(scheduler.decide(clocked(405, -3_000)), Ok(corrected(0, 1)));
    assert_eq!(scheduler.snapshot().drift_error_us, Some(-500));
    assert_eq!(scheduler.snapshot().correction.as_str(), "repeat_frames");
}

#[test]
fn a_correction_grows_with_the_drift_and_stays_within_half_a_percent_of_the_chunk() {
    // 1800 us beyond the release band over one second: 2.16 frames in 25 ms, 12.96 frames in 150 ms.
    for (frames, dropped) in [(1_200, 3), (7_200, 13)] {
        let mut scheduler = locked(RATE);
        feed(&mut scheduler, 1, 20, 0);
        let index = climb(&mut scheduler, 21, 2_000, 1_900);
        scheduler.set_drift_correction(true);
        let last = ChunkFacts {
            frames,
            ..clocked(index, 1_900)
        };
        assert_eq!(
            scheduler.decide(last),
            Ok(corrected(dropped, 0)),
            "{frames}"
        );
    }
    let mut scheduler = locked(RATE);
    feed(&mut scheduler, 1, 20, 0);
    let index = climb(&mut scheduler, 21, 2_000, 6_000);
    scheduler.set_drift_correction(true);
    // A chunk under 200 frames has no frame within 0.5 %, so it passes unchanged.
    let tiny = ChunkFacts {
        frames: 199,
        ..clocked(index, 6_000)
    };
    assert_eq!(scheduler.decide(tiny), Ok(write(0, 0)));
    // 5900 us beyond the release band asks for 7.08 frames. The chunk gives 1200 / 200.
    assert_eq!(
        scheduler.decide(clocked(index + 1, 6_000)),
        Ok(corrected(6, 0))
    );
}

#[test]
fn a_moved_position_is_corrected_softly_and_only_beyond_51_ms_anchors_again() {
    // 30 ms and 51 ms are within what 0.5 % recovers in 10 s. The chunk gives its limit of six frames.
    for moved_us in [30_000, 51_000] {
        let mut scheduler = correcting();
        assert!(
            feed(&mut scheduler, 21, 19, moved_us)
                .iter()
                .all(|decision| *decision == write(0, 0))
        );
        assert_eq!(scheduler.decide(clocked(40, moved_us)), Ok(corrected(6, 0)));
        let snapshot = scheduler.snapshot();
        assert_eq!(snapshot.drift_error_us, Some(moved_us));
        assert_eq!((snapshot.resync_conditions, snapshot.resyncs), (0, 0));
        assert_eq!(snapshot.anchors, 1);
    }

    // Late by 150 ms: the chunk anchors again. It and five more are due, so they drop whole.
    let mut scheduler = correcting();
    feed(&mut scheduler, 21, 19, 150_000);
    let now_us = 40 * 25_000 + 150_000;
    for index in 40..46 {
        let late = ChunkFacts {
            now_us,
            ..clocked(index, 0)
        };
        assert_eq!(scheduler.decide(late), Ok(Decision::DropChunk), "{index}");
        assert!(!scheduler.snapshot().anchored);
    }
    let due = ChunkFacts {
        now_us,
        ..clocked(46, 0)
    };
    assert_eq!(scheduler.decide(due), Ok(write(0, 0)));
    let snapshot = scheduler.snapshot();
    assert!(snapshot.anchored);
    assert_eq!((snapshot.resync_conditions, snapshot.resyncs), (1, 1));
    assert_eq!(snapshot.anchors, 2);
    assert_eq!(snapshot.dropped_frames, 7_200);

    // Early by 150 ms: the resync waits for the target and pads to it.
    let mut scheduler = correcting();
    feed(&mut scheduler, 21, 19, -150_000);
    assert_eq!(
        scheduler.decide(clocked(40, -150_000)),
        Ok(Decision::Wait { until_us: 995_000 })
    );
    assert_eq!(scheduler.snapshot().resyncs, 1);
    assert!(!scheduler.snapshot().anchored);
    assert_eq!(scheduler.decide(clocked(40, -5_000)), Ok(write(240, 0)));
    assert_eq!(scheduler.snapshot().resyncs, 1);
    assert_eq!(scheduler.snapshot().anchors, 2);
}

#[test]
fn a_stepped_report_widens_the_band_and_a_coarse_one_refuses_correction() {
    let stepped = |index: i64, error_us: i64, step: u64| ChunkFacts {
        report_step_frames: Some(step),
        ..clocked(index, error_us)
    };
    // 64 frames are 1333.33 us. The estimate may move that far without drift, so the band is 1733.33 us.
    let mut scheduler = locked(RATE);
    scheduler.set_drift_correction(true);
    for index in 1..21 {
        scheduler.decide(stepped(index, 0, 64)).unwrap();
    }
    assert_eq!(scheduler.snapshot().drift_mode.as_str(), "correcting");
    for (index, drift_us) in (21..38).zip((100..=1_700).step_by(100)) {
        let decision = scheduler.decide(stepped(index, drift_us + 1_900, 64));
        assert_eq!(decision, Ok(write(0, 0)), "{drift_us}");
        assert_eq!(scheduler.snapshot().drift_error_us, Some(drift_us));
    }
    assert_eq!(
        scheduler.decide(stepped(38, 3_700, 64)),
        Ok(corrected(1, 0))
    );
    assert_eq!(scheduler.snapshot().drift_error_us, Some(1_800));

    // 96 frames are the 2 ms limit. One frame more is too coarse: the scheduler measures and says why.
    for (step, mode, refusal) in [
        (96, "correcting", None),
        (97, "measuring", Some("report_step_too_coarse")),
        (1024, "measuring", Some("report_step_too_coarse")),
    ] {
        let mut scheduler = locked(RATE);
        scheduler.set_drift_correction(true);
        for index in 1..21 {
            scheduler.decide(stepped(index, 0, step)).unwrap();
        }
        // 200 ms away is a new position, far beyond every band.
        for index in 21..80 {
            let decision = scheduler.decide(stepped(index, 200_000, step)).unwrap();
            if refusal.is_some() {
                assert_eq!(decision, write(0, 0), "{step}");
            }
        }
        let snapshot = scheduler.snapshot();
        assert_eq!(snapshot.report_step_frames, Some(step));
        assert_eq!(snapshot.correction_refusal, refusal, "{step}");
        assert_eq!(snapshot.resyncs, u64::from(refusal.is_none()), "{step}");
        if refusal.is_some() {
            assert_eq!(snapshot.drift_mode.as_str(), mode);
            assert_eq!(snapshot.resync_conditions, 1);
            assert_eq!(snapshot.anchors, 1);
        }
    }
    // A scheduler that was not asked to correct refuses nothing.
    let mut scheduler = locked(RATE);
    scheduler.decide(stepped(1, 0, 1024)).unwrap();
    assert_eq!(scheduler.snapshot().correction_refusal, None);
    assert_eq!(scheduler.snapshot().drift_mode.as_str(), "measuring");
}

/// How the output reports the frames that it holds.
#[derive(Clone, Copy)]
enum Report {
    /// The truth, spread evenly by up to this many frames either way.
    Spread(u64),
    /// A cursor that moves in steps of this many frames. The report is never under the truth.
    Stepped(u64),
}
/// When the worker decides, after the output has room for the chunk.
#[derive(Clone, Copy)]
enum Wake {
    /// A random time within this many microseconds.
    Within(u64),
    /// A time that moves this many microseconds each chunk, around one report step.
    /// A worker tick of 1 ms beats that slowly against a queue clock step of 1.33 ms.
    Beat(u64),
}

/// An output that runs on idle silence and then takes one anchored stream of 25 ms chunks.
/// It plays `ppm` parts per million faster than the server clock.
/// The worker feeds it at most 100 ms ahead, as the real worker does.
struct Drifting {
    scheduler: Scheduler,
    ppm: i64,
    report: Report,
    wake: Wake,
    /// Frames that the output accepted.
    written: u64,
    now_us: i64,
    target_us: i64,
    index: u64,
    seed: u64,
    /// Frames that drift correction dropped and repeated.
    dropped: u64,
    repeated: u64,
    /// The position of the first written chunk against its target, by the output clock itself.
    start_us: Option<i64>,
    /// The largest move of a later chunk from that start.
    max_move_us: i64,
}
impl Drifting {
    const CHUNK_FRAMES: u64 = 1200;
    const DEPTH_FRAMES: u64 = 4800;

    fn new(ppm: i64, report: Report, wake: Wake, seed: u64, correct: bool) -> Self {
        let mut scheduler = Scheduler::new(RATE).unwrap();
        scheduler.set_drift_correction(correct);
        let mut output = Self {
            scheduler,
            ppm,
            report,
            wake,
            written: 0,
            now_us: 0,
            target_us: 0,
            index: 0,
            seed: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            dropped: 0,
            repeated: 0,
            start_us: None,
            max_move_us: 0,
        };
        // Each seed starts at another phase of the report step and another distance to the target.
        output.now_us = 1_000_000 + output.below(1_000_000) as i64;
        output.written = output.played(output.now_us) + 2400 + output.below(1200);
        // The first chunk is due just behind the frames in hand, so its anchor pads and drops nothing.
        let held_us = (output.reported() * 1_000_000 / u64::from(RATE)) as i64;
        output.target_us = output.now_us + held_us + output.below(4_000) as i64;
        output
    }
    fn below(&mut self, limit: u64) -> u64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        self.seed % limit.max(1)
    }
    fn step_frames(&self) -> u64 {
        match self.report {
            Report::Spread(frames) => 2 * frames,
            Report::Stepped(frames) => frames,
        }
    }
    fn rate_millihertz(&self) -> i128 {
        i128::from(RATE) * i128::from(1_000_000 + self.ppm) / 1000
    }
    /// The frames that the output played by `now_us`.
    fn played(&self, now_us: i64) -> u64 {
        (i128::from(now_us) * self.rate_millihertz() / 1_000_000_000) as u64
    }
    /// When the output plays this frame.
    fn plays_at_us(&self, frame: u64) -> i64 {
        let rate = self.rate_millihertz();
        ((i128::from(frame) * 1_000_000_000 + rate - 1) / rate) as i64
    }
    /// The frames that the output reports in hand at `now_us`.
    fn reported(&mut self) -> u64 {
        let played = self.played(self.now_us);
        match self.report {
            Report::Spread(frames) => {
                (self.written - played + self.below(2 * frames + 1)).saturating_sub(frames)
            }
            Report::Stepped(frames) => self.written - played / frames * frames,
        }
    }
    /// Runs this many contiguous chunks through the scheduler.
    fn run(&mut self, chunks: u64) {
        for _ in 0..chunks {
            loop {
                self.written = self.written.max(self.played(self.now_us));
                let reported = self.reported();
                let locked = self.scheduler.snapshot().anchored;
                let decision = self
                    .scheduler
                    .decide(ChunkFacts {
                        target_us: self.target_us,
                        mapping_revision: 1,
                        frames: Self::CHUNK_FRAMES,
                        now_us: self.now_us,
                        delay_frames: Some(reported),
                        gap_frames: 0,
                        report_step_frames: (reported > 0).then_some(self.step_frames()),
                    })
                    .unwrap();
                match decision {
                    Decision::Wait { until_us } => self.now_us = until_us.max(self.now_us + 1),
                    Decision::DropChunk => break,
                    Decision::Write {
                        prepend_silence_frames,
                        skip_frames,
                        repeat_frames,
                    } => {
                        let first = self.written + prepend_silence_frames;
                        let error_us = self.plays_at_us(first) - self.target_us;
                        if locked {
                            let start_us = *self.start_us.get_or_insert(error_us);
                            self.max_move_us = self.max_move_us.max((error_us - start_us).abs());
                            self.dropped += skip_frames;
                            self.repeated += repeat_frames;
                        } else {
                            // An anchor starts a new position. Its late frames are no correction.
                            self.start_us = None;
                        }
                        self.written = first + Self::CHUNK_FRAMES + repeat_frames - skip_frames;
                        break;
                    }
                }
            }
            self.target_us += 25_000;
            self.index += 1;
            // The next decision follows the last write of this chunk, which needs room below the depth.
            let step = self.step_frames().max(1);
            let room = (self.written.saturating_sub(Self::DEPTH_FRAMES) / step + 1) * step;
            let room_at_us = self.plays_at_us(room);
            let step_us = (step * 1_000_000 / u64::from(RATE)).max(1);
            let latency = match self.wake {
                Wake::Within(limit_us) => self.below(limit_us),
                Wake::Beat(each_us) => self.index * each_us % step_us,
            };
            self.now_us = (self.now_us + 30).max(room_at_us + latency as i64);
        }
    }
}

/// The reports and wake times that the simulations cover.
/// The beats take 33 s, 11 s, and 3.3 s to cross one step of 1.33 ms.
fn report_models() -> Vec<(&'static str, Report, Wake)> {
    vec![
        ("exact", Report::Spread(0), Wake::Within(300)),
        ("spread 32", Report::Spread(32), Wake::Within(300)),
        ("stepped 64", Report::Stepped(64), Wake::Within(1_333)),
        ("stepped 64, beat 33 s", Report::Stepped(64), Wake::Beat(1)),
        ("stepped 64, beat 11 s", Report::Stepped(64), Wake::Beat(3)),
        (
            "stepped 64, beat 3.3 s",
            Report::Stepped(64),
            Wake::Beat(10),
        ),
    ]
}

#[test]
fn no_frame_changes_without_drift_across_many_anchors_and_every_report_model() {
    for (name, report, wake) in report_models() {
        let mut largest_us = 0;
        for seed in 1..=200 {
            // 120 s hold several periods of the slowest beat.
            let mut output = Drifting::new(0, report, wake, seed, true);
            output.run(4_800);
            let snapshot = output.scheduler.snapshot();
            assert_eq!(snapshot.drift_mode.as_str(), "correcting", "{name}");
            assert_eq!(
                (output.dropped, output.repeated),
                (0, 0),
                "{name}, seed {seed}: drift {:?} us",
                snapshot.drift_error_us
            );
            assert_eq!((snapshot.anchors, snapshot.resyncs), (1, 0), "{name}");
            assert_eq!(snapshot.resync_conditions, 0, "{name}");
            assert_eq!(output.max_move_us, 0, "{name}");
            largest_us = largest_us.max(snapshot.max_abs_drift_error_us);
        }
        // The estimate moves by less than one report step, plus the 0.4 ms band.
        let step_us = match report {
            Report::Spread(frames) => 2 * frames,
            Report::Stepped(frames) => frames,
        } * 1_000_000
            / u64::from(RATE);
        assert!(
            largest_us <= step_us + 400,
            "{name}: drift estimate {largest_us} us"
        );
    }
}

#[test]
fn ten_minutes_of_drift_stay_inside_the_band_and_the_corrections_account_for_it() {
    const CHUNKS: u64 = 24_000;
    for (name, report, wake) in report_models() {
        for ppm in [-500, -50, 50, 500] {
            let mut output = Drifting::new(ppm, report, wake, 7, true);
            output.run(CHUNKS);
            let snapshot = output.scheduler.snapshot();
            let step_us = (output.step_frames() * 1_000_000 / u64::from(RATE)) as i64;
            // The band is 0.4 ms plus one report step. The window lags by 0.25 ms at 500 ppm.
            // A stepped report can also hide one step of the move, and its jitter passes the window in part.
            let bound_us = 400 + 2 * step_us + if ppm.abs() > 50 { 550 } else { 200 };
            assert!(
                output.max_move_us <= bound_us,
                "{name}, {ppm} ppm: moved {} us, bound {bound_us}",
                output.max_move_us
            );
            // A step of the report can add itself to a drift that is still inside the band.
            assert!(
                snapshot.max_abs_drift_error_us as i64 <= 400 + 2 * step_us + 300,
                "{name}, {ppm} ppm: drift estimate {} us",
                snapshot.max_abs_drift_error_us
            );
            // The output gained or lost this many frames against the server.
            let drifted = (CHUNKS * Drifting::CHUNK_FRAMES) as i64 * ppm / 1_000_000;
            let (dropped, repeated) = (output.dropped as i64, output.repeated as i64);
            // The corrections account for the drift within what the band leaves uncorrected.
            let slack = (bound_us * 48 / 1000) + 1;
            assert!(
                (repeated - dropped - drifted).abs() <= slack,
                "{name}, {ppm} ppm: dropped {dropped}, repeated {repeated}, drifted {drifted}"
            );
            // A slow output only drops and a fast one only repeats: the correction never hunts.
            assert_eq!(
                if ppm < 0 { repeated } else { dropped },
                0,
                "{name}, {ppm} ppm"
            );
            assert_eq!((snapshot.anchors, snapshot.resyncs), (1, 0), "{name}");
            assert_eq!(snapshot.dropped_frames, 0, "{name}");
        }
    }
}

#[test]
fn a_measuring_scheduler_reports_an_hour_of_drift_and_changes_no_frame() {
    for ppm in [-500, 500] {
        let mut output = Drifting::new(ppm, Report::Stepped(64), Wake::Within(1_333), 3, false);
        output.run(4_000);
        let snapshot = output.scheduler.snapshot();
        assert_eq!((output.dropped, output.repeated), (0, 0));
        assert_eq!(snapshot.drift_mode.as_str(), "measuring");
        assert_eq!(snapshot.correction.as_str(), "none");
        assert_eq!((snapshot.anchors, snapshot.resyncs), (1, 0));
        // 100 s at 500 ppm are 50 ms. The estimate shows them within its lag and one report step.
        let drift_us = snapshot.drift_error_us.unwrap();
        assert!(
            (48_000..=51_500).contains(&(drift_us * -ppm.signum())),
            "{ppm} ppm: drift {drift_us} us"
        );
    }
    // An hour of a slow output is 1.8 s late. The scheduler counts the condition once and keeps its anchor.
    let mut output = Drifting::new(-500, Report::Spread(0), Wake::Within(300), 3, false);
    output.run(144_000);
    let snapshot = output.scheduler.snapshot();
    assert_eq!((output.dropped, output.repeated), (0, 0));
    assert_eq!((snapshot.resync_conditions, snapshot.resyncs), (1, 0));
    assert_eq!((snapshot.anchors, snapshot.dropped_frames), (1, 0));
    assert!(snapshot.drift_error_us.unwrap() >= 1_790_000);
}

#[test]
fn a_coarse_report_changes_no_frame_and_never_anchors_again() {
    // An ALSA device whose delay steps by its period: 5.3 ms, 10.7 ms, and 21.3 ms.
    for step in [256, 512, 1024] {
        for ppm in [0, 500] {
            for seed in 1..=100 {
                let mut output =
                    Drifting::new(ppm, Report::Stepped(step), Wake::Within(300), seed, true);
                output.run(2_400);
                let snapshot = output.scheduler.snapshot();
                assert_eq!((output.dropped, output.repeated), (0, 0), "step {step}");
                assert_eq!((snapshot.anchors, snapshot.resyncs), (1, 0), "step {step}");
                assert_eq!(snapshot.dropped_frames, 0, "step {step}");
                assert_eq!(snapshot.drift_mode.as_str(), "measuring");
                assert_eq!(snapshot.correction_refusal, Some(COARSE_REPORT));
            }
        }
    }
}

#[test]
fn drift_beyond_the_correction_range_resyncs_and_stays_bounded() {
    // 2 % is four times the speed limit of 0.5 %. Ten minutes drift by 12 s.
    for ppm in [-20_000, 20_000] {
        let mut output = Drifting::new(ppm, Report::Spread(0), Wake::Within(300), 5, true);
        output.run(24_000);
        let snapshot = output.scheduler.snapshot();
        assert!(
            snapshot.resyncs >= 100,
            "{ppm} ppm: {} resyncs",
            snapshot.resyncs
        );
        assert_eq!(snapshot.anchors, snapshot.resyncs + 1);
        assert_eq!(snapshot.resync_conditions, snapshot.resyncs);
        // Soft correction runs up to 51 ms, and the estimate lags the newest chunks by up to one window.
        assert!(
            output.max_move_us <= 75_000,
            "{ppm} ppm: moved {} us",
            output.max_move_us
        );
        if ppm < 0 {
            // A slow output loses the audio that it cannot play in time, and state counts every frame.
            let lost = snapshot.dropped_frames + output.dropped;
            assert!((550_000..=600_000).contains(&lost), "lost {lost}");
        } else {
            // A fast output waits for the server in silence.
            assert_eq!(snapshot.dropped_frames, 0);
            assert!(snapshot.inserted_silence_frames > 0);
        }
    }
}

#[test]
fn the_report_step_is_the_smallest_move_of_the_reported_position() {
    /// Reads a cursor that moves in steps of `step` frames, at each of these times.
    fn measured(step: u64, reads_us: impl Iterator<Item = u64>) -> Option<u64> {
        let mut report = ReportStep::default();
        for now_us in reads_us {
            report.sample(now_us * 48 / 1000 / step * step);
        }
        report.frames()
    }
    // One read tells nothing, and neither does a position that stands still.
    assert_eq!(measured(64, [5_000].into_iter()), None);
    assert_eq!(measured(64, [5_000, 5_100, 5_200].into_iter()), None);
    // A stepped cursor moves by whole steps, however the reads fall against it.
    // A read every 1.333 ms always meets the same phase of a 64-frame step, and a read every 1 ms meets four.
    for step in [64, 256, 1024] {
        for every_us in [1_000, 1_333, 1_700, 25_000] {
            let frames = measured(step, (0..2_000).map(|read| 7_000 + read * every_us)).unwrap();
            assert!(
                frames >= step && frames % step == 0,
                "step {step}, every {every_us} us: {frames}"
            );
        }
        // Reads at the worker's tick find the step itself.
        let reads = (0..2_000).map(|read| 7_000 + read * 1_000);
        assert_eq!(measured(step, reads), Some(step));
    }
    // An exact cursor read once each chunk looks as coarse as the chunk.
    assert_eq!(measured(1, (0..100).map(|read| read * 25_000)), Some(1_200));
    // The worker reads again right behind each decision. 40 us later the cursor moved one or two frames.
    let pairs = (0..100).flat_map(|read| [read * 25_000, read * 25_000 + 40]);
    assert!(measured(1, pairs) <= Some(2));
    // A position that falls back belongs to a reopened output. It measures nothing by itself.
    let mut report = ReportStep::default();
    for position in [640, 704, 10, 74] {
        report.sample(position);
    }
    assert_eq!(report.frames(), Some(64));
}
