// ABOUTME: Decides whether the Sendspin head chunk waits, pads, drops, or writes, corrects drift by whole frames, and paces idle silence.
// ABOUTME: Uses checked integer arithmetic over caller-supplied facts; it reads no clock and performs no I/O.

//! Rounding rules. All comparisons use exact integers in frame-microseconds
//! (`microseconds * sample_rate`), so the reported delay is never rounded first.
//! - Wait time rounds up to a whole microsecond. The wake time then lies inside the pad window.
//! - Pad silence rounds to the nearest frame. A tie rounds up.
//! - Late frames round up, so the first written frame is never behind its target.
//! - A recorded error rounds to the nearest microsecond. A tie rounds away from zero.
//! - The drift estimate keeps frame-microseconds, and its division truncates toward zero.
//! - A correction count rounds up, so an engaged correction moves at least one frame.
//! - A reported drift rounds to the nearest microsecond, as a recorded error does.

/// While anchoring, a longer lead waits and a shorter positive lead becomes silence.
pub const ANCHOR_PAD_LIMIT_US: i64 = 5_000;
/// While locked, a timestamp gap up to this length becomes silence. A longer gap anchors again.
pub const SHORT_GAP_LIMIT_US: i64 = 100_000;
/// While locked, a chunk later than this counts as late. It still writes: the count acts on nothing.
/// Admitted, not measured.
pub const LATE_LIMIT_US: i64 = 20_000;
/// The drift estimate averages the chunk errors over this much audio.
/// A shorter window follows the jitter of the output's report.
/// A longer window lags a drifting clock by the drift times the window: 0.25 ms at 500 ppm here.
/// The mean of the first window after an anchor is the baseline. Drift is the estimate's distance from it.
/// Admitted, not measured.
pub const DRIFT_WINDOW_MS: u64 = 500;
/// A chunk error this far from the estimate, plus one report step, is no drift:
/// a stalled worker or a starved output moved it. The estimate ignores it.
/// One window of such errors means that the position itself moved, and the estimate then takes their mean.
pub const DRIFT_OUTLIER_US: i64 = 2_000;
/// Correction starts when the drift leaves this band plus one report step.
/// A report that steps can sit anywhere within one step of the truth, so a move of one step is no evidence.
/// Without drift, a simulated report jitter of 0.67 ms moved the estimate by at most 0.5 ms,
/// so a report of that kind needs its step in the band.
pub const DRIFT_ENGAGE_US: i64 = 400;
/// Correction stops when the drift is back inside this band plus one report step.
/// It is the dead band that the pinned specification suggests.
/// The distance to `DRIFT_ENGAGE_US` keeps a steady drift from switching the correction at each chunk.
pub const DRIFT_RELEASE_US: i64 = 100;
/// A correction removes the drift beyond the release band over this much audio.
/// It gives one frame per 25 ms chunk at 48 kHz until that drift exceeds 0.83 ms.
pub const DRIFT_RECOVERY_US: i64 = 1_000_000;
/// A chunk gives or takes at most one frame in this many: the 0.5 % speed limit of the specification.
pub const CORRECTION_FRAME_SPAN: u64 = 200;
/// A held-frame report that steps further than this is too coarse to steer on.
/// Correction then stays off, and state names the reason. A queue clock that steps 64 frames at 48 kHz is 1.33 ms.
pub const REPORT_STEP_LIMIT_US: i64 = 2_000;
/// A drift beyond this limit, plus one report step, is beyond soft correction.
/// The specification sets it: 1 ms plus what the 0.5 % speed limit recovers in 10 s.
/// A correcting scheduler then anchors the chunk again. A measuring one only counts it.
pub const RESYNC_LIMIT_US: i64 = 51_000;
/// The reason that state gives when a requested correction stays off for a coarse report.
pub const COARSE_REPORT: &str = "report_step_too_coarse";
const MICROS_PER_SECOND: i128 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleError {
    ZeroSampleRate,
    Overflow,
}

