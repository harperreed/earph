// ABOUTME: Feed two Drifting instances the same media positions.
// ABOUTME: Emit observed cursors and frame edits at each exclusive chunk end.
use scheduler::{ChunkFacts, Decision, Scheduler};

include!("drifting.inc.rs");

const START_US: i64 = 2_000_000;
const TARGET_US: i64 = 2_062_000;

fn receiver(ppm: i64, step: u64, seed: u64, correct: bool) -> Drifting {
    let (report, wake) = match step {
        0 => (Report::Spread(0), Wake::Within(300)),
        64 => (Report::Stepped(64), Wake::Within(1_333)),
        _ => unreachable!(),
    };
    let mut receiver = Drifting::new(ppm, report, wake, seed, correct);
    receiver.now_us = START_US;
    receiver.written = receiver.played(START_US) + 2_880;
    receiver.target_us = TARGET_US;
    receiver
}

fn sample(receiver: &mut Drifting, target: i64) -> String {
    assert_eq!(receiver.target_us, target);
    assert!(receiver.written >= receiver.played(receiver.now_us));
    let before = receiver.scheduler.snapshot();
    let (drops, repeats) = (receiver.dropped, receiver.repeated);
    receiver.run(1);
    let after = receiver.scheduler.snapshot();
    assert_eq!(after.anchors, 1);
    assert_eq!(after.resyncs, 0);
    assert_eq!(after.dropped_frames, 0);
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}",
        receiver.written,
        receiver.plays_at_us(receiver.written),
        receiver.dropped - drops,
        receiver.repeated - repeats,
        after.inserted_silence_frames - before.inserted_silence_frames,
        receiver.now_us
    )
}

fn main() {
    println!(
        "slow_ppm\tstep\tcorrect\tk\tend_us\ta_written\ta_play_us\ta_drop\ta_repeat\ta_pad\ta_next_us\tb_written\tb_play_us\tb_drop\tb_repeat\tb_pad\tb_next_us"
    );
    for slow_ppm in [-500, 0] {
        for step in [0, 64] {
            for correct in [false, true] {
                let mut a = receiver(slow_ppm, step, 19, correct);
                let mut b = receiver(-slow_ppm, step, 83, correct);
                for k in 1..=24_000 {
                    let end_us = TARGET_US + k * 25_000;
                    let left = sample(&mut a, end_us - 25_000);
                    let right = sample(&mut b, end_us - 25_000);
                    println!(
                        "{slow_ppm}\t{step}\t{}\t{k}\t{end_us}\t{left}\t{right}",
                        u8::from(correct)
                    );
                }
            }
        }
    }
}
