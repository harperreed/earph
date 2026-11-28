// ABOUTME: Stores decoded stereo frames in one preparation-time allocation for the renderer.
// ABOUTME: Keeps a single head lease while the shared timeline handles credits, overlap and clears.
use super::*;
use std::ops::Range;

/// A renderer borrows frames from the timeline rather than moving a packet allocation.
pub struct RendererChunk(PcmChunk);

impl RendererChunk {
    pub fn frames(&self) -> usize {
        self.0.frames()
    }
    pub fn format(&self) -> StreamFormat {
        self.0.format()
    }
    pub fn format_revision(&self) -> u64 {
        self.0.format_revision()
    }
    pub fn position(&self) -> ServerPosition {
        self.0.position()
    }
    pub fn end_position(&self) -> ServerPosition {
        self.0.end_position()
    }
}

/// Single-reader timeline for the engine. The head lease borrows decoded frames from this owner.
pub struct RendererTimeline {
    timeline: PlayerTimeline,
    held: Option<u64>,
}

impl RendererTimeline {
    pub fn metadata_capacity_bytes(limits: TimelineLimits) -> usize {
        limits.chunks * size_of::<Entry>()
    }
    pub fn prepare(binding: PlayerBinding, limits: TimelineLimits) -> Result<Self, PlayerError> {
        let entries = reserve_queue(limits.chunks)?;
        let frames = reserve_queue(limits.decoded_frames)?;
        let timeline =
            PlayerTimeline::with_storage(binding, limits, entries, PcmStorage::Renderer(frames));
        Ok(Self {
            timeline,
            held: None,
        })
    }
    pub fn set_participation(&mut self, player: bool, playback: bool) -> Result<(), PlayerError> {
        self.timeline.set_participation(player, playback)
    }
    pub fn apply(
        &mut self,
        event: PlayerEvent<'_>,
        binding: PlayerBinding,
        accept: bool,
        written: Option<ServerPosition>,
    ) -> Result<TimelineAction, PlayerError> {
        self.timeline.apply(event, binding, accept, written)
    }
    pub fn advance_server_time(
        &mut self,
        now: ServerPosition,
        delay: u32,
    ) -> Result<(), PlayerError> {
        self.timeline.advance_server_time(now, delay)
    }
    pub fn format(&self) -> Option<StreamFormat> {
        self.timeline.format()
    }
    pub fn stream_active(&self) -> bool {
        self.timeline.stream_active()
    }
    pub fn usage(&self) -> TimelineUsage {
        self.timeline.usage()
    }
    pub fn cancel(&mut self) -> Result<(), PlayerError> {
        self.timeline.cancel()
    }
    /// Retire buffered audio and timestamp bounds while the selected format remains active.
    /// A held chunk stays charged until its renderer releases it.
    pub fn discard_buffered_audio(&mut self) -> Result<(), PlayerError> {
        self.timeline.reset()
    }
    pub fn take_chunk(&mut self) -> Option<RendererChunk> {
        if self.held.is_some() {
            return None;
        }
        let chunk = self.timeline.take_chunk()?;
        self.held = Some(chunk.id);
        Some(RendererChunk(chunk))
    }
    pub fn is_current(&self, chunk: &RendererChunk) -> bool {
        self.timeline.is_current(&chunk.0)
    }
    /// Borrow stereo frames from a signed 16-bit chunk.
    pub fn frames(
        &self,
        chunk: &RendererChunk,
        range: Range<usize>,
    ) -> Result<impl Iterator<Item = &[i16; 2]>, PlayerError> {
        let arena = self.arena(chunk, &range)?;
        if chunk.format() != StreamFormat::PCM {
            return Err(PlayerError::UnsupportedFormat);
        }
        Ok(arena.range(range))
    }
    /// Read signed stereo samples at the chunk's original integer precision.
    pub fn frames_i32(
        &self,
        chunk: &RendererChunk,
        range: Range<usize>,
    ) -> Result<impl Iterator<Item = [i32; 2]>, PlayerError> {
        let arena = self.arena(chunk, &range)?;
        let packed = chunk.format() == StreamFormat::PCM24;
        let length = chunk.frames();
        Ok(range.map(move |index| {
            let [left, right] = arena[index].map(i32::from);
            if packed {
                let [lo_l, lo_r] = arena[length + index / 2][index % 2].to_le_bytes();
                [left << 8 | i32::from(lo_l), right << 8 | i32::from(lo_r)]
            } else {
                [left, right]
            }
        }))
    }
    fn arena(
        &self,
        chunk: &RendererChunk,
        range: &Range<usize>,
    ) -> Result<&VecDeque<[i16; 2]>, PlayerError> {
        if self.held != Some(chunk.0.id) || self.timeline.timeline_id != chunk.0.timeline_id {
            return Err(PlayerError::UnknownChunk);
        }
        if range.start > range.end || range.end > chunk.frames() {
            return Err(PlayerError::NumericRange);
        }
        let PcmStorage::Renderer(frames) = &self.timeline.pcm else {
            unreachable!()
        };
        Ok(frames)
    }
    pub fn release_chunk(&mut self, chunk: RendererChunk) -> Result<(), PlayerError> {
        self.timeline.release_chunk(chunk.0)?;
        self.held = None;
        Ok(())
    }
}

