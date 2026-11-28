// ABOUTME: Counts heap traffic during whole filtered steps on the owner's rendering thread.
// ABOUTME: Records only fixed-size counters until the last generated program frame reaches ALSA.
use super::*;
use earph_step_allocations::{AllocationCounts, tracked};
use std::cell::Cell;

#[derive(Clone, Copy, Default, serde::Serialize)]
struct Group {
    steps: u64,
    submitted_program_frames: u64,
    allocations: usize,
    frees: usize,
    max_allocations_per_step: usize,
    max_frees_per_step: usize,
}

impl Group {
    fn record(&mut self, frames: u64, counts: AllocationCounts) {
        self.steps += 1;
        self.submitted_program_frames += frames;
        self.allocations += counts.allocations;
        self.frees += counts.frees;
        self.max_allocations_per_step = self.max_allocations_per_step.max(counts.allocations);
        self.max_frees_per_step = self.max_frees_per_step.max(counts.frees);
    }
}

#[derive(Clone, Copy, Default, serde::Serialize)]
struct Measurement {
    packets_600_frames: u32,
    packets_1800_frames: u32,
    submitted_program_frames: u64,
    other_steps: Group,
    admission_only: Group,
    audio_only: Group,
    admission_and_audio: Group,
}

thread_local! {
    static PACKETS: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    static MEASUREMENT: Cell<Measurement> = Cell::new(Measurement::default());
}

pub(super) fn admitted(frames: usize) {
    let (small, large) = PACKETS.get();
    match frames {
        600 => PACKETS.set((small + 1, large)),
        1800 => PACKETS.set((small, large + 1)),
        _ => {}
    }
}

pub(super) fn step<C: PlaybackClock>(
    source: &mut SendspinPlayback<C>,
) -> Result<bool, EngineError> {
    const PROGRAM_FRAMES: u64 = 4800 + 43200;
    let mut measurement = MEASUREMENT.get();
    if source.pipeline.is_none() || measurement.submitted_program_frames == PROGRAM_FRAMES {
        return source.uninstrumented_step();
    }
    PACKETS.set((0, 0));
    let before = source.submitted_frames;
    let (result, counts) = tracked(|| source.uninstrumented_step());
    let (small, large) = PACKETS.get();
    measurement.packets_600_frames += small;
    measurement.packets_1800_frames += large;
    if measurement.packets_600_frames == 0 && measurement.packets_1800_frames == 0 {
        return result;
    }
    let frames = if source.span == Span::Audio {
        source.submitted_frames - before
    } else {
        0
    };
    measurement.submitted_program_frames += frames;
    let group = match (small + large > 0, frames > 0) {
        (false, false) => &mut measurement.other_steps,
        (false, true) => &mut measurement.audio_only,
        (true, false) => &mut measurement.admission_only,
        (true, true) => &mut measurement.admission_and_audio,
    };
    group.record(frames, counts);
    MEASUREMENT.set(measurement);
    if measurement.submitted_program_frames == PROGRAM_FRAMES {
        let path = std::env::var_os("EARPH_FILTERED_STEP_REPORT").unwrap();
        std::fs::write(path, serde_json::to_vec_pretty(&measurement).unwrap()).unwrap();
    }
    result
}