/// Facts about the head chunk at one decision. Both times share one local clock domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkFacts {
    /// Local time of the chunk's first frame, from `UsableMapping::port_target`.
    pub target_us: i64,
    /// Revision of the mapping that produced `target_us`.
    pub mapping_revision: u64,
    pub frames: u64,
    pub now_us: i64,
    /// Frames the output still holds before a new write becomes audible. `None` means unknown.
    pub delay_frames: Option<u64>,
    /// Whole frames between the previous chunk's end and this chunk's start.
    /// The caller computes this from the timeline positions. Anchoring ignores it.
    pub gap_frames: u64,
    /// The smallest step that the output's held-frame report has shown, in frames.
    /// `None` means that the output reported no frames in hand at this decision, or showed no step yet.
    /// An output without a clock reports none right after a write. Its delay then measures no drift.
    pub report_step_frames: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Keep the chunk and decide again at `until_us`. This time never exceeds the target.
    Wait { until_us: i64 },
    /// Write the silence, then the chunk without its first `skip_frames` frames.
    /// Write the first remaining frame `repeat_frames` more times before it.
    Write {
        prepend_silence_frames: u64,
        skip_frames: u64,
        repeat_frames: u64,
    },
    /// Discard the whole chunk and decide again with the next one.
    DropChunk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriftMode {
    /// No estimate runs: the output gave no usable held-frame report at the latest decision.
    Off,
    /// The estimate runs, and every frame passes unchanged.
    Measuring,
    /// The estimate runs, and the scheduler drops or repeats frames beyond its band.
    Correcting,
}
impl DriftMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Measuring => "measuring",
            Self::Correcting => "correcting",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Correction {
    /// The latest decision changed no frame for drift.
    None,
    /// The latest decision dropped frames: the output plays late.
    DropFrames,
    /// The latest decision repeated a frame: the output plays early.
    RepeatFrames,
}
impl Correction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::DropFrames => "drop_frames",
            Self::RepeatFrames => "repeat_frames",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Qualification {
    Unqualified,
}
impl Qualification {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unqualified => "unqualified",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScheduleSnapshot {
    pub anchored: bool,
    /// Times a chunk took an anchor. A wait and a dropped chunk take none.
    pub anchors: u64,
    /// The first locked error after the latest anchor.
    pub start_error_us: Option<i64>,
    pub last_error_us: Option<i64>,
    pub max_abs_error_us: u64,
    pub inserted_silence_frames: u64,
    pub dropped_frames: u64,
    /// Contiguous chunks that were due more than `LATE_LIMIT_US` before the output could play them.
    /// The output ran dry or fell behind the server clock. The count changes no decision.
    pub late_chunks: u64,
    /// The head start of the first chunk after the latest reset: its target minus the time it was first seen.
    /// The output delay is not subtracted. A reset keeps the value until the next first chunk.
    pub first_lead_us: Option<i64>,
    /// The smallest first lead so far.
    pub min_first_lead_us: Option<i64>,
    /// The time from the first sight of that chunk to its first decision.
    pub first_wait_us: Option<u64>,
    /// The longest first wait so far.
    pub max_first_wait_us: u64,
    /// Mapping revision of the last decision.
    pub mapping_revision: Option<u64>,
    /// Whether the last decision had a reported output delay.
    pub delay_known: bool,
    /// The drift at the latest clocked chunk, in microseconds: the filtered error minus its baseline.
    /// A positive value means that the audio moved late since the anchor.
    /// `None` means that no baseline exists: no clocked chunk yet, or under one window since the anchor.
    pub drift_error_us: Option<i64>,
    /// The baseline of the latest anchor: the mean chunk error of its first window, in microseconds.
    /// It holds the anchor's own placement error and any constant bias of the report. Nothing steers on it.
    pub drift_baseline_us: Option<i64>,
    /// The largest drift since the scheduler started.
    pub max_abs_drift_error_us: u64,
    /// Times the drift went beyond the soft correction range. A measuring scheduler acts on none of them.
    pub resync_conditions: u64,
    /// Times a correcting scheduler anchored a chunk again for such a drift.
    pub resyncs: u64,
    /// Whether the latest decision measured or corrected drift.
    pub drift_mode: DriftMode,
    /// Why a requested correction stays off. `None` while it runs or was never requested.
    pub correction_refusal: Option<&'static str>,
    /// The report step that the latest decision used, in frames.
    pub report_step_frames: Option<u64>,
    /// What the latest decision did about drift. The worker counts the frames that reach the output.
    pub correction: Correction,
    pub qualification: Qualification,
}

/// Anchors the first chunk to its target, then measures the error of contiguous playback and corrects its drift.
#[derive(Clone, Copy, Debug)]
pub struct Scheduler {
    sample_rate: u32,
    processing_delay_frames: u64,
    stats: ScheduleSnapshot,
    head: Head,
    drift: Drift,
    /// Whether the session asked for drift correction. Without it the scheduler only measures.
    correct: bool,
}

/// How far the first chunk after a reset has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Head {
    /// No chunk was seen since the reset.
    Unseen,
    /// The first chunk was seen at this local time and awaits its first decision.
    Seen {
        at_us: i64,
    },
    Decided,
}

