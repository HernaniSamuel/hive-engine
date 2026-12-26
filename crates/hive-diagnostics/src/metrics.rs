//! The stopwatch and the per-frame statistics of ADR 0008.

use std::collections::VecDeque;
use std::time::Duration;

use web_time::Instant;

use crate::Metric;

/// How far back statistics reach: a frame is in the window while its
/// `end_frame` instant is strictly less than this before the latest one.
const WINDOW: Duration = Duration::from_secs(1);

/// The most frames kept, whatever the window says: one second at 1024 FPS.
/// Beyond that frame rate the window shrinks, which bounds the memory of every
/// metric (1024 samples) at any frame rate.
const MAX_FRAMES: usize = 1024;

/// Measures the time since it started, on every platform.
///
/// Built on `web-time`, whose `Instant` is `std::time::Instant` on desktop and
/// the browser's clock on `wasm32-unknown-unknown`, where the standard one
/// panics.
#[derive(Clone, Copy, Debug)]
pub struct Stopwatch {
    started: Instant,
}

impl Stopwatch {
    /// Starts a stopwatch now.
    pub fn start() -> Self {
        Self {
            started: Instant::now(),
        }
    }

    /// The time since [`Stopwatch::start`].
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
}

/// What a timing metric did over the window: only the frames in which it was
/// recorded count, so a metric that is absent from a frame does not count that
/// frame as zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimingStats {
    /// The sum of the frames' times divided by [`TimingStats::frames`],
    /// truncated to the nanosecond.
    pub mean: Duration,
    /// The longest time of any frame of the window.
    pub max: Duration,
    /// The time of the newest frame in which the metric was recorded.
    pub last: Duration,
    /// How many frames of the window recorded the metric.
    pub frames: u32,
}

/// What a gauge (a count, not a time) did over the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GaugeStats {
    /// The value of the newest frame in which the gauge was set.
    pub last: u64,
    /// The largest value of any frame of the window.
    pub max: u64,
}

/// The values of one metric: the one being built in the open frame, and one
/// per closed frame of the window.
#[derive(Debug)]
struct Series<T> {
    metric: Metric,
    /// What the open frame has recorded so far; moved to `samples` by
    /// `end_frame`, so a frame that recorded nothing leaves no sample.
    pending: Option<T>,
    /// `(frame number, value)`, oldest first. Grows to the window's size once
    /// and then reuses its storage, so recording does not allocate per frame.
    samples: VecDeque<(u64, T)>,
}

/// The series of one kind (timings, or gauges), sorted by metric.
///
/// A few dozen names at most, so a sorted `Vec` with binary search beats a map
/// and iterates in name order for free.
#[derive(Debug)]
struct Store<T> {
    series: Vec<Series<T>>,
}

impl<T: Copy> Store<T> {
    const fn new() -> Self {
        Self { series: Vec::new() }
    }

    /// The series of `metric`, created where it belongs when first seen.
    fn series_mut(&mut self, metric: Metric) -> &mut Series<T> {
        let index = match self.series.binary_search_by_key(&metric, |s| s.metric) {
            Ok(index) => index,
            Err(index) => {
                self.series.insert(
                    index,
                    Series {
                        metric,
                        pending: None,
                        samples: VecDeque::new(),
                    },
                );
                index
            }
        };
        &mut self.series[index]
    }

    fn series(&self, metric: Metric) -> Option<&Series<T>> {
        let index = self
            .series
            .binary_search_by_key(&metric, |s| s.metric)
            .ok()?;
        Some(&self.series[index])
    }

    /// Moves what the open frame recorded into its series as frame `frame`.
    fn close_frame(&mut self, frame: u64) {
        for series in &mut self.series {
            if let Some(value) = series.pending.take() {
                series.samples.push_back((frame, value));
            }
        }
    }

