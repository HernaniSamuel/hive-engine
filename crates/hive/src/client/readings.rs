//! What the panel reads of the metrics: a row per metric, which stays where it
//! is once there, with numbers that change a few times a second.
//!
//! [`Metrics`] forgets a metric once its last frame leaves the window (the
//! last second, or the last 1024 frames) and gives new
//! numbers every frame, so a table drawn straight from it moves and cannot be
//! read. [`Readings`] keeps the rows: the engine's from the start ([`KNOWN`]),
//! any other from the first time it is seen, each in the place its name gives
//! it.

use std::time::Duration;

use hive_audio::{AUDIO, AUDIO_MIX, AUDIO_VOICE, AUDIO_VOICES};
use hive_diagnostics::{Instant, Metric, Metrics};
use hive_mesh::{MESH, MESH_CHUNKS};
use hive_platform::IS_WEB;
use hive_render::{
    GPU_SCENE, GPU_UI, RENDER_ACQUIRE, RENDER_CHUNK_UPLOADS, RENDER_CHUNKS, RENDER_CHUNKS_CULLED,
    RENDER_CHUNKS_KIB, RENDER_SCENE, RENDER_SUBMIT, RENDER_TRIANGLES, RENDER_UI,
};

use super::panel::{
    CHUNKS, CHUNKS_WAITING, FRAME, FRAME_WORK, JOBS, JOBS_IN_FLIGHT, JOBS_MESSAGES, JOBS_THREADS,
    MEMORY_BLOCKS_KIB, MEMORY_MESHES_KIB, MESH_EDITS, MESH_SWAP, PRESENT, RENDER, SAVE, SIM,
    SIM_TICKS, UI, WORLDGEN, WORLDGEN_CHUNKS,
};

/// How long the numbers stay before they are read again: 4 times a second,
/// slow enough to read one (the M18b plan).
pub(super) const REFRESH: Duration = Duration::from_millis(250);

/// The group whose rows come before all others: the frame is what the rest is
/// measured against.
const FIRST_GROUP: &str = "frame";

/// Whether a metric is a time or a count: [`Metrics`] keeps the two apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Timing,
    Gauge,
}

/// Every metric the engine's crates declare, so that the first save, edit or
/// sound adds no row. A metric missing here still gets one when it is first
/// recorded, but moves the rows under it.
pub(super) const KNOWN: &[(Metric, Kind)] = &[
    (FRAME, Kind::Timing),
    (FRAME_WORK, Kind::Timing),
    (AUDIO, Kind::Timing),
    (AUDIO_MIX, Kind::Timing),
    (AUDIO_VOICE, Kind::Gauge),
    (AUDIO_VOICES, Kind::Gauge),
    (CHUNKS, Kind::Timing),
    (CHUNKS_WAITING, Kind::Gauge),
    (GPU_SCENE, Kind::Timing),
    (GPU_UI, Kind::Timing),
    (JOBS, Kind::Timing),
    (JOBS_IN_FLIGHT, Kind::Gauge),
    (JOBS_MESSAGES, Kind::Timing),
    (JOBS_THREADS, Kind::Gauge),
    (MEMORY_BLOCKS_KIB, Kind::Gauge),
    (MEMORY_MESHES_KIB, Kind::Gauge),
    (MESH, Kind::Timing),
    (MESH_CHUNKS, Kind::Gauge),
    (MESH_EDITS, Kind::Timing),
    (MESH_SWAP, Kind::Timing),
    (PRESENT, Kind::Timing),
    (RENDER, Kind::Timing),
    (RENDER_ACQUIRE, Kind::Timing),
    (RENDER_CHUNK_UPLOADS, Kind::Gauge),
    (RENDER_CHUNKS, Kind::Gauge),
    (RENDER_CHUNKS_CULLED, Kind::Gauge),
    (RENDER_CHUNKS_KIB, Kind::Gauge),
    (RENDER_SCENE, Kind::Timing),
    (RENDER_SUBMIT, Kind::Timing),
    (RENDER_TRIANGLES, Kind::Gauge),
    (RENDER_UI, Kind::Timing),
    (SAVE, Kind::Timing),
    (SIM, Kind::Timing),
    (SIM_TICKS, Kind::Gauge),
    (UI, Kind::Timing),
    (WORLDGEN, Kind::Timing),
    (WORLDGEN_CHUNKS, Kind::Gauge),
];

/// The numbers of one row, as last read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Numbers {
    Timing { mean: Duration, max: Duration },
    Gauge { last: u64, max: u64 },
}

/// One metric's place in the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) metric: Metric,
    pub(super) kind: Kind,
    /// The numbers of the window of [`Metrics`] (the last second, or the last
    /// 1024 frames) as of the last read that found the metric in it; `None`
    /// if none did.
    pub(super) shown: Option<Numbers>,
    /// No frame of that window recorded it, as of the last read.
    pub(super) idle: bool,
}