impl Scheduler {
    pub fn new(sample_rate: u32) -> Result<Self, ScheduleError> {
        if sample_rate == 0 {
            return Err(ScheduleError::ZeroSampleRate);
        }
        Ok(Self {
            processing_delay_frames: 0,
            sample_rate,
            stats: ScheduleSnapshot {
                anchored: false,
                anchors: 0,
                start_error_us: None,
                last_error_us: None,
                max_abs_error_us: 0,
                inserted_silence_frames: 0,
                dropped_frames: 0,
                late_chunks: 0,
                first_lead_us: None,
                min_first_lead_us: None,
                first_wait_us: None,
                max_first_wait_us: 0,
                mapping_revision: None,
                delay_known: false,
                drift_error_us: None,
                drift_baseline_us: None,
                max_abs_drift_error_us: 0,
                resync_conditions: 0,
                resyncs: 0,
                drift_mode: DriftMode::Off,
                correction_refusal: None,
                report_step_frames: None,
                correction: Correction::None,
                qualification: Qualification::Unqualified,
            },
            head: Head::Unseen,
            drift: Drift::default(),
            correct: false,
        })
    }

    /// Turns drift correction on or off. A scheduler measures only until this turns it on.
    /// Correction drops and repeats frames, so only an explicit request may turn it on.
    pub fn set_drift_correction(&mut self, enabled: bool) {
        self.correct = enabled;
    }

    /// Anchor again at the next chunk, after a clear or an underrun. Cumulative statistics stay.
    pub fn reset(&mut self) {
        self.stats.anchored = false;
        self.stats.start_error_us = None;
        self.stats.correction = Correction::None;
        self.head = Head::Unseen;
        self.drift = Drift::default();
    }

    /// Records the head start of the first chunk since the last reset.
    /// Call it when the chunk first has a target, even while no decision can run.
    /// A later call changes nothing until the next reset. A value outside the range saturates.
    pub fn sight(&mut self, target_us: i64, now_us: i64) {
        see(&mut self.stats, &mut self.head, target_us, now_us);
    }

    pub fn snapshot(&self) -> ScheduleSnapshot {
        self.stats
    }

    /// A filter change anchors the next chunk against its actual signal delay.
    pub(crate) fn set_processing_delay(&mut self, frames: u64) {
        self.processing_delay_frames = frames;
        self.reset();
    }

