//! The once-a-second line of the log: ticks, frames and the worst frame.
//!
//! At level `debug`, so off unless asked for (`RUST_LOG=hive=debug`): the write
//! to stderr happens inside a frame, and now and then took 16.5 ms of one of
//! `--benchmark` on Windows (issue #28).

use std::time::Duration;

use hive_platform::time::Instant;

/// How often a [`Report`] is made.
const INTERVAL: Duration = Duration::from_secs(1);

/// What happened in one interval.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Report {
    /// The length of the interval, in seconds.
    pub(crate) seconds: f64,
    /// Ticks run in it.
    pub(crate) ticks: u32,
    /// Frames run in it.
    pub(crate) frames: u32,
    /// The most ticks a single frame ran; the clock's clamp bounds it.
    pub(crate) max_ticks_in_frame: u32,
}

/// Counts ticks and frames and hands out a [`Report`] once per interval.
#[derive(Debug)]
pub(crate) struct FrameStats {
    since: Instant,
    ticks: u32,
    frames: u32,
    max_ticks_in_frame: u32,
}

impl FrameStats {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            since: now,
            ticks: 0,
            frames: 0,
            max_ticks_in_frame: 0,
        }
    }

    /// Counts a frame that ran `ticks` ticks, at time `now`. Returns the
    /// report and starts a new interval when a second has passed.
    pub(crate) fn record(&mut self, now: Instant, ticks: u32) -> Option<Report> {
        self.ticks += ticks;
        self.frames += 1;
        self.max_ticks_in_frame = self.max_ticks_in_frame.max(ticks);
        let elapsed = now.saturating_duration_since(self.since);
        if elapsed < INTERVAL {
            return None;
        }
        let report = Report {
            seconds: elapsed.as_secs_f64(),
            ticks: self.ticks,
            frames: self.frames,
            max_ticks_in_frame: self.max_ticks_in_frame,
        };
        *self = Self::new(now);
        Some(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_once_a_second_and_starts_again() {
        let start = Instant::now();
        let mut stats = FrameStats::new(start);
        assert_eq!(stats.record(start + Duration::from_millis(400), 1), None);
        assert_eq!(stats.record(start + Duration::from_millis(900), 3), None);
        let report = stats
            .record(start + Duration::from_secs(1), 0)
            .expect("a second has passed");
        assert_eq!(report.ticks, 4);
        assert_eq!(report.frames, 3);
        assert_eq!(report.max_ticks_in_frame, 3);
        assert!((report.seconds - 1.0).abs() < 1e-9);

        // The next interval counts from zero.
        assert_eq!(stats.record(start + Duration::from_millis(1500), 2), None);
        let report = stats
            .record(start + Duration::from_secs(2), 1)
            .expect("another second has passed");
        assert_eq!((report.ticks, report.frames), (3, 2));
        assert_eq!(report.max_ticks_in_frame, 2);
    }

    #[test]
    fn a_long_gap_is_one_report_with_its_real_length() {
        let start = Instant::now();
        let mut stats = FrameStats::new(start);
        let report = stats
            .record(start + Duration::from_secs(30), 1)
            .expect("past the interval");
        assert!((report.seconds - 30.0).abs() < 1e-9);
        assert_eq!(report.frames, 1);
    }
}