    /// What frame `frame` recorded, in name order. Only meaningful for the
    /// newest closed frame: an older one is not the last sample of a series
    /// recorded since.
    fn newest(&self, frame: u64) -> impl Iterator<Item = (Metric, T)> + '_ {
        self.series.iter().filter_map(move |series| {
            let &(sampled, value) = series.samples.back()?;
            (sampled == frame).then_some((series.metric, value))
        })
    }

    /// Forgets the samples of frames older than `oldest`.
    fn drop_before(&mut self, oldest: u64) {
        for series in &mut self.series {
            while series
                .samples
                .front()
                .is_some_and(|&(frame, _)| frame < oldest)
            {
                series.samples.pop_front();
            }
        }
    }
}

/// The metrics of a running program: one value per name per frame, and the
/// statistics of the last second.
///
/// A system's time is recorded with [`Metrics::record`], a count with
/// [`Metrics::gauge`], and the frame is closed with [`Metrics::end_frame`].
/// There is no global recorder: whoever records receives a `&mut Metrics`
/// (ADR 0008). The statistics reach the frames closed in the last second
/// (strictly: a frame closed exactly one second before the newest is out) and
/// at most the newest 1024 of them.
///
/// ```
/// use std::time::Duration;
/// use hive_diagnostics::{Instant, Metric, Metrics};
///
/// const WORK: Metric = Metric::new("work");
/// let mut metrics = Metrics::new();
/// let start = Instant::now();
/// metrics.record(WORK, Duration::from_millis(2));
/// metrics.record(WORK, Duration::from_millis(1)); // the same frame: summed
/// metrics.end_frame(start);
/// assert_eq!(metrics.timing(WORK).unwrap().mean, Duration::from_millis(3));
/// ```
#[derive(Debug)]
pub struct Metrics {
    /// `(frame number, instant it ended)` of the frames in the window, oldest
    /// first. Never empty after the first `end_frame`.
    frames: VecDeque<(u64, Instant)>,
    /// The number of the open frame: how many frames have ended.
    open_frame: u64,
    timings: Store<Duration>,
    gauges: Store<u64>,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

impl Metrics {
    /// An empty set: no frames, no metrics.
    pub const fn new() -> Self {
        Self {
            frames: VecDeque::new(),
            open_frame: 0,
            timings: Store::new(),
            gauges: Store::new(),
        }
    }

    /// Adds `time` to the metric's value in the open frame: recording a metric
    /// twice in a frame counts the sum.
    pub fn record(&mut self, metric: Metric, time: Duration) {
        let pending = &mut self.timings.series_mut(metric).pending;
        *pending = Some(pending.map_or(time, |sum| sum.saturating_add(time)));
    }

    /// Sets the gauge's value in the open frame: the last value set wins.
    pub fn gauge(&mut self, metric: Metric, value: u64) {
        self.gauges.series_mut(metric).pending = Some(value);
    }

    /// Closes the open frame, which ended at `now`, and drops the frames that
    /// left the window: the ones `now` is a second or more after, and the
    /// oldest beyond the newest 1024.
    ///
    /// `now` should not go back between calls; if it does, nothing is dropped
    /// because of it.
    pub fn end_frame(&mut self, now: Instant) {
        let frame = self.open_frame;
        self.open_frame += 1;
        self.timings.close_frame(frame);
        self.gauges.close_frame(frame);
        self.frames.push_back((frame, now));

        // The instants only grow, so only the front can have left the window.
        while let Some(&(_, ended)) = self.frames.front() {
            if self.frames.len() > MAX_FRAMES || now.saturating_duration_since(ended) >= WINDOW {
                self.frames.pop_front();
            } else {
                break;
            }
        }
        // The frame just closed is always in the window, so `front` exists.
        if let Some(&(oldest, _)) = self.frames.front() {
            self.timings.drop_before(oldest);
            self.gauges.drop_before(oldest);
        }
    }

    /// How many closed frames are in the window.
    pub fn frames(&self) -> usize {
        self.frames.len()
    }

    /// The statistics of one timing metric, or `None` if no frame of the
    /// window recorded it.
    pub fn timing(&self, metric: Metric) -> Option<TimingStats> {
        timing_stats(self.timings.series(metric)?)
    }