impl Row {
    fn new(metric: Metric, kind: Kind) -> Self {
        Self {
            metric,
            kind,
            shown: None,
            idle: true,
        }
    }

    /// The first segment of the metric's name, which is its group.
    pub(super) fn group(&self) -> &'static str {
        group_of(self.metric)
    }
}

fn group_of(metric: Metric) -> &'static str {
    let name = metric.name();
    name.split_once('.').map_or(name, |(group, _)| group)
}

/// Where a row stands: [`FIRST_GROUP`] first, then by name. A dot sorts before
/// every other character of a name, so a group's rows stay together, its own
/// metric before its parts.
fn place(metric: Metric, kind: Kind) -> (bool, &'static str, Kind) {
    (group_of(metric) != FIRST_GROUP, metric.name(), kind)
}

/// The rows of the metrics and their numbers.
#[derive(Debug)]
pub(super) struct Readings {
    /// In the order of [`place`]; a row, once there, stays.
    rows: Vec<Row>,
    /// When [`take`](Self::take) last read the numbers.
    read: Option<Instant>,
}

impl Default for Readings {
    fn default() -> Self {
        Self::new()
    }
}

impl Readings {
    /// A row, with no numbers yet, for every metric of [`KNOWN`] that this
    /// platform can record: `jobs.messages` is recorded on the web alone.
    pub(super) fn new() -> Self {
        let mut readings = Self {
            rows: Vec::with_capacity(KNOWN.len()),
            read: None,
        };
        for &(metric, kind) in KNOWN {
            if IS_WEB || metric != JOBS_MESSAGES {
                readings.row_mut(metric, kind);
            }
        }
        readings
    }

    /// No rows at all, so that a test of something else on the panel is not
    /// pushed off its screen by the engine's.
    #[cfg(test)]
    pub(super) fn empty() -> Self {
        Self {
            rows: Vec::new(),
            read: None,
        }
    }

    /// The frame that ended at `now` was closed in `metrics`: reads the
    /// numbers, unless they were read less than [`REFRESH`] before.
    pub(super) fn take(&mut self, now: Instant, metrics: &Metrics) {
        if self
            .read
            .is_none_or(|read| now.saturating_duration_since(read) >= REFRESH)
        {
            self.read = Some(now);
            self.refresh(metrics);
        }
    }

    /// Reads the numbers of `metrics` at once, adding a row for a metric that
    /// has none.
    pub(super) fn refresh(&mut self, metrics: &Metrics) {
        for row in &mut self.rows {
            row.idle = true;
        }
        for (metric, stats) in metrics.timings() {
            self.show(
                metric,
                Kind::Timing,
                Numbers::Timing {
                    mean: stats.mean,
                    max: stats.max,
                },
            );
        }
        for (metric, stats) in metrics.gauges() {
            self.show(
                metric,
                Kind::Gauge,
                Numbers::Gauge {
                    last: stats.last,
                    max: stats.max,
                },
            );
        }
    }

    /// The rows, in the order they are drawn.
    pub(super) fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The row of `metric`, if it has one.
    pub(super) fn row(&self, metric: Metric, kind: Kind) -> Option<&Row> {
        let index = self.find(metric, kind).ok()?;
        self.rows.get(index)
    }

    fn find(&self, metric: Metric, kind: Kind) -> Result<usize, usize> {
        let wanted = place(metric, kind);
        self.rows
            .binary_search_by_key(&wanted, |row| place(row.metric, row.kind))
    }

    /// The row of `metric`, put in its place if it has none.
    fn row_mut(&mut self, metric: Metric, kind: Kind) -> &mut Row {
        let index = self.find(metric, kind).unwrap_or_else(|index| {
            self.rows.insert(index, Row::new(metric, kind));
            index
        });
        &mut self.rows[index]
    }

    fn show(&mut self, metric: Metric, kind: Kind, numbers: Numbers) {
        let row = self.row_mut(metric, kind);
        row.shown = Some(numbers);
        row.idle = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Records `record` in a frame of `metrics` that ends at `now`.
    fn frame(metrics: &mut Metrics, now: Instant, record: &[(Metric, u64)]) {
        for &(metric, time) in record {
            metrics.record(metric, ms(time));
        }
        metrics.end_frame(now);
    }

    fn row(readings: &Readings, metric: Metric) -> Row {
        *readings.row(metric, Kind::Timing).expect("has a row")
    }

    fn names(readings: &Readings) -> Vec<&'static str> {
        readings
            .rows()
            .iter()
            .map(|row| row.metric.name())
            .collect()
    }

