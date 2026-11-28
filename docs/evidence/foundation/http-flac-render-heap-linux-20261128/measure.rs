// ABOUTME: Counts complete HTTP render steps and separates progress reports from packet retirement.
// ABOUTME: Records fixed counters on the renderer and writes the result after the measured interval.
use super::*;
use earph_step_allocations::tracked;
use std::cell::Cell;
#[derive(Clone, Copy, Default, serde::Serialize)]
struct Counts {
    steps: u64,
    frames: u64,
    allocations: usize,
    frees: usize,
}
thread_local! {
    pub(super) static PROGRESS: Cell<bool> = const { Cell::new(false) };
    pub(super) static RETIRED: Cell<bool> = const { Cell::new(false) };
    static GROUPS: Cell<[Counts; 4]> = Cell::new([Counts::default();4]);
}
pub(super) fn step(
    playback: &mut Playback,
    events: &SyncSender<Event>,
) -> Result<bool, EngineError> {
    const FIXTURE_FRAMES: u64 = 65_537;
    if !playback.is_network() || !playback.started || playback.stream_position == FIXTURE_FRAMES {
        return playback.unmeasured_step(events);
    }
    let before = playback.stream_position;
    PROGRESS.set(false);
    RETIRED.set(false);
    let (result, counts) = tracked(|| playback.unmeasured_step(events));
    let mut groups = GROUPS.get();
    let group = &mut groups[usize::from(PROGRESS.get()) + 2 * usize::from(RETIRED.get())];
    group.steps += 1;
    group.frames += playback.stream_position - before;
    group.allocations += counts.allocations;
    group.frees += counts.frees;
    GROUPS.set(groups);
    if playback.stream_position == FIXTURE_FRAMES {
        let dir = std::env::var_os("EARPH_RENDERER_WORKER_DIRECTORY").unwrap();
        std::fs::write(
            std::path::PathBuf::from(dir).join("heap.json"),
            serde_json::to_vec_pretty(&groups).unwrap(),
        )
        .unwrap();
    }
    result
}