    /// Decide what to do with the head chunk. An error leaves the scheduler unchanged.
    pub fn decide(&mut self, chunk: ChunkFacts) -> Result<Decision, ScheduleError> {
        let rate = i128::from(self.sample_rate);
        // An unknown delay counts as zero.
        let delay = mul(
            i128::from(chunk.delay_frames.unwrap_or(0)) + i128::from(self.processing_delay_frames),
            MICROS_PER_SECOND,
        )?;
        // Time until a frame written now reaches its target, in frame-microseconds.
        // The delay enters here and nowhere else.
        let lead = sub(
            mul(sub(chunk.target_us.into(), chunk.now_us.into())?, rate)?,
            delay,
        )?;
        let gap = mul(i128::from(chunk.gap_frames), MICROS_PER_SECOND)?;
        // Work on a copy, so a failed decision commits nothing.
        let mut stats = self.stats;
        let mut head = self.head;
        let mut drift = self.drift;
        stats.mapping_revision = Some(chunk.mapping_revision);
        stats.delay_known = chunk.delay_frames.is_some();
        stats.correction = Correction::None;
        stats.report_step_frames = chunk.report_step_frames;
        // A step in frame-microseconds. A report that steps too far measures, and corrects nothing.
        let report_step = match chunk.report_step_frames {
            Some(frames) => Some(mul(frames.into(), MICROS_PER_SECOND)?),
            None => None,
        };
        let steerable =
            report_step.is_some_and(|step| step <= i128::from(REPORT_STEP_LIMIT_US) * rate);
        stats.drift_mode = match report_step {
            None => DriftMode::Off,
            Some(_) if self.correct && steerable => DriftMode::Correcting,
            Some(_) => DriftMode::Measuring,
        };
        stats.correction_refusal =
            (self.correct && report_step.is_some() && !steerable).then_some(COARSE_REPORT);
        let locked = stats.anchored && gap <= mul(SHORT_GAP_LIMIT_US.into(), rate)?;
        // The chunk's first frame leaves after the delay and the gap silence.
        let raw = if locked { sub(gap, lead)? } else { 0 };
        let observed = match report_step {
            Some(report_step) if locked => {
                let correct = stats.drift_mode == DriftMode::Correcting;
                Some(drift.observe(raw, chunk.frames, report_step, rate, correct)?)
            }
            _ => None,
        };
        let step = observed.map_or(Step::Hold, |observed| observed.step);
        if let Some(observed) = observed {
            // These values precede the correction that this decision makes.
            stats.drift_error_us = match observed.drift {
                Some(drift) => Some(narrow(round_nearest(drift, rate)?)?),
                None => None,
            };
            stats.drift_baseline_us = match observed.baseline {
                Some(baseline) => Some(narrow(round_nearest(baseline, rate)?)?),
                None => None,
            };
            if let Some(drift) = stats.drift_error_us {
                stats.max_abs_drift_error_us =
                    stats.max_abs_drift_error_us.max(drift.unsigned_abs());
            }
            if observed.left_range {
                stats.resync_conditions = add(stats.resync_conditions, 1)?;
            }
        }
        let decision = if locked && step != Step::Resync {
            let error = narrow(round_nearest(raw, rate)?)?;
            if error > LATE_LIMIT_US {
                stats.late_chunks = add(stats.late_chunks, 1)?;
            }
            stats.inserted_silence_frames = add(stats.inserted_silence_frames, chunk.gap_frames)?;
            stats.start_error_us.get_or_insert(error);
            stats.last_error_us = Some(error);
            stats.max_abs_error_us = stats.max_abs_error_us.max(error.unsigned_abs());
            let (skip_frames, repeat_frames) = match step {
                Step::Drop(frames) => {
                    stats.correction = Correction::DropFrames;
                    (frames, 0)
                }
                Step::Repeat(frames) => {
                    stats.correction = Correction::RepeatFrames;
                    (0, frames)
                }
                Step::Hold | Step::Resync => (0, 0),
            };
            Decision::Write {
                prepend_silence_frames: chunk.gap_frames,
                skip_frames,
                repeat_frames,
            }
        } else {
            if step == Step::Resync {
                stats.resyncs = add(stats.resyncs, 1)?;
            }
            if stats.anchored {
                // A long gap or a resync starts a new anchor attempt with this chunk.
                head = Head::Unseen;
            }
            stats.anchored = false;
            stats.start_error_us = None;
            drift = Drift::default();
            see(&mut stats, &mut head, chunk.target_us, chunk.now_us);
            if let Head::Seen { at_us } = head {
                let wait = chunk.now_us.saturating_sub(at_us).max(0).unsigned_abs();
                stats.first_wait_us = Some(wait);
                stats.max_first_wait_us = stats.max_first_wait_us.max(wait);
                head = Head::Decided;
            }
            anchor(&mut stats, lead, rate, chunk)?
        };
        self.stats = stats;
        self.head = head;
        self.drift = drift;
        Ok(decision)
    }
}

/// Records the first lead when no chunk was seen since the reset.
fn see(stats: &mut ScheduleSnapshot, head: &mut Head, target_us: i64, now_us: i64) {
    if *head != Head::Unseen {
        return;
    }
    let lead = target_us.saturating_sub(now_us);
    stats.first_lead_us = Some(lead);
    stats.min_first_lead_us = Some(
        stats
            .min_first_lead_us
            .map_or(lead, |least| least.min(lead)),
    );
    *head = Head::Seen { at_us: now_us };
}