    #[test]
    fn every_known_metric_has_a_row_from_the_start() {
        let readings = Readings::new();
        for &(metric, kind) in KNOWN {
            let found = readings.row(metric, kind);
            if metric == JOBS_MESSAGES && !IS_WEB {
                assert!(found.is_none(), "only the web records it");
                continue;
            }
            let found = found.unwrap_or_else(|| panic!("{}", metric.name()));
            assert_eq!((found.shown, found.idle), (None, true));
        }
        let expected = KNOWN.len() - usize::from(!IS_WEB);
        assert_eq!(readings.rows().len(), expected, "one row each");
    }

    #[test]
    fn a_first_save_adds_no_row() {
        let start = Instant::now();
        let mut metrics = Metrics::new();
        let mut readings = Readings::new();
        let before = names(&readings);
        frame(&mut metrics, start, &[(SAVE, 4)]);
        readings.take(start, &metrics);
        assert_eq!(names(&readings), before);
        assert_eq!(
            row(&readings, SAVE).shown,
            Some(Numbers::Timing {
                mean: ms(4),
                max: ms(4)
            })
        );
    }

    #[test]
    fn a_metric_that_stops_stays_idle_with_its_numbers_and_comes_back() {
        let start = Instant::now();
        let mut metrics = Metrics::new();
        let mut readings = Readings::empty();
        frame(&mut metrics, start, &[(SIM, 2)]);
        readings.take(start, &metrics);
        assert!(!row(&readings, SIM).idle);
        let numbers = row(&readings, SIM).shown;

        // Two seconds later, the one frame with `sim` is out of the window.
        let later = start + ms(2000);
        frame(&mut metrics, later, &[(UI, 1)]);
        readings.take(later, &metrics);
        assert!(metrics.timing(SIM).is_none());
        assert_eq!(
            (row(&readings, SIM).shown, row(&readings, SIM).idle),
            (numbers, true)
        );
        assert!(!row(&readings, UI).idle);

        let back = start + ms(3000);
        frame(&mut metrics, back, &[(SIM, 6)]);
        readings.take(back, &metrics);
        let sim = row(&readings, SIM);
        assert!(!sim.idle);
        assert_eq!(
            sim.shown,
            Some(Numbers::Timing {
                mean: ms(6),
                max: ms(6)
            })
        );
    }

    #[test]
    fn the_numbers_change_only_after_the_refresh_time() {
        let start = Instant::now();
        let mut metrics = Metrics::new();
        let mut readings = Readings::empty();
        frame(&mut metrics, start, &[(SIM, 2)]);
        readings.take(start, &metrics);
        let first = row(&readings, SIM).shown;

        let soon = start + ms(249);
        frame(&mut metrics, soon, &[(SIM, 8), (UI, 1)]);
        readings.take(soon, &metrics);
        assert_eq!(row(&readings, SIM).shown, first);
        assert!(readings.row(UI, Kind::Timing).is_none(), "not read yet");

        let due = start + REFRESH;
        frame(&mut metrics, due, &[(SIM, 8)]);
        readings.take(due, &metrics);
        assert_eq!(
            row(&readings, SIM).shown,
            Some(Numbers::Timing {
                mean: ms(6),
                max: ms(8)
            })
        );

        // `refresh` does not wait.
        frame(&mut metrics, due + ms(1), &[(SIM, 14)]);
        readings.refresh(&metrics);
        assert_eq!(
            row(&readings, SIM).shown,
            Some(Numbers::Timing {
                mean: ms(8),
                max: ms(14)
            })
        );
    }

    #[test]
    fn a_gauge_shows_its_last_and_maximum() {
        let start = Instant::now();
        let mut metrics = Metrics::new();
        let mut readings = Readings::empty();
        metrics.gauge(SIM_TICKS, 5);
        metrics.end_frame(start);
        metrics.gauge(SIM_TICKS, 2);
        metrics.end_frame(start + ms(1));
        readings.refresh(&metrics);
        let ticks = readings.row(SIM_TICKS, Kind::Gauge).expect("row");
        assert_eq!(ticks.shown, Some(Numbers::Gauge { last: 2, max: 5 }));
    }

    #[test]
    fn frame_comes_first_then_the_names_with_a_group_together() {
        const AFTER: Metric = Metric::new("render2");
        const OWN: Metric = Metric::new("a_game.part");
        let mut metrics = Metrics::new();
        let mut readings = Readings::empty();
        for metric in [UI, AFTER, RENDER_UI, GPU_UI, RENDER, FRAME_WORK, OWN, FRAME] {
            metrics.record(metric, ms(1));
        }
        metrics.end_frame(Instant::now());
        readings.refresh(&metrics);
        assert_eq!(
            names(&readings),
            [
                "frame",
                "frame.work",
                "a_game.part",
                "gpu.ui",
                "render",
                "render.ui",
                "render2",
                "ui",
            ]
        );
        let groups: Vec<_> = readings.rows().iter().map(Row::group).collect();
        assert_eq!(
            groups,
            [
                "frame", "frame", "a_game", "gpu", "render", "render", "render2", "ui"
            ]
        );
    }
}
