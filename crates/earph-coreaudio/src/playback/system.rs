// ABOUTME: Tracks bounded AudioQueue ownership without equating buffer release with playback.
// ABOUTME: Validates client-rate restart clocks and explicit natural-drain transitions.
use super::*;
use std::{cell::Cell, sync::atomic::AtomicU32};

#[derive(Clone, Copy)]
struct ScheduledSpan {
    placement: NativeEnqueueSpan,
    queue_end: u64,
}
struct Schedule {
    spans: Box<[Option<ScheduledSpan>]>,
    head: usize,
    len: usize,
    enqueued: u64,
    retired: u64,
    queue_end: Option<(u64, f64)>,
    primed_source_start: Option<f64>,
    epochs: Epochs,
    returned: Option<QueueScheduleDiagnostic>,
    /// The latest validated queue clock, in whole queue frames.
    clock: u64,
    /// Queue frames that passed with nothing queued: gaps between buffers, and buffer starts behind the clock.
    /// Audio placed behind the clock cannot play. This is no audible measurement.
    /// Audible frames that reached a dry queue count as well; see `arrived`.
    starved: u64,
    /// The queue frames that the device takes in one cycle. Zero means unknown.
    cycle: u64,
    /// Queue frames before this position may lie in a cycle that the device took without them.
    exposed_until: u64,
    /// The latest buffer: its whole queue start, its whole queue end, and its frames that `append` counted as starved.
    latest: Option<(u64, u64, u64)>,
}
impl Schedule {
    fn copy_spans(&self, destination: &mut [NativeEnqueueSpan]) -> Result<usize, CoreAudioError> {
        if destination.len() < self.len {
            return Err(error(
                ErrorCode::ResourceBudgetExceeded,
                "timing span destination is too small",
            ));
        }
        for (offset, target) in destination.iter_mut().take(self.len).enumerate() {
            *target = self.spans[(self.head + offset) % self.spans.len()]
                .expect("live schedule entries remain until retirement")
                .placement;
        }
        Ok(self.len)
    }
    fn new(capacity: u32, epochs: Epochs) -> Self {
        Self {
            // Each outstanding span contains at least one frame within the unchanged enqueue window.
            spans: vec![None; capacity as usize].into_boxed_slice(),
            head: 0,
            len: 0,
            enqueued: 0,
            retired: 0,
            queue_end: None,
            primed_source_start: None,
            epochs,
            returned: None,
            clock: 0,
            starved: 0,
            cycle: 0,
            exposed_until: 0,
            latest: None,
        }
    }
    fn has_room(&self) -> bool {
        self.len < self.spans.len()
    }
    fn admit(&self, epochs: Epochs, start: u64, frames: u32) -> Result<u64, CoreAudioError> {
        let end = start.checked_add(u64::from(frames)).ok_or(error(
            ErrorCode::OutputFault,
            "AudioQueue payload schedule counter exhausted",
        ))?;
        if epochs != self.epochs
            || frames == 0
            || start != self.enqueued
            || !self.has_room()
            || end
                .checked_sub(self.retired)
                .is_none_or(|n| n > self.spans.len() as u64)
        {
            return Err(error(
                ErrorCode::OutputFault,
                "invalid AudioQueue payload schedule span",
            ));
        }
        Ok(end)
    }
    #[cfg(test)]
    fn append(
        &mut self,
        epochs: Epochs,
        start: u64,
        frames: u32,
        sample: f64,
        flags: u32,
    ) -> Result<(), CoreAudioError> {
        self.append_at_or_after(epochs, start, frames, sample, flags, None)
    }
    fn append_at_or_after(
        &mut self,
        epochs: Epochs,
        start: u64,
        frames: u32,
        sample: f64,
        flags: u32,
        earliest: Option<f64>,
    ) -> Result<(), CoreAudioError> {
        // Keep the exact SDK result even when validation fails after native acceptance.
        self.returned = Some(QueueScheduleDiagnostic {
            sample_time_bits: Some(sample.to_bits()),
            flags,
            payload_start: start,
            frames,
            epochs,
        });
        let payload_end = self.admit(epochs, start, frames)?;
        // The SDK accepted this admitted payload even if its schedule evidence is unusable.
        self.enqueued = payload_end;
        let queue_start = Some(sample)
            .filter(|sample| {
                flags & 1 != 0
                    && sample.is_finite()
                    && *sample >= 0.0
                    && *sample < 9007199254740992.0
            })
            .ok_or(error(
                ErrorCode::OutputFault,
                "AudioQueue returned no precise buffer schedule",
            ))?;
        if earliest.is_some_and(|min| queue_start < min) {
            return Err(error(
                ErrorCode::OutputFault,
                "AudioQueue scheduled source before its requested start",
            ));
        }
        if earliest.is_some() {
            self.primed_source_start = Some(queue_start);
        }
        let start_whole = queue_start.floor() as u64;
        let fraction = queue_start.fract();
        let end_whole = start_whole.checked_add(u64::from(frames)).ok_or(error(
            ErrorCode::OutputFault,
            "AudioQueue schedule endpoint exhausted",
        ))?;
        // Split coordinates preserve a fractional endpoint without rounding it into an earlier whole frame.
        let queue_end = end_whole
            .checked_add(u64::from(fraction > 0.0))
            .filter(|end| *end < 9007199254740992)
            .ok_or(error(
                ErrorCode::OutputFault,
                "AudioQueue buffer schedule exceeds precise range",
            ))?;
        if self.queue_end.is_some_and(|(whole, part)| {
            start_whole < whole || (start_whole == whole && fraction < part)
        }) {
            return Err(error(
                ErrorCode::OutputFault,
                "AudioQueue buffer schedule overlaps its predecessor",
            ));
        }
        // The queue had nothing from its predecessor's end to this start, and nothing playable behind the clock.
        let covered = self.queue_end.map_or(start_whole, |(whole, _)| whole);
        let empty_until = self.clock.min(end_whole).max(start_whole);
        self.starved = self
            .starved
            .saturating_add(empty_until.saturating_sub(covered));
        let tail = (self.head + self.len) % self.spans.len();
        self.spans[tail] = Some(ScheduledSpan {
            placement: NativeEnqueueSpan {
                epochs,
                accepted_start: start,
                accepted_end: payload_end,
                queue_start: sample,
                queue_end_whole: end_whole,
                queue_end_fraction: fraction,
            },
            queue_end,
        });
        self.len += 1;
        self.queue_end = Some((end_whole, fraction));
        self.latest = Some((start_whole, end_whole, empty_until - start_whole));
        Ok(())
    }
    /// Records how the latest buffer met the queue.
    /// `dry` means that the queue had released every earlier buffer, so it had nothing left to render.
    /// The device takes whole cycles ahead of the queue clock. A cycle that found the queue dry plays silence to its end,
    /// and the queue never plays what it places inside such a cycle. It reports nothing.
    /// The measured queue took a cycle when its clock was one cycle before it, so taken cycles end at most two cycles past the clock.
    /// So frames behind a dry arrival count as starved when their buffer holds a nonzero sample:
    /// through one cycle past that buffer's start, and at least through two cycles past the latest queue clock.
    /// Late silence loses nothing. The count is an upper bound: a dry queue whose next cycle had not begun loses no frame.
    fn arrived(&mut self, dry: bool, audible: bool) {
        let Some((start, end, counted)) = self.latest else {
            return;
        };
        if dry {
            let cycle = self.cycle.max(end - start);
            let taken = self.clock.saturating_add(self.cycle.saturating_mul(2));
            self.exposed_until = self
                .exposed_until
                .max(start.saturating_add(cycle))
                .max(taken);
        }
        if audible {
            let exposed = self.exposed_until.min(end).saturating_sub(start);
            self.starved = self.starved.saturating_add(exposed.saturating_sub(counted));
        }
    }
    fn retire(&mut self, epochs: Epochs, queue_frame: u64) -> Result<u64, CoreAudioError> {
        if epochs != self.epochs {
            return Err(error(
                ErrorCode::OutputFault,
                "AudioQueue schedule generation changed",
            ));
        }
        self.clock = self.clock.max(queue_frame);
        while self.len != 0 {
            let span =
                self.spans[self.head].expect("live schedule entries remain until retirement");
            if queue_frame < span.queue_end {
                break;
            }
            self.retired = span.placement.accepted_end;
            self.spans[self.head] = None;
            self.head = (self.head + 1) % self.spans.len();
            self.len -= 1;
        }
        Ok(self.retired)
    }
    /// The initial source window spans the same two observed device cycles used for priming.
    fn primed_source_in_startup(&self) -> Option<f64> {
        self.primed_source_start
            .filter(|first| (self.clock as f64) < *first + 2.0 * self.cycle as f64)
    }
    fn drain_frontier(&mut self, drain: &Drain, ready: bool) -> Option<Option<u64>> {
        if drain.complete() {
            self.retired = self.enqueued;
            self.spans.fill(None);
            self.len = 0;
            Some(Some(self.retired))
        } else if drain.phase.get() == DrainPhase::Draining {
            // Stop(false) resets the timeline; only its completion may retire the remaining payload.
            Some(ready.then_some(self.retired))
        } else {
            None
        }
    }
}