    /// The statistics of every timing metric that has a frame in the window,
    /// in name order.
    pub fn timings(&self) -> impl Iterator<Item = (Metric, TimingStats)> + '_ {
        self.timings
            .series
            .iter()
            .filter_map(|series| Some((series.metric, timing_stats(series)?)))
    }

    /// The time of every timing metric recorded in the newest closed frame, in
    /// name order: what that one frame spent, where [`TimingStats::last`] may
    /// be of an older one.
    pub fn last_frame(&self) -> impl Iterator<Item = (Metric, Duration)> + '_ {
        // Before the first `end_frame` there are no samples to match.
        self.timings.newest(self.open_frame.saturating_sub(1))
    }

    /// The value of every gauge set in the newest closed frame, in name order:
    /// as [`Metrics::last_frame`] does the timings, where [`GaugeStats::last`]
    /// may be of an older frame.
    pub fn last_frame_gauges(&self) -> impl Iterator<Item = (Metric, u64)> + '_ {
        self.gauges.newest(self.open_frame.saturating_sub(1))
    }

    /// The statistics of every gauge that has a frame in the window, in name
    /// order.
    pub fn gauges(&self) -> impl Iterator<Item = (Metric, GaugeStats)> + '_ {
        self.gauges
            .series
            .iter()
            .filter_map(|series| Some((series.metric, gauge_stats(series)?)))
    }
}

fn timing_stats(series: &Series<Duration>) -> Option<TimingStats> {
    let last = series.samples.back()?.1;
    let mut sum = Duration::ZERO;
    let mut max = Duration::ZERO;
    for &(_, time) in &series.samples {
        sum = sum.saturating_add(time);
        max = max.max(time);
    }
    // At most 1024 samples (`MAX_FRAMES`), so the count fits a `u32`.
    let frames = series.samples.len() as u32;
    Some(TimingStats {
        mean: sum / frames,
        max,
        last,
        frames,
    })
}