/// Place one chunk against its own target. A `Write` locks the scheduler.
fn anchor(
    stats: &mut ScheduleSnapshot,
    lead: i128,
    rate: i128,
    chunk: ChunkFacts,
) -> Result<Decision, ScheduleError> {
    let pad_limit = mul(ANCHOR_PAD_LIMIT_US.into(), rate)?;
    if lead > pad_limit {
        // Wake when the lead fits the pad window. Rounding up guarantees progress.
        let wait_us = ceil_div(sub(lead, pad_limit)?, rate)?;
        let until_us = narrow(
            i128::from(chunk.now_us)
                .checked_add(wait_us)
                .ok_or(ScheduleError::Overflow)?,
        )?;
        return Ok(Decision::Wait { until_us });
    }
    if lead > 0 {
        let silence = frames_of(round_nearest(lead, MICROS_PER_SECOND)?)?;
        stats.inserted_silence_frames = add(stats.inserted_silence_frames, silence)?;
        stats.anchors = add(stats.anchors, 1)?;
        stats.anchored = true;
        return Ok(Decision::Write {
            prepend_silence_frames: silence,
            skip_frames: 0,
            repeat_frames: 0,
        });
    }
    let late = ceil_div(
        lead.checked_neg().ok_or(ScheduleError::Overflow)?,
        MICROS_PER_SECOND,
    )?;
    if late >= i128::from(chunk.frames) {
        stats.dropped_frames = add(stats.dropped_frames, chunk.frames)?;
        return Ok(Decision::DropChunk);
    }
    let skip_frames = frames_of(late)?;
    stats.dropped_frames = add(stats.dropped_frames, skip_frames)?;
    stats.anchors = add(stats.anchors, 1)?;
    stats.anchored = true;
    Ok(Decision::Write {
        prepend_silence_frames: 0,
        skip_frames,
        repeat_frames: 0,
    })
}

/// What one locked chunk does about drift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Hold,
    /// Drop this many leading frames: the output plays late.
    Drop(u64),
    /// Write the first frame this many more times: the output plays early.
    Repeat(u64),
    /// The drift left the soft correction range. Anchor again.
    Resync,
}

/// What the filter knows after one chunk, before that chunk's own correction.
#[derive(Clone, Copy, Debug)]
struct Observed {
    /// The filtered error minus the baseline, in frame-microseconds. `None` before the baseline exists.
    drift: Option<i128>,
    baseline: Option<i128>,
    /// Whether this chunk took the drift beyond the soft correction range.
    left_range: bool,
    step: Step,
}

/// Filters the chunk errors of one anchor, and turns their drift into frame corrections.
/// Drift is the move of the filtered error from the mean of its first window.
/// A constant bias of the output's report sits in that baseline, so it is no drift.
/// The pinned specification suggests the correction: whole frames, dropped or repeated at a chunk start.
#[derive(Clone, Copy, Debug, Default)]
struct Drift {
    /// The filtered error in frame-microseconds. A positive value means late audio.
    error: i128,
    /// Frames of audio that the estimate averages, at most one window.
    seen: u64,
    /// The filtered error when the first window was full.
    baseline: Option<i128>,
    /// Frames of audio in the outliers since the last error that the estimate took.
    astray: u64,
    /// The sum of those outliers, each times its frames.
    astray_sum: i128,
    engaged: bool,
    /// Whether the drift is beyond the soft correction range now.
    beyond: bool,
}
impl Drift {
    /// Takes the error of one chunk of `frames` frames, in frame-microseconds.
    /// `report_step` is one step of the output's report in the same unit.
    /// The estimate takes a correction at once, so the next error confirms it instead of repeating it.
    /// The caller works on a copy, so an error commits nothing.
    fn observe(
        &mut self,
        raw: i128,
        frames: u64,
        report_step: i128,
        rate: i128,
        correct: bool,
    ) -> Result<Observed, ScheduleError> {
        self.filter(raw, frames, report_step, rate)?;
        let baseline = self.baseline;
        let drift = match baseline {
            Some(baseline) => Some(sub(self.error, baseline)?),
            None => None,
        };
        let band = |limit_us: i64| add_wide(mul(limit_us.into(), rate)?, report_step);
        let magnitude = drift.map_or(0, i128::abs);
        let beyond = magnitude > band(RESYNC_LIMIT_US)?;
        let left_range = beyond && !self.beyond;
        self.beyond = beyond;
        let step = if !correct || drift.is_none() {
            Step::Hold
        } else if beyond {
            Step::Resync
        } else {
            if magnitude > band(DRIFT_ENGAGE_US)? {
                self.engaged = true;
            } else if magnitude <= band(DRIFT_RELEASE_US)? {
                self.engaged = false;
            }
            let limit = frames / CORRECTION_FRAME_SPAN;
            if !self.engaged || limit == 0 {
                Step::Hold
            } else {
                let excess = sub(magnitude, band(DRIFT_RELEASE_US)?)?;
                let wanted = ceil_div(
                    mul(excess, frames.into())?,
                    mul(DRIFT_RECOVERY_US.into(), rate)?,
                )?;
                let moved = frames_of(wanted)?.clamp(1, limit);
                if drift > Some(0) {
                    Step::Drop(moved)
                } else {
                    Step::Repeat(moved)
                }
            }
        };
        let moved = match step {
            Step::Drop(frames) => -i128::from(frames),
            Step::Repeat(frames) => i128::from(frames),
            Step::Hold | Step::Resync => 0,
        };
        self.error = add_wide(self.error, mul(moved, MICROS_PER_SECOND)?)?;
        Ok(Observed {
            drift,
            baseline,
            left_range,
            step,
        })
    }

