// ABOUTME: Measures the playback worker's own load: late periods and its thread CPU time.
// ABOUTME: Reads clocks only, so the write path neither allocates nor blocks for it.
use crate::output::Counters;
use earph_core::{
    diagnostics::{Metric, MetricScope, UnavailableReason},
    session::PlaybackLoad,
};
use std::time::{Duration, Instant};

/// The shortest wall time that one CPU load window covers while playback runs.
const WINDOW: Duration = Duration::from_secs(1);

pub(super) struct LoadMeter {
    deadline_misses: u64,
    /// Processing time spent since the last complete period.
    spent: Duration,
    /// Duration of the source audio taken in since the last complete period.
    taken: Duration,
    window_wall: Instant,
    window_cpu: Option<Duration>,
    cpu_load: Option<f64>,
}
impl LoadMeter {
    /// Starts the first CPU window. Call it on the thread that runs the playback.
    pub fn start() -> Self {
        Self::starting(Instant::now(), thread_cpu())
    }
    fn starting(wall: Instant, cpu: Option<Duration>) -> Self {
        Self {
            deadline_misses: 0,
            spent: Duration::ZERO,
            taken: Duration::ZERO,
            window_wall: wall,
            window_cpu: cpu,
            cpu_load: None,
        }
    }
    /// Adds processing time to the period in progress.
    pub fn spent(&mut self, elapsed: Duration) {
        self.spent = self.spent.saturating_add(elapsed);
    }
    /// Adds source audio that the processing took in for a later period.
    /// A stage with latency takes in more audio than one period before it completes one.
    pub fn took(&mut self, frames: u64, rate_hz: u32) {
        self.taken = self.taken.saturating_add(duration(frames, rate_hz));
    }
    /// Completes a period of `frames` at `rate_hz`.
    /// It missed its deadline when its processing took longer than the audio it handled:
    /// the period itself, or the source audio taken in for it when that lasts longer.
    pub fn produced(&mut self, frames: u64, rate_hz: u32) {
        if self.spent > duration(frames, rate_hz).max(self.taken) {
            self.deadline_misses = self.deadline_misses.saturating_add(1);
        }
        self.spent = Duration::ZERO;
        self.taken = Duration::ZERO;
    }
    /// Closes the CPU window once it covers `WINDOW`. Until then it reads the monotonic clock only.
    pub fn tick(&mut self) {
        self.tick_at(Instant::now(), thread_cpu);
    }
    fn tick_at(&mut self, now: Instant, cpu: impl FnOnce() -> Option<Duration>) {
        if now.saturating_duration_since(self.window_wall) >= WINDOW {
            self.close_at(now, cpu());
        }
    }
    /// Closes the CPU window now. Call it when a playback step ends the stream, off the write path.
    pub fn close(&mut self) {
        self.close_at(Instant::now(), thread_cpu());
    }
    fn close_at(&mut self, wall: Instant, cpu: Option<Duration>) {
        let elapsed = wall.saturating_duration_since(self.window_wall);
        if let (Some(began), Some(ended)) = (self.window_cpu, cpu)
            && !elapsed.is_zero()
        {
            self.cpu_load = Some(ended.saturating_sub(began).as_secs_f64() / elapsed.as_secs_f64());
        }
        self.window_wall = wall;
        self.window_cpu = cpu;
    }
    /// Reports the load beside the output's own facts.
    /// `underruns` is `None` for a backend that fails no call on an underrun.
    pub fn report(&self, underruns: Option<u64>, counters: &Counters) -> PlaybackLoad {
        if !cfg!(any(target_os = "linux", target_os = "macos")) {
            return PlaybackLoad::unsupported();
        }
        let scope = MetricScope::LastPlaybackObservation;
        // Core Audio reports delivery or acquisition, without a consumed-frame count.
        let queue_depth_frames = if cfg!(target_os = "macos") {
            Metric::unavailable(UnavailableReason::Unsupported)
        } else {
            Metric::observed(
                counters
                    .consumed
                    .map(|consumed| counters.submitted.saturating_sub(consumed)),
                scope,
            )
        };
        PlaybackLoad {
            underruns: underruns.map_or(
                Metric::unavailable(UnavailableReason::Unsupported),
                |count| Metric::observed(Some(count), scope),
            ),
            deadline_misses: Metric::observed(Some(self.deadline_misses), scope),
            cpu_load: Metric::observed(self.cpu_load, scope),
            queue_depth_frames,
        }
    }
}