fn gauge_stats(series: &Series<u64>) -> Option<GaugeStats> {
    let last = series.samples.back()?.1;
    let max = series.samples.iter().map(|&(_, value)| value).max()?;
    Some(GaugeStats { last, max })
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Metric = Metric::new("a");
    const B: Metric = Metric::new("b");
    const TICKS: Metric = Metric::new("ticks");

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Records `time` of `metric` and closes a frame `at` after `base`.
    fn frame(metrics: &mut Metrics, base: Instant, at: Duration, time: Duration) {
        metrics.record(A, time);
        metrics.end_frame(base + at);
    }

    #[test]
    fn the_last_frame_has_only_what_was_recorded_in_it() {
        let base = Instant::now();
        let mut metrics = Metrics::new();
        assert_eq!(metrics.last_frame().count(), 0);
        metrics.record(A, ms(1));
        metrics.record(B, ms(2));
        metrics.end_frame(base);
        assert!(metrics.last_frame().eq([(A, ms(1)), (B, ms(2))]));
        metrics.record(B, ms(3));
        metrics.end_frame(base + ms(10));
        // The open frame does not count.
        metrics.record(B, ms(4));
        assert!(metrics.last_frame().eq([(B, ms(3))]));
        metrics.end_frame(base + ms(20));
        metrics.end_frame(base + ms(30));
        assert_eq!(metrics.last_frame().count(), 0);
    }

    #[test]
    fn the_last_frames_gauges_leave_out_those_not_set_in_it() {
        let base = Instant::now();
        let mut metrics = Metrics::new();
        assert_eq!(metrics.last_frame_gauges().count(), 0);
        metrics.gauge(B, 2);
        metrics.gauge(A, 1);
        metrics.end_frame(base);
        assert!(metrics.last_frame_gauges().eq([(A, 1), (B, 2)]));
        metrics.gauge(B, 3);
        metrics.end_frame(base + ms(10));
        // The open frame does not count.
        metrics.gauge(B, 4);
        assert!(metrics.last_frame_gauges().eq([(B, 3)]));
        metrics.end_frame(base + ms(20));
        metrics.end_frame(base + ms(30));
        assert_eq!(metrics.last_frame_gauges().count(), 0);
    }

    #[test]
    fn mean_max_last_and_frames_are_exact() {
        let base = Instant::now();
        let mut metrics = Metrics::new();
        for (i, time) in [ms(10), ms(40), ms(20)].into_iter().enumerate() {
            frame(&mut metrics, base, ms(i as u64 * 100), time);
        }
        assert_eq!(
            metrics.timing(A),
            Some(TimingStats {
                mean: Duration::from_nanos(70_000_000 / 3),
                max: ms(40),
                last: ms(20),
                frames: 3,
            })
        );
    }

    #[test]
    fn mean_truncates_to_the_nanosecond() {
        let base = Instant::now();
        let mut metrics = Metrics::new();
        for (i, nanos) in [1, 1, 2].into_iter().enumerate() {
            frame(
                &mut metrics,
                base,
                ms(i as u64),
                Duration::from_nanos(nanos),
            );
        }
        // 4 ns over 3 frames.
        assert_eq!(metrics.timing(A).unwrap().mean, Duration::from_nanos(1));
    }

    #[test]
    fn recorded_twice_in_a_frame_counts_the_sum() {
        let base = Instant::now();
        let mut metrics = Metrics::new();
        metrics.record(A, ms(2));
        metrics.record(A, ms(3));
        metrics.end_frame(base);
        metrics.record(A, ms(1));
        metrics.end_frame(base + ms(10));
        let stats = metrics.timing(A).unwrap();
        assert_eq!(stats.frames, 2);
        assert_eq!(stats.max, ms(5));
        assert_eq!(stats.mean, ms(3));
        assert_eq!(stats.last, ms(1));
    }

    #[test]
    fn a_frame_without_the_metric_does_not_count_as_zero() {
        let base = Instant::now();
        let mut metrics = Metrics::new();
        frame(&mut metrics, base, ms(0), ms(4));
        metrics.end_frame(base + ms(10)); // records nothing
        frame(&mut metrics, base, ms(20), ms(8));
        metrics.end_frame(base + ms(30)); // records nothing
        assert_eq!(metrics.frames(), 4);
        let stats = metrics.timing(A).unwrap();
        assert_eq!(stats.frames, 2);
        assert_eq!(stats.mean, ms(6));
    }

    #[test]
    fn frames_a_second_old_or_more_leave_the_window() {
        let base = Instant::now();
        let mut metrics = Metrics::new();
        frame(&mut metrics, base, ms(0), ms(100));
        frame(&mut metrics, base, ms(400), ms(10));
        frame(&mut metrics, base, ms(900), ms(20));
        // 999 ms after the first: it is still in.
        frame(&mut metrics, base, ms(999), ms(30));
        assert_eq!(metrics.timing(A).unwrap().frames, 4);
        assert_eq!(metrics.timing(A).unwrap().max, ms(100));
        // Exactly one second after the first: strictly less is required.
        frame(&mut metrics, base, ms(1000), ms(40));
        let stats = metrics.timing(A).unwrap();
        assert_eq!(stats.frames, 4);
        assert_eq!(stats.max, ms(40));
        assert_eq!(metrics.frames(), 4);
        // A long pause leaves only the newest frame.
        frame(&mut metrics, base, ms(5000), ms(1));
        assert_eq!(metrics.timing(A).unwrap().frames, 1);
        assert_eq!(metrics.frames(), 1);
    }

    #[test]
    fn only_the_newest_1024_frames_are_kept() {
        let base = Instant::now();
        let mut metrics = Metrics::new();
        // 1100 frames 100 us apart: all within 110 ms, so only the cap acts.
        for i in 0..1100u64 {
            frame(
                &mut metrics,
                base,
                Duration::from_micros(i * 100),
                Duration::from_micros(i),
            );
        }
        assert_eq!(metrics.frames(), 1024);
        let stats = metrics.timing(A).unwrap();
        assert_eq!(stats.frames, 1024);
        // Frames 76..1100 remain: the oldest is 76 us, the newest 1099 us.
        assert_eq!(stats.last, Duration::from_micros(1099));
        let sum: u64 = (76..1100).sum();
        assert_eq!(stats.mean, Duration::from_micros(sum) / 1024);
    }

    #[test]
    fn a_metric_that_left_the_window_disappears() {
        let base = Instant::now();
        let mut metrics = Metrics::new();
        metrics.record(B, ms(1));
        metrics.gauge(TICKS, 3);
        metrics.end_frame(base);
        metrics.end_frame(base + ms(1500));
        assert_eq!(metrics.timing(B), None);
        assert_eq!(metrics.timings().count(), 0);
        assert_eq!(metrics.gauges().count(), 0);
    }

    #[test]
    fn iterates_in_name_order_whatever_the_order_of_first_use() {
        let base = Instant::now();
        let mut metrics = Metrics::new();
        let names = ["sim", "frame.work", "render", "frame", "present"];
        for name in names {
            metrics.record(Metric::new(name), ms(1));
        }
        metrics.end_frame(base);
        let seen: Vec<_> = metrics.timings().map(|(m, _)| m.name()).collect();
        assert_eq!(seen, ["frame", "frame.work", "present", "render", "sim"]);
    }

    #[test]
    fn gauges_keep_the_last_value_of_a_frame_and_the_max_of_the_window() {
        let base = Instant::now();
        let mut metrics = Metrics::new();
        metrics.gauge(TICKS, 5);
        metrics.gauge(TICKS, 2); // the last one set wins
        metrics.end_frame(base);
        metrics.gauge(TICKS, 4);
        metrics.end_frame(base + ms(10));
        metrics.gauge(TICKS, 1);
        metrics.end_frame(base + ms(20));
        let (metric, stats) = metrics.gauges().next().unwrap();
        assert_eq!(metric, TICKS);
        assert_eq!(stats, GaugeStats { last: 1, max: 4 });
    }

    #[test]
    fn gauges_and_timings_do_not_share_names() {
        let base = Instant::now();
        let mut metrics = Metrics::new();
        metrics.record(A, ms(1));
        metrics.gauge(A, 9);
        metrics.end_frame(base);
        assert_eq!(metrics.timing(A).unwrap().last, ms(1));
        assert_eq!(metrics.gauges().next().unwrap().1.last, 9);
    }

    #[test]
    fn an_empty_set_has_no_statistics() {
        let metrics = Metrics::new();
        assert_eq!(metrics.frames(), 0);
        assert_eq!(metrics.timing(A), None);
        assert_eq!(metrics.timings().count(), 0);
    }

    #[test]
    fn an_instant_that_goes_back_drops_nothing() {
        let base = Instant::now();
        let mut metrics = Metrics::new();
        frame(&mut metrics, base, ms(1500), ms(1));
        // Back by a second and a half, more than the window: nothing leaves.
        frame(&mut metrics, base, ms(0), ms(3));
        assert_eq!(metrics.frames(), 2);
        let stats = metrics.timing(A).unwrap();
        assert_eq!((stats.frames, stats.max), (2, ms(3)));
        // Time going forward again drops what is a second or more behind.
        frame(&mut metrics, base, ms(2600), ms(2));
        assert_eq!(metrics.frames(), 1);
        assert_eq!(metrics.timing(A).unwrap().max, ms(2));
    }

    #[test]
    fn a_stopwatch_advances_across_a_sleep() {
        let stopwatch = Stopwatch::start();
        let before = stopwatch.elapsed();
        std::thread::sleep(ms(5));
        let after = stopwatch.elapsed();
        // `sleep` waits at least 5 ms by the scheduler's clock, which on
        // Windows ticks apart from the one `Instant` reads; a millisecond of
        // slack keeps the test about the stopwatch, not about the two clocks.
        assert!(after >= before + ms(4), "{before:?} then {after:?}");
    }
}