    fn filter(
        &mut self,
        raw: i128,
        frames: u64,
        report_step: i128,
        rate: i128,
    ) -> Result<(), ScheduleError> {
        if frames == 0 {
            return Ok(());
        }
        let window = u64::try_from(rate * i128::from(DRIFT_WINDOW_MS) / 1000)
            .map_err(|_| ScheduleError::Overflow)?
            .max(1);
        let innovation = sub(raw, self.error)?;
        let gate = add_wide(mul(DRIFT_OUTLIER_US.into(), rate)?, report_step)?;
        // The first error after an anchor starts the mean, whatever the reading that placed the anchor said.
        if self.seen > 0 && innovation.abs() > gate {
            self.astray = self.astray.saturating_add(frames);
            self.astray_sum = add_wide(self.astray_sum, mul(raw, frames.into())?)?;
            if self.astray >= window {
                // One window of outliers is a new position, not a stall. Their mean is a full window.
                self.error = self.astray_sum / i128::from(self.astray);
                self.seen = window;
                (self.astray, self.astray_sum) = (0, 0);
            }
        } else {
            (self.astray, self.astray_sum) = (0, 0);
            // The first window is a plain mean. After it each chunk weighs its share of one window.
            self.seen = self.seen.saturating_add(frames).min(window);
            let weighted = mul(innovation, frames.min(self.seen).into())?;
            self.error = add_wide(self.error, weighted / i128::from(self.seen))?;
        }
        if self.baseline.is_none() && self.seen >= window {
            self.baseline = Some(self.error);
        }
        Ok(())
    }
}

/// Measures how far an output's held-frame report steps.
/// The report gives a playback position, and a cursor that moves in steps moves that position by whole steps.
/// So the smallest move between two reads is never under the step.
/// An exact cursor shows a small move as soon as two reads follow each other closely.
/// The worker reads at each decision and again at the write behind it, so that happens at every chunk.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReportStep {
    position: Option<u64>,
    frames: Option<u64>,
}
impl ReportStep {
    /// The output reported that it played `position` frames.
    pub fn sample(&mut self, position: u64) {
        // A position that fell back belongs to a reopened output, and one that stood still tells nothing.
        let moved = self
            .position
            .and_then(|seen| position.checked_sub(seen))
            .filter(|moved| *moved > 0);
        if let Some(moved) = moved {
            self.frames = Some(self.frames.map_or(moved, |least| least.min(moved)));
        }
        self.position = Some(position);
    }

    /// The smallest move so far, in frames: an upper bound of the step. `None` before the first move.
    pub fn frames(&self) -> Option<u64> {
        self.frames
    }
}

/// Turns successive mapped server times into a non-decreasing sequence.
/// `PlayerTimeline::advance_server_time` rejects a decreasing value, and a new mapping can step back.
#[derive(Clone, Copy, Debug, Default)]
pub struct MonotonicClamp {
    highest: Option<i64>,
}
impl MonotonicClamp {
    /// Return `value`, or the highest earlier value when `value` is lower.
    pub fn clamp(&mut self, value: i64) -> i64 {
        let clamped = self.highest.map_or(value, |highest| highest.max(value));
        self.highest = Some(clamped);
        clamped
    }
}

