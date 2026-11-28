// ABOUTME: Reserves bounded storage for simultaneous local PCM decoding and graph preparation.
// ABOUTME: Keeps stalled file work charged until its owning decoder thread exits.
use earph_core::{
    EngineError, ErrorCode,
    audio::MemoryBudget,
    queue::{LocalQueue, QueueEntry},
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

pub(crate) const PACKETS: usize = 3;
pub(crate) const PACKET_BYTES: usize = 512 * 1024;
pub(crate) const STACK_BYTES: usize = 1024 * 1024;
// Besides retained output, each decoder can own a 1 MiB encoded packet, a stereo i64
// conversion vector with its DoP carry, decoded codec planes, metadata and the reader ring.
const DECODE_WORK_BYTES: usize = 4 * 1024 * 1024;
const LANE_BYTES: usize = PACKETS * PACKET_BYTES + STACK_BYTES + DECODE_WORK_BYTES;
pub(crate) const STORAGE_BYTES: u64 = (2 * LANE_BYTES) as u64;
/// Maps the consumed output cursor to a local entry. Source and graph admission share its layout.
pub(crate) struct PositionSpan {
    pub entry: Arc<QueueEntry>,
    pub start: u64,
    pub source_start: u64,
    pub end: u64,
}
pub(crate) const POSITION_HISTORY_BYTES: u64 =
    (LocalQueue::MAX_ENTRIES * size_of::<PositionSpan>()) as u64;

static LIVE_LANES: AtomicUsize = AtomicUsize::new(0);
pub(crate) struct LaneBudget;
impl LaneBudget {
    pub(crate) fn reserve() -> Result<Self, EngineError> {
        LIVE_LANES
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |live| {
                let count = live.checked_add(1)?;
                MemoryBudget::default()
                    .admit(count.checked_mul(LANE_BYTES)?)
                    .ok()?;
                Some(count)
            })
            .map_err(|_| {
                EngineError::new(
                    ErrorCode::ResourceBudgetExceeded,
                    "local decoder lanes exceed the engine memory budget",
                )
            })?;
        Ok(Self)
    }
}
impl Drop for LaneBudget {
    fn drop(&mut self) {
        LIVE_LANES.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(crate) fn graph_allowance(engine_limit: u64, local_pcm: bool) -> u64 {
    // Retired filesystem calls can outlive a source change. Account their live permits too.
    let lanes = LIVE_LANES
        .load(Ordering::Acquire)
        .max(if local_pcm { 2 } else { 0 });
    let history = if local_pcm { POSITION_HISTORY_BYTES } else { 0 };
    engine_limit
        .saturating_sub(history)
        .saturating_sub((lanes as u64).saturating_mul(LANE_BYTES as u64))
}