// Payload slots hold at most 65,536 frames. A silence-only slot owns no payload credit.
const PRIMING_SLOT: u32 = u32::MAX;
struct Slots {
    capacities: Box<[u32]>,
    frames: Box<[AtomicU32]>,
    // The single queue owner admits every buffer. Only its return callback clears a live slot.
    admitted_frames: AtomicU64,
    admitted_buffers: AtomicU64,
    fault: &'static FaultSignal,
}
impl Slots {
    fn new(total: u32, period: u32, fault: &'static FaultSignal) -> Self {
        let capacities: Box<[_]> = (0..total.div_ceil(period))
            .map(|i| period.min(total - i * period))
            .collect();
        Self {
            frames: capacities.iter().map(|_| AtomicU32::new(0)).collect(),
            capacities,
            admitted_frames: AtomicU64::new(0),
            admitted_buffers: AtomicU64::new(0),
            fault,
        }
    }
    // The queue owner calls this before giving the slot to AudioQueue.
    fn claim(&self, index: usize, count: u32) -> Result<bool, CoreAudioError> {
        let capacity = self
            .capacities
            .get(index)
            .copied()
            .ok_or(error(ErrorCode::OutputFault, "invalid queue slot"))?;
        if count == 0 || count > capacity {
            return Err(error(ErrorCode::OutputFault, "invalid queue slot span"));
        }
        let slot = &self.frames[index];
        if slot.load(Ordering::Acquire) != 0 {
            return Ok(false);
        }
        let Some(total) = self
            .admitted_frames
            .load(Ordering::Relaxed)
            .checked_add(u64::from(count))
        else {
            self.fault
                .latch(OutputFaultReason::RingCursorInvalid, None, None);
            return Err(error(
                ErrorCode::OutputFault,
                "AudioQueue frame count exhausted",
            ));
        };
        self.admitted_frames.store(total, Ordering::Relaxed);
        // Each admitted buffer has at least one frame.
        self.admitted_buffers.fetch_add(1, Ordering::Relaxed);
        slot.store(count, Ordering::Release);
        Ok(true)
    }
    fn claim_silence(&self, index: usize) -> Result<(), CoreAudioError> {
        let slot = self
            .frames
            .get(index)
            .ok_or(error(ErrorCode::OutputFault, "invalid priming slot"))?;
        slot.compare_exchange(0, PRIMING_SLOT, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| {
                error(
                    ErrorCode::OutputFault,
                    "priming requires an unused queue slot",
                )
            })
    }
    fn release(&self, index: usize) {
        let Some(slot) = self.frames.get(index) else {
            self.fault
                .latch(OutputFaultReason::CallbackBufferPointer, None, None);
            return;
        };
        let count = slot.swap(0, Ordering::AcqRel);
        if count != PRIMING_SLOT && (count == 0 || count > self.capacities[index]) {
            self.fault
                .latch(OutputFaultReason::RingCursorInvalid, None, None);
        }
    }
    /// Moves staged frames into the buffer of a free slot and returns their count.
    /// A whole slot always moves. Frames that fill no whole slot wait for more frames.
    /// With `tail` they move as one short buffer, once no whole slot lies before them and the credit covers them all.
    /// A tail that waits reaches the queue only with the frames that complete its slot.
    /// The queue may have rendered past that slot by then, so a writer that has no more frames flushes the tail.
    fn fill(
        &self,
        index: usize,
        ring: &Ring,
        destination: &mut [u8],
        credit: u64,
        tail: bool,
    ) -> Result<usize, CoreAudioError> {
        let capacity = self
            .capacities
            .get(index)
            .copied()
            .ok_or(error(ErrorCode::OutputFault, "invalid queue slot"))?;
        if destination.len() < capacity as usize * ring.frame_bytes {
            return Err(error(
                ErrorCode::OutputFault,
                "queue buffer is smaller than its admitted slot",
            ));
        }
        let read = ring.read.load(Ordering::Acquire);
        let finished = ring.finished.load(Ordering::Acquire);
        let write = ring.write.load(Ordering::Acquire);
        let available = write
            .checked_sub(read)
            .filter(|v| *v <= ring.capacity)
            .ok_or(error(ErrorCode::OutputFault, "invalid staging cursor"))?;
        // A flushed tail leaves whole: the credit never splits it.
        let short = finished || (tail && available <= credit);
        let available = available.min(credit);
        if available == 0 || (available < u64::from(capacity) && !short) {
            return Ok(0);
        }
        let count = available.min(u64::from(capacity)) as u32;
        if !self.claim(index, count)? {
            return Ok(0);
        }
        for frame in 0..count as usize {
            let source = ((read + frame as u64) % ring.capacity) as usize * ring.frame_bytes;
            for byte in 0..ring.frame_bytes {
                destination[frame * ring.frame_bytes + byte] =
                    ring.bytes[source + byte].load(Ordering::Relaxed);
            }
        }
        ring.read.store(read + u64::from(count), Ordering::Release);
        Ok(count as usize)
    }
    fn counts(frames: impl Iterator<Item = u32>) -> (u64, u64) {
        frames
            .filter(|&count| count != 0 && count != PRIMING_SLOT)
            .fold((0, 0), |(frames, buffers), count| {
                (frames + u64::from(count), buffers + 1)
            })
    }
    fn pending(&self) -> u64 {
        Self::counts(self.frames.iter().map(|slot| slot.load(Ordering::Acquire))).0
    }
    fn acquisition(&self) -> (u64, u64) {
        // Read each slot once so frames and callbacks describe the same set of returned buffers.
        let (frames, buffers) =
            Self::counts(self.frames.iter().map(|slot| slot.load(Ordering::Acquire)));
        (
            self.admitted_frames.load(Ordering::Relaxed) - frames,
            self.admitted_buffers.load(Ordering::Relaxed) - buffers,
        )
    }
    fn cancel_pending(&self) {
        // After synchronous Stop, abandon claims the SDK never returned.
        let (frames, buffers) = Self::counts(
            self.frames
                .iter()
                .map(|slot| slot.swap(0, Ordering::AcqRel)),
        );
        self.admitted_frames.fetch_sub(frames, Ordering::Relaxed);
        self.admitted_buffers.fetch_sub(buffers, Ordering::Relaxed);
    }
}
#[derive(Clone, Copy)]
struct ClockRead {
    sample_bits: u64,
    flags: u32,
    discontinuity: bool,
    enqueued: u64,
}
#[cfg(any(target_os = "macos", test))]
struct FreshQueueRead {
    restart: Option<u64>,
    clock: Option<ClockRead>,
    running_before: Option<bool>,
}
#[cfg(any(target_os = "macos", test))]
impl FreshQueueRead {
    fn pending(restart: Option<u64>) -> Self {
        Self {
            restart,
            clock: None,
            running_before: None,
        }
    }
}
struct Clock {
    raw_last: Cell<Option<f64>>,
    read: Cell<Option<ClockRead>>,
}
impl Clock {
    fn validate_read(&self, read: ClockRead) -> Result<Option<u64>, CoreAudioError> {
        self.read.set(Some(read));
        self.observe(
            (read.flags & 1 != 0).then_some(f64::from_bits(read.sample_bits)),
            read.discontinuity,
        )
    }
    fn begin_read(&self) {
        self.read.set(None);
    }
    fn record_read(&self, sample: f64, flags: u32, discontinuity: bool, enqueued: u64) {
        self.read.set(Some(ClockRead {
            sample_bits: sample.to_bits(),
            flags,
            discontinuity,
            enqueued,
        }));
    }
    fn diagnostics(&self, mut diagnostics: QueueDiagnostics) -> QueueDiagnostics {
        if let Some(read) = self.read.get() {
            let sample = f64::from_bits(read.sample_bits);
            diagnostics.sample_bits = Some(read.sample_bits);
            diagnostics.sample_finite = sample.is_finite().then_some(sample);
            diagnostics.flags = Some(read.flags);
            diagnostics.discontinuity = Some(read.discontinuity);
            diagnostics.observed_enqueued = Some(read.enqueued);
        }
        diagnostics.last_valid = self.raw_last.get().map(|sample| sample.floor() as u64);
        diagnostics
    }
    fn new() -> Self {
        Self {
            raw_last: Cell::new(None),
            read: Cell::new(None),
        }
    }
    fn observe(
        &self,
        sample: Option<f64>,
        discontinuity: bool,
    ) -> Result<Option<u64>, CoreAudioError> {
        if discontinuity {
            return Err(error(
                ErrorCode::OutputFault,
                "AudioQueue timeline discontinuity",
            ));
        }
        let Some(sample) = sample else {
            return Ok(None);
        };
        let message = if !sample.is_finite() {
            Some("AudioQueue client clock is non-finite")
        } else if sample < 0.0 {
            Some("AudioQueue client clock is negative")
        } else if sample >= 9007199254740992.0 {
            Some("AudioQueue client clock exceeds exact whole-frame range")
        } else {
            None
        };
        if let Some(message) = message {
            return Err(error(ErrorCode::OutputFault, message));
        }
        let whole = sample.floor() as u64;
        if self.raw_last.get().is_some_and(|last| sample < last) {
            return Err(error(
                ErrorCode::OutputFault,
                "AudioQueue clock moved backwards",
            ));
        }
        self.raw_last.set(Some(sample));
        Ok(Some(whole))
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum DrainPhase {
    WaitingForStart,
    Running,
    Draining,
    Complete,
    Cancelled,
}

struct Drain {
    phase: Cell<DrainPhase>,
}
impl Drain {
    const fn new() -> Self {
        Self {
            phase: Cell::new(DrainPhase::WaitingForStart),
        }
    }
    fn observe(&self, running: bool) {
        match (self.phase.get(), running) {
            (DrainPhase::WaitingForStart, true) => self.phase.set(DrainPhase::Running),
            (DrainPhase::Draining, false) => self.phase.set(DrainPhase::Complete),
            _ => {}
        }
    }
    fn request(&self) -> bool {
        if self.phase.get() != DrainPhase::Running {
            return false;
        }
        self.phase.set(DrainPhase::Draining);
        true
    }
    fn cancel(&self) {
        self.phase.set(DrainPhase::Cancelled);
    }
    fn complete(&self) -> bool {
        self.phase.get() == DrainPhase::Complete
    }
    #[cfg(target_os = "macos")]
    fn accepts_audio(&self) -> bool {
        matches!(
            self.phase.get(),
            DrainPhase::WaitingForStart | DrainPhase::Running
        )
    }
}
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub(super) mod native;
#[cfg(test)]
mod tests;

pub(super) fn same_device_configuration(opened: &DeviceSnapshot, current: &DeviceSnapshot) -> bool {
    fn format_eq(a: &crate::StreamFormat, b: &crate::StreamFormat) -> bool {
        a.sample_rate_hz == b.sample_rate_hz
            && [
                a.format_id,
                a.format_flags,
                a.bytes_per_packet,
                a.frames_per_packet,
                a.bytes_per_frame,
                a.channels_per_frame,
                a.bits_per_channel,
            ] == [
                b.format_id,
                b.format_flags,
                b.bytes_per_packet,
                b.frames_per_packet,
                b.bytes_per_frame,
                b.channels_per_frame,
                b.bits_per_channel,
            ]
    }
    opened.uid == current.uid
        && opened.object_id == current.object_id
        && current.alive
        && opened.nominal_rate_hz == current.nominal_rate_hz
        && opened.buffer_frames == current.buffer_frames
        && opened.output_streams.len() == current.output_streams.len()
        && opened
            .output_streams
            .iter()
            .zip(&current.output_streams)
            .all(|(a, b)| {
                a.object_id == b.object_id
                    && format_eq(&a.physical, &b.physical)
                    && format_eq(&a.virtual_format, &b.virtual_format)
            })
}

/// Returns the queue frames that the device takes in one cycle, or zero when the device reports no usable rate.
fn device_cycle_frames(buffer_frames: u32, device_rate_hz: f64, client_rate_hz: u32) -> u64 {
    if !device_rate_hz.is_finite() || device_rate_hz <= 0.0 {
        return 0;
    }
    (f64::from(buffer_frames) * f64::from(client_rate_hz) / device_rate_hz).ceil() as u64
}
/// Two client-rate device cycles cover this queue's look-ahead and next device cycle.
fn priming_frames(cycle: u64, capacity: u64) -> Option<u64> {
    cycle
        .checked_mul(2)
        .filter(|frames| *frames > 0 && *frames <= capacity)
}
/// Returns whether these PCM bytes hold a nonzero sample.
fn audible(bytes: &[u8]) -> bool {
    bytes.iter().any(|byte| *byte != 0)
}

fn enqueue_credit(enqueued: u64, frontier: u64, capacity: u64) -> Result<u64, CoreAudioError> {
    let pending = enqueued
        .checked_sub(frontier)
        .filter(|pending| *pending <= capacity)
        .ok_or(error(
            ErrorCode::OutputFault,
            "AudioQueue client window exceeds its admitted capacity",
        ))?;
    Ok(capacity - pending)
}

const CLOCK_PROGRESS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
struct Readiness {
    frozen_prefix: Cell<Option<u64>>,
    ready: Cell<bool>,
    running: Cell<Option<bool>>,
    status: Cell<Option<i32>>,
    advanced_at: Cell<std::time::Duration>,
    frame: Cell<u64>,
}
impl Readiness {
    fn new() -> Self {
        Self {
            frozen_prefix: Cell::new(None),
            ready: Cell::new(false),
            running: Cell::new(None),
            status: Cell::new(None),
            advanced_at: Cell::new(std::time::Duration::ZERO),
            frame: Cell::new(0),
        }
    }
    fn begin(&self, frame: u64) {
        self.ready.set(false);
        self.running.set(None);
        self.status.set(None);
        self.advanced_at.set(std::time::Duration::ZERO);
        self.frame.set(frame);
    }
    fn deadline(&self, elapsed: std::time::Duration) -> Result<(), CoreAudioError> {
        if elapsed.saturating_sub(self.advanced_at.get()) >= CLOCK_PROGRESS_TIMEOUT {
            return Err(CoreAudioError {
                code: ErrorCode::OutputFault,
                message: "AudioQueue made no validated client-clock progress within five seconds",
                os_status: self.status.get().filter(|status| *status != 0),
            });
        }
        Ok(())
    }
    fn before_clock(
        &self,
        running: bool,
        seen_running: bool,
        elapsed: std::time::Duration,
    ) -> Result<bool, CoreAudioError> {
        self.running.set(Some(running));
        if !running && seen_running {
            return Err(error(
                ErrorCode::OutputFault,
                "AudioQueue stopped outside pause or completed drain",
            ));
        }
        if !self.ready.get() || !running {
            self.deadline(elapsed)?;
        }
        Ok(running)
    }
    fn clock_status(
        &self,
        status: i32,
        invalid_run_state: i32,
        elapsed: std::time::Duration,
        startup: bool,
    ) -> Result<bool, CoreAudioError> {
        self.status.set(Some(status));
        if status == 0 {
            return Ok(true);
        }
        if startup && !self.ready.get() && status == invalid_run_state {
            self.deadline(elapsed)?;
            return Ok(false);
        }
        Err(CoreAudioError {
            code: ErrorCode::OutputFault,
            message: "cannot read AudioQueue client clock in its observed run state",
            os_status: Some(status),
        })
    }
    fn pre_origin_pending(
        &self,
        sample: Option<f64>,
        discontinuity: bool,
        has_origin: bool,
        elapsed: std::time::Duration,
        startup: bool,
    ) -> Result<bool, CoreAudioError> {
        // An unusable pre-start sample cannot break an origin that has not been established.
        // Waiting neither retires payload nor extends the existing startup deadline.
        if startup
            && !self.ready.get()
            && (!discontinuity || !has_origin)
            && sample.is_some_and(|sample| sample.is_finite() && sample < 0.0)
        {
            self.deadline(elapsed)?;
            return Ok(true);
        }
        Ok(false)
    }
    fn backward_pending(
        &self,
        sample: Option<f64>,
        last: Option<f64>,
        discontinuity: bool,
        active: bool,
        elapsed: std::time::Duration,
    ) -> Result<bool, CoreAudioError> {
        // A one-coordinate retreat can be almost two raw frames.
        // It stays unknown and cannot advance retirement or refresh progress.
        if active
            && self.ready.get()
            && !discontinuity
            && sample.zip(last).is_some_and(|(sample, last)| {
                (0.0..9007199254740992.0).contains(&sample)
                    && (0.0..9007199254740992.0).contains(&last)
                    && sample < last
                    && last.floor() - sample.floor() <= 1.0
            })
        {
            self.deadline(elapsed)?;
            return Ok(true);
        }
        Ok(false)
    }
    fn sample(
        &self,
        frame: Option<u64>,
        elapsed: std::time::Duration,
        startup: bool,
    ) -> Result<Option<u64>, CoreAudioError> {
        if let Some(frame) = frame {
            if frame > self.frame.get() {
                self.frame.set(frame);
                self.advanced_at.set(elapsed);
            }
            self.deadline(elapsed)?;
            self.ready.set(true);
            return Ok(Some(frame));
        }
        if !startup || self.ready.get() {
            return Err(error(
                ErrorCode::OutputFault,
                "AudioQueue lost its valid client sample time",
            ));
        }
        self.deadline(elapsed)?;
        Ok(None)
    }
}

fn queue_running(value: u32) -> bool {
    value != 0
}