/// Paces the silence that keeps a running output from running dry while no audio is due.
/// It estimates the frames that the output holds from the accepted frames and the local clock.
/// An output without a clock accepts frames faster than it plays them, so only this estimate bounds it.
/// Every value stays far inside the `i128` range, so the arithmetic saturates and never fails.
#[derive(Clone, Copy, Debug)]
pub struct SilencePacer {
    sample_rate: i128,
    depth_frames: u64,
    /// When an output at the nominal rate has played every accepted frame, in frame-microseconds.
    horizon: Option<i128>,
}
impl SilencePacer {
    /// Idle silence keeps `depth_frames` in the output.
    pub fn new(sample_rate: u32, depth_frames: u64) -> Result<Self, ScheduleError> {
        if sample_rate == 0 {
            return Err(ScheduleError::ZeroSampleRate);
        }
        Ok(Self {
            sample_rate: sample_rate.into(),
            depth_frames,
            horizon: None,
        })
    }

    /// The output dropped its frames, after a suspend or an underrun recovery.
    pub fn reset(&mut self) {
        self.horizon = None;
    }

    /// The output accepted these frames of audio or silence at `now_us`.
    pub fn accepted(&mut self, now_us: i64, frames: u64) {
        let now = self.frame_micros(now_us);
        let played = self.horizon.map_or(now, |horizon| horizon.max(now));
        self.horizon = Some(played.saturating_add(i128::from(frames) * MICROS_PER_SECOND));
    }

    /// A running output reported that it holds these frames at `now_us`.
    /// A zero report corrects nothing: an output without a clock reports zero right after a write.
    pub fn correct(&mut self, now_us: i64, held_frames: u64) {
        if held_frames > 0 {
            let held = i128::from(held_frames) * MICROS_PER_SECOND;
            self.horizon = Some(self.frame_micros(now_us).saturating_add(held));
        }
    }

    /// Returns the silence frames that fill the output to its depth at `now_us`.
    /// The silence also fits before `before_us`. A waiting head chunk sets that limit:
    /// more silence would delay it past its target.
    /// Idle silence ends `contiguous` playback and makes the next chunk anchor again.
    /// It then waits until the output holds less than two thirds of the depth,
    /// so a short dip between two chunks moves no audio.
    pub fn owed(&self, now_us: i64, before_us: Option<i64>, contiguous: bool) -> u64 {
        let now = self.frame_micros(now_us);
        let left = self
            .horizon
            .map_or(0, |horizon| horizon.saturating_sub(now));
        // A held fraction counts as a whole frame, so the estimate never exceeds the depth.
        let held = (left.max(0) + MICROS_PER_SECOND - 1) / MICROS_PER_SECOND;
        let held = u64::try_from(held).unwrap_or(u64::MAX);
        if contiguous && u128::from(held) * 3 >= u128::from(self.depth_frames) * 2 {
            return 0;
        }
        let owed = self.depth_frames.saturating_sub(held);
        let Some(before_us) = before_us else {
            return owed;
        };
        let fit = self.frame_micros(before_us).saturating_sub(now).max(0) / MICROS_PER_SECOND;
        owed.min(u64::try_from(fit).unwrap_or(u64::MAX))
    }

    fn frame_micros(&self, time_us: i64) -> i128 {
        i128::from(time_us) * self.sample_rate
    }
}

/// Expands to the declared lead time in milliseconds as a literal, so a constant message can hold it.
macro_rules! required_lead_time_ms {
    () => {
        150
    };
}
pub(crate) use required_lead_time_ms;
/// The lead time that the player declares before any device latency.
/// The server must send each chunk this far ahead of its timestamp. Admitted, not measured.
pub const REQUIRED_LEAD_TIME_MS: u64 = required_lead_time_ms!();
/// Base player buffer before device and processing latency.
pub(crate) const MIN_BUFFER_MS: u32 = 200;

/// Returns the longest buffer, in frames, of an output that gets no write bound.
/// Such an output takes scheduled audio until its buffer is full, and a full clear leaves all of it to play on.
/// The specification requires a declared lead time of at least that hold, so the buffer holds no more than the lead.
/// The server owes a head start of the declared minimum buffer, which is longer than that lead.
pub fn unbounded_buffer_limit_frames(sample_rate: u32) -> u64 {
    u64::from(sample_rate) * REQUIRED_LEAD_TIME_MS / 1000
}

/// The scheduler refuses a reported device latency above this limit. Admitted, not measured.
pub const DEVICE_LATENCY_LIMIT_US: i64 = 1_000_000;