/// Store the high words first. Packed 24-bit chunks follow them with both channels' low bytes.
/// Each suffix slot holds two stereo frames' low bytes, with one unused word for an odd tail.
pub(super) fn append(
    arena: &mut VecDeque<[i16; 2]>,
    format: StreamFormat,
    payload: &[u8],
) -> Result<usize, PlayerError> {
    let frames = payload.len() / format.bytes_per_frame();
    let packed = format == StreamFormat::PCM24;
    let slots = if packed {
        frames + frames.div_ceil(2)
    } else {
        frames
    };
    if slots > arena.capacity() - arena.len() {
        return Err(PlayerError::LocalBudget);
    }
    if packed {
        let (frames, _) = payload.as_chunks::<6>();
        arena.extend(frames.iter().map(|&[_, l1, l2, _, r1, r2]| {
            [i16::from_le_bytes([l1, l2]), i16::from_le_bytes([r1, r2])]
        }));
        let low_bytes = |frame: &[u8; 6]| i16::from_le_bytes([frame[0], frame[3]]);
        arena.extend(
            frames
                .chunks(2)
                .map(|pair| [low_bytes(&pair[0]), pair.get(1).map_or(0, low_bytes)]),
        );
    } else {
        arena.extend(
            payload.as_chunks::<4>().0.iter().map(|&[l0, l1, r0, r1]| {
                [i16::from_le_bytes([l0, l1]), i16::from_le_bytes([r0, r1])]
            }),
        );
    }
    Ok(slots * size_of::<[i16; 2]>())
}

fn reserve_queue<T>(capacity: usize) -> Result<VecDeque<T>, PlayerError> {
    let mut queue = VecDeque::new();
    queue
        .try_reserve_exact(capacity)
        .map_err(|_| PlayerError::LocalBudget)?;
    if queue.capacity() != capacity {
        return Err(PlayerError::LocalBudget);
    }
    Ok(queue)
}

/// A clear usually removes a suffix. A replacement with an earlier wire timestamp can leave a hole.
/// In that case visit each stored frame once. The held head stays resident even when revoked.
pub(super) fn reclaim(
    frames: &mut VecDeque<[i16; 2]>,
    mut spans: impl Iterator<Item = (usize, bool)> + Clone,
) -> usize {
    let mut retained = 0;
    let mut discarded = false;
    let mut has_hole = false;
    for (length, keep) in spans.clone() {
        if keep {
            retained += length;
            has_hole |= discarded;
        } else {
            discarded = true;
        }
    }
    if !has_hole {
        frames.truncate(retained);
        return 0;
    }
    let mut scanned = 0;
    let mut remaining = 0;
    let mut keep = false;
    frames.retain(|_| {
        scanned += 1;
        if remaining == 0 {
            (remaining, keep) = spans.next().expect("each frame belongs to a charged chunk");
        }
        remaining -= 1;
        keep
    });
    scanned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impossible_descriptor_and_sample_capacities_return_budget_errors() {
        assert!(matches!(
            reserve_queue::<Entry>(usize::MAX),
            Err(PlayerError::LocalBudget)
        ));
        assert_eq!(
            reserve_queue::<[i16; 2]>(usize::MAX),
            Err(PlayerError::LocalBudget)
        );
    }

    #[test]
    fn suffix_clear_visits_no_samples_and_sparse_clear_scans_once() {
        let mut frames: VecDeque<_> = (0..10).map(|v| [v, -v]).collect();
        assert_eq!(reclaim(&mut frames, [(8, true), (2, false)].into_iter()), 0);
        assert_eq!(
            reclaim(&mut frames, [(2, true), (3, false), (3, true)].into_iter()),
            8
        );
        assert!(
            frames
                .iter()
                .copied()
                .eq([[0, 0], [1, -1], [5, -5], [6, -6], [7, -7]])
        );
        frames.resize(MAX_DECODED_FRAMES, [0, 0]);
        let spans = [(1, true), (1, false), (MAX_DECODED_FRAMES - 2, true)];
        assert_eq!(reclaim(&mut frames, spans.into_iter()), MAX_DECODED_FRAMES);
        assert_eq!(frames.len(), MAX_DECODED_FRAMES - 1);
    }
}