/// How long `frames` last at `rate_hz`, rounded down to a nanosecond.
fn duration(frames: u64, rate_hz: u32) -> Duration {
    let nanoseconds = u128::from(frames) * 1_000_000_000 / u128::from(rate_hz.max(1));
    Duration::from_nanos(u64::try_from(nanoseconds).unwrap_or(u64::MAX))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn thread_cpu() -> Option<Duration> {
    let time = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
    Some(Duration::new(
        u64::try_from(time.tv_sec).ok()?,
        u32::try_from(time.tv_nsec).ok()?,
    ))
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn thread_cpu() -> Option<Duration> {
    None
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    const SCOPE: MetricScope = MetricScope::LastPlaybackObservation;
    fn counters(submitted: u64, consumed: Option<u64>) -> Counters {
        Counters {
            submitted,
            consumed,
            restart_cursor: consumed,
            delay: consumed.map(|consumed| submitted - consumed),
            basis: "unit load contract",
            starved: None,
        }
    }
    fn meter() -> (LoadMeter, Instant) {
        let start = Instant::now();
        (LoadMeter::starting(start, Some(Duration::ZERO)), start)
    }

    #[test]
    fn a_period_misses_its_deadline_only_when_processing_outlasts_it() {
        let (mut meter, _) = meter();
        let misses =
            |meter: &LoadMeter| meter.report(Some(0), &counters(0, Some(0))).deadline_misses;
        assert_eq!(misses(&meter), Metric::observed(Some(0), SCOPE));
        // 48 frames at 48 kHz last exactly one millisecond.
        meter.spent(Duration::from_millis(1));
        meter.produced(48, 48000);
        assert_eq!(misses(&meter).value, Some(0));
        meter.spent(Duration::from_nanos(1_000_001));
        meter.produced(48, 48000);
        assert_eq!(misses(&meter).value, Some(1));
        // Several calls build one period, and a finished period carries no time over.
        meter.spent(Duration::from_micros(600));
        meter.spent(Duration::from_micros(600));
        meter.produced(48, 48000);
        assert_eq!(misses(&meter).value, Some(2));
        meter.spent(Duration::from_micros(600));
        meter.produced(48, 48000);
        assert_eq!(misses(&meter).value, Some(2));
        // A stage with latency takes in three periods of source audio before it completes one.
        for _ in 0..3 {
            meter.spent(Duration::from_micros(900));
            meter.took(441, 44100);
        }
        meter.produced(48, 48000);
        assert_eq!(misses(&meter).value, Some(2));
        // The audio taken in for one period buys no time for the next.
        meter.spent(Duration::from_micros(1100));
        meter.produced(48, 48000);
        assert_eq!(misses(&meter).value, Some(3));
    }

    #[test]
    fn cpu_load_is_thread_time_over_wall_time_across_a_closed_window() {
        let (mut meter, start) = meter();
        let load = |meter: &LoadMeter| meter.report(Some(0), &counters(0, Some(0))).cpu_load;
        assert_eq!(load(&meter), Metric::observed(None, SCOPE));
        // Inside the window the write path never reads the thread clock.
        meter.tick_at(start + Duration::from_millis(999), || {
            panic!("thread clock read on the write path")
        });
        assert_eq!(load(&meter).value, None);
        meter.tick_at(start + Duration::from_secs(2), || {
            Some(Duration::from_millis(500))
        });
        assert_eq!(load(&meter).value, Some(0.25));
        // The next window starts where the last one closed.
        meter.close_at(
            start + Duration::from_secs(3),
            Some(Duration::from_millis(1500)),
        );
        assert_eq!(load(&meter).value, Some(1.0));
        // An empty window keeps the last load.
        meter.close_at(
            start + Duration::from_secs(3),
            Some(Duration::from_millis(1500)),
        );
        assert_eq!(load(&meter).value, Some(1.0));
    }

    #[test]
    fn the_report_takes_underruns_and_queue_depth_from_the_output() {
        let (meter, _) = meter();
        let report = meter.report(Some(3), &counters(480, Some(416)));
        assert_eq!(report.underruns, Metric::observed(Some(3), SCOPE));
        assert_eq!(report.queue_depth_frames, Metric::observed(Some(64), SCOPE));
        // A backend that fails no call on an underrun has no count.
        let report = meter.report(None, &counters(480, None));
        assert_eq!(
            report.underruns,
            Metric::unavailable(UnavailableReason::Unsupported)
        );
        // A failed output reports no consumed frames, so no depth is observed.
        assert_eq!(report.queue_depth_frames, Metric::observed(None, SCOPE));
    }

    #[test]
    fn the_real_thread_clock_measures_this_thread() {
        let mut meter = LoadMeter::start();
        let begin = Instant::now();
        let mut work = 0_u64;
        while begin.elapsed() < Duration::from_millis(20) {
            work = std::hint::black_box(work.wrapping_add(1));
        }
        meter.close();
        let load = meter
            .report(Some(0), &counters(0, Some(0)))
            .cpu_load
            .value
            .unwrap();
        assert!(load > 0.0 && load.is_finite(), "{load}");
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn mac_pcm_periods_report_worker_load_without_claiming_device_consumption() {
    let mut meter = LoadMeter::start();
    let counters = Counters {
        submitted: 128,
        consumed: None,
        restart_cursor: Some(64),
        delay: None,
        basis: "core_audio_ioproc_delivery_not_audible_position",
        starved: None,
    };
    let scope = MetricScope::LastPlaybackObservation;
    let first = meter.report(None, &counters);
    assert_eq!(first.deadline_misses, Metric::observed(Some(0), scope));
    assert_eq!(first.cpu_load, Metric::observed(None, scope));

    meter.spent(Duration::from_millis(2));
    meter.produced(48, 48_000);
    meter.close();
    let last = meter.report(None, &counters);
    assert_eq!(last.deadline_misses, Metric::observed(Some(1), scope));
    assert!(
        last.cpu_load
            .value
            .is_some_and(|v| v.is_finite() && v >= 0.0)
    );
    assert_eq!(
        last.underruns,
        Metric::unavailable(UnavailableReason::Unsupported)
    );
    assert_eq!(
        last.queue_depth_frames,
        Metric::unavailable(UnavailableReason::Unsupported)
    );
}