/// Decides whether the schedule counts the latency that the output device reports.
/// That latency lies behind the frames that the output holds. It is a device report, not a measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LatencyAdmission {
    reported_frames: Option<u64>,
    applied: bool,
    lead_time_ms: u64,
}
impl LatencyAdmission {
    /// `reported_frames` counts frames at `sample_rate`. `None` means that the device reports none.
    /// A report within the limit applies. A longer one is kept for the report and adds nothing.
    pub fn new(sample_rate: u32, reported_frames: Option<u64>) -> Self {
        let rate = u128::from(sample_rate);
        let micros = u128::from(reported_frames.unwrap_or(0)) * MICROS_PER_SECOND as u128;
        let applied = reported_frames.is_some()
            && rate > 0
            && micros <= DEVICE_LATENCY_LIMIT_US as u128 * rate;
        Self {
            reported_frames,
            applied,
            // The limit keeps an applied latency far inside `u64` milliseconds.
            lead_time_ms: if applied {
                micros.div_ceil(rate * 1_000) as u64
            } else {
                0
            },
        }
    }
    /// The latency that the device reports, applied or not.
    pub fn reported_frames(self) -> Option<u64> {
        self.reported_frames
    }
    /// Whether `delay_frames` adds the reported latency.
    pub fn applied(self) -> bool {
        self.applied
    }
    /// Returns the scheduler's delay: the frames that the output holds plus the applied latency.
    /// An unknown hold stays unknown.
    pub fn delay_frames(self, held_frames: Option<u64>) -> Option<u64> {
        let latency = self.reported_frames.filter(|_| self.applied).unwrap_or(0);
        held_frames.map(|held| held.saturating_add(latency))
    }
    /// The whole milliseconds that the applied latency adds to the lead time this player requires.
    /// The schedule writes each chunk that much earlier, so the server must send it that much earlier.
    pub fn lead_time_ms(self) -> u64 {
        self.lead_time_ms
    }
    /// Leaves space in the declared server buffer for this device and the base buffer.
    pub(crate) fn max_processing_delay_frames(self, sample_rate: u32) -> u64 {
        let available_ms = u64::from(earph_sendspin::player::MAX_MIN_BUFFER_MS - MIN_BUFFER_MS)
            .saturating_sub(self.lead_time_ms);
        available_ms * u64::from(sample_rate) / 1000
    }
}

fn mul(left: i128, right: i128) -> Result<i128, ScheduleError> {
    left.checked_mul(right).ok_or(ScheduleError::Overflow)
}
fn sub(left: i128, right: i128) -> Result<i128, ScheduleError> {
    left.checked_sub(right).ok_or(ScheduleError::Overflow)
}
fn add_wide(left: i128, right: i128) -> Result<i128, ScheduleError> {
    left.checked_add(right).ok_or(ScheduleError::Overflow)
}
fn add(left: u64, right: u64) -> Result<u64, ScheduleError> {
    left.checked_add(right).ok_or(ScheduleError::Overflow)
}
fn narrow(value: i128) -> Result<i64, ScheduleError> {
    i64::try_from(value).map_err(|_| ScheduleError::Overflow)
}
fn frames_of(value: i128) -> Result<u64, ScheduleError> {
    u64::try_from(value).map_err(|_| ScheduleError::Overflow)
}
/// Divide a nonnegative value by a positive divisor and round up.
fn ceil_div(value: i128, divisor: i128) -> Result<i128, ScheduleError> {
    let quotient = value
        .checked_div_euclid(divisor)
        .ok_or(ScheduleError::Overflow)?;
    let remainder = value
        .checked_rem_euclid(divisor)
        .ok_or(ScheduleError::Overflow)?;
    quotient
        .checked_add(i128::from(remainder != 0))
        .ok_or(ScheduleError::Overflow)
}
/// Divide by a positive divisor and round to nearest. A tie rounds away from zero.
fn round_nearest(value: i128, divisor: i128) -> Result<i128, ScheduleError> {
    let half = divisor / 2;
    let biased = if value < 0 {
        value.checked_sub(half)
    } else {
        value.checked_add(half)
    };
    // Integer division truncates toward zero, which completes the rounding for both signs.
    biased
        .and_then(|biased| biased.checked_div(divisor))
        .ok_or(ScheduleError::Overflow)
}

#[cfg(test)]
mod tests;
