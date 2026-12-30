//! What the panel reads of the metrics: a row per metric, which stays where it
//! is once there, with numbers that change a few times a second and the values
//! of the last [`HISTORY`] frames, which the graphs draw.
//!
//! [`Metrics`] forgets a metric once its last frame leaves the window (the
//! last second, or the last 1024 frames) and gives new
//! numbers every frame, so a table drawn straight from it moves and cannot be
//! read. [`Readings`] keeps the rows: the engine's from the start ([`KNOWN`]),
//! any other from the first time it is seen, each in the place its name gives
//! it.
//!
//! The frames are numbered in the order they were taken, and a row's history is
//! a ring under those numbers: NaN stands where the metric was not recorded.
//! `frame` is recorded in the frame after the one it measures, so it is written
//! one place back. The times of the GPU (`gpu.*`) arrive some frames late (ADR
//! 0041), by a number nobody knows: theirs are not the values of the frames
//! they stand at.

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

/// How many frames of each metric are kept, for the graphs: 4 s of frames at
/// 60 Hz, as the frame graph had before the others (the M18b plan).
pub(super) const HISTORY: usize = 240;

/// How many of the largest values of a history [`Readings::worst`] gives.
pub(super) const WORST: usize = 3;

/// The top of a graph of times that stay under it, in milliseconds: the first
/// step of the scale of a time (the M18b plan).
const LEAST_TIME_TOP: f32 = 0.01;

/// The first step of the scale of a gauge (the M18b plan).
const LEAST_COUNT_TOP: f32 = 1.0;

/// The top of the graph of `frame`, in milliseconds: two periods of a 60 Hz
/// display, so that a frame that missed one vsync still shows its height. Fixed,
/// so that the budget's line moves only when the budget does.
const FRAME_TOP: f32 = 33.4;

/// The group whose values are of an earlier frame than the one they arrive in,
/// by an unknown number.
const GPU_GROUP: &str = "gpu";

/// The group whose rows come before all others: the frame is what the rest is
/// measured against.
const FIRST_GROUP: &str = "frame";

/// Whether a metric is a time or a count: [`Metrics`] keeps the two apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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

/// What stands in place of a number that was never read.
pub(super) const NO_NUMBER: &str = "-";

impl Numbers {
    /// The number of the first column: a timing's mean, a gauge's last value.
    pub(super) fn first(self) -> String {
        match self {
            Self::Timing { mean, .. } => millis(mean),
            Self::Gauge { last, .. } => last.to_string(),
        }
    }

    /// The largest of the window.
    pub(super) fn max(self) -> String {
        match self {
            Self::Timing { max, .. } => millis(max),
            Self::Gauge { max, .. } => max.to_string(),
        }
    }
}

/// A time in milliseconds with three decimals (microseconds), without the
/// unit, which a table's head says once.
pub(super) fn millis(time: Duration) -> String {
    format!("{:.3}", time.as_secs_f64() * 1000.0)
}

/// One value of a history, as the numbers are written.
pub(super) fn value_text(kind: Kind, value: f32) -> String {
    match kind {
        Kind::Timing => format!("{value:.3}"),
        Kind::Gauge => format!("{value:.0}"),
    }
}

/// The least of `least` times 1, 2, 5, 10, 20, 50, ... that holds `largest`.
fn top_of(largest: f32, least: f32) -> f32 {
    // In `f64`, or the tens of 0.01 drift off their numbers.
    let mut decade = f64::from(least);
    loop {
        for step in [1.0, 2.0, 5.0] {
            let top = (decade * step) as f32;
            // A hair of room, for a value that is not exact in binary.
            if largest <= top * (1.0 + 1e-5) {
                return top;
            }
        }
        decade *= 10.0;
    }
}

/// A time as the histories hold it, in milliseconds.
pub(super) fn milliseconds(time: Duration) -> f32 {
    (time.as_secs_f64() * 1000.0) as f32
}

/// Where frame `number` stands in the ring of a history.
fn slot(number: u64) -> usize {
    // Below `HISTORY`, so it fits.
    (number % HISTORY as u64) as usize
}

/// One metric's place in the table.
#[derive(Clone, Copy, Debug)]
pub(super) struct Row {
    pub(super) metric: Metric,
    pub(super) kind: Kind,
    /// The numbers of the window of [`Metrics`] (the last second, or the last
    /// 1024 frames) as of the last read that found the metric in it; `None`
    /// if none did.
    pub(super) shown: Option<Numbers>,
    /// No frame of that window recorded it, as of the last read.
    pub(super) idle: bool,
    /// The top of the graph as of the last read, in the unit of the history
    /// ([`scale`](Self::scale) says what is drawn).
    top: f32,
    /// The values of the last [`HISTORY`] frames, in milliseconds or counts,
    /// each at its frame's number modulo the length; NaN where the metric was
    /// not recorded.
    history: [f32; HISTORY],
}

impl Row {
    fn new(metric: Metric, kind: Kind) -> Self {
        Self {
            metric,
            kind,
            shown: None,
            idle: true,
            top: least_top(kind),
            history: [f32::NAN; HISTORY],
        }
    }

    /// The value the top of the graph stands for: the least of the scale's
    /// steps that held the history at the last read (33.4 ms for `frame`), and
    /// at least `budget`, so that its line is in the graph.
    pub(super) fn scale(&self, budget: Option<Duration>) -> f32 {
        let top = if self.is_frame() { FRAME_TOP } else { self.top };
        top.max(budget.map_or(0.0, milliseconds))
    }

    /// Whether the values are of the frames they stand at: not those of the
    /// GPU, which arrive late.
    pub(super) fn is_of_its_frame(&self) -> bool {
        self.group() != GPU_GROUP
    }

    fn is_frame(&self) -> bool {
        self.metric == FRAME && self.kind == Kind::Timing
    }

    /// The first segment of the metric's name, which is its group.
    pub(super) fn group(&self) -> &'static str {
        group_of(self.metric)
    }
}

fn least_top(kind: Kind) -> f32 {
    match kind {
        Kind::Timing => LEAST_TIME_TOP,
        Kind::Gauge => LEAST_COUNT_TOP,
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

/// The rows of the metrics, their numbers and their histories.
#[derive(Clone, Debug)]
pub(super) struct Readings {
    /// In the order of [`place`]; a row, once there, stays.
    rows: Vec<Row>,
    /// How many frames [`take`](Self::take) was given: the number of the next.
    taken: u64,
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
            taken: 0,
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
            taken: 0,
            read: None,
        }
    }

    /// The frame that ended at `now` was closed in `metrics`: writes its
    /// values into the histories and reads the numbers, unless they were read
    /// less than [`REFRESH`] before. A metric without a row gets one; nothing
    /// is allocated once every metric has been seen.
    pub(super) fn take(&mut self, now: Instant, metrics: &Metrics) {
        self.write(metrics);
        if self
            .read
            .is_none_or(|read| now.saturating_duration_since(read) >= REFRESH)
        {
            self.read = Some(now);
            self.refresh(metrics);
        }
    }

    /// Puts the values of the frame `metrics` closed last under its number.
    fn write(&mut self, metrics: &Metrics) {
        let number = self.taken;
        self.taken += 1;
        for row in &mut self.rows {
            row.history[slot(number)] = f32::NAN;
        }
        for (metric, time) in metrics.last_frame() {
            // `frame` measures the frame before this one.
            let number = if metric == FRAME {
                let Some(before) = number.checked_sub(1) else {
                    continue;
                };
                before
            } else {
                number
            };
            self.row_mut(metric, Kind::Timing).history[slot(number)] = milliseconds(time);
        }
        for (metric, value) in metrics.last_frame_gauges() {
            self.row_mut(metric, Kind::Gauge).history[slot(number)] = value as f32;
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
        for row in &mut self.rows {
            let largest = row.history.iter().copied().fold(0.0, f32::max);
            row.top = top_of(largest, least_top(row.kind));
        }
    }

    /// When [`take`](Self::take) last read the numbers; `None` before it did.
    pub(super) fn read_at(&self) -> Option<Instant> {
        self.read
    }

    /// How many frames were taken: the newest one's number is one less.
    pub(super) fn taken(&self) -> u64 {
        self.taken
    }

    /// The value of `row`, one of these rows, in frame `number`; `None` if the
    /// frame is not among the last [`HISTORY`] taken or did not record it.
    pub(super) fn value(&self, row: &Row, number: u64) -> Option<f32> {
        let kept = number < self.taken && self.taken - number <= HISTORY as u64;
        let value = row.history[slot(number)];
        (kept && !value.is_nan()).then_some(value)
    }

    /// The numbers of the frames with the largest values of `row`, the largest
    /// first and the newer of two equal ones before the older.
    pub(super) fn worst(&self, row: &Row) -> [Option<(u64, f32)>; WORST] {
        let mut worst = [None; WORST];
        let oldest = self.taken.saturating_sub(HISTORY as u64);
        for number in (oldest..self.taken).rev() {
            let Some(value) = self.value(row, number) else {
                continue;
            };
            let larger = |held: &Option<(u64, f32)>| held.is_none_or(|(_, held)| value > held);
            if let Some(at) = worst.iter().position(larger) {
                worst[at..].rotate_right(1);
                worst[at] = Some((number, value));
            }
        }
        worst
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

// Exact comparisons of round numbers that binary holds, or of copies.
#[cfg(test)]
#[allow(clippy::float_cmp)]
mod tests {
    use super::super::panel::{SIM, SIM_TICKS};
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
        assert_eq!(row(&readings, UI).shown, None, "not read yet");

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

    /// Takes a frame of `record` timings, in ms, into `readings`.
    fn take(
        metrics: &mut Metrics,
        readings: &mut Readings,
        now: Instant,
        record: &[(Metric, u64)],
    ) {
        frame(metrics, now, record);
        readings.take(now, metrics);
    }

    /// The values of `metric` in the frames `0..count`.
    fn values(readings: &Readings, metric: Metric, count: u64) -> Vec<Option<f32>> {
        let row = readings.row(metric, Kind::Timing).expect("has a row");
        (0..count).map(|n| readings.value(row, n)).collect()
    }

    #[test]
    fn a_history_has_gaps_and_keeps_frame_one_place_back() {
        let start = Instant::now();
        let mut metrics = Metrics::new();
        let mut readings = Readings::empty();
        // The first frame has no `frame`, as in a loop.
        take(&mut metrics, &mut readings, start, &[(SIM, 1)]);
        // Here `frame` is what frame 0 took.
        take(&mut metrics, &mut readings, start + ms(1), &[(FRAME, 16)]);
        let record = [(FRAME, 17), (SIM, 3)];
        take(&mut metrics, &mut readings, start + ms(2), &record);
        assert_eq!(
            values(&readings, FRAME, 3),
            [Some(16.0), Some(17.0), None],
            "the newest frame is not measured yet"
        );
        assert_eq!(values(&readings, SIM, 3), [Some(1.0), None, Some(3.0)]);
        assert_eq!(readings.taken(), 3);
    }

    #[test]
    fn a_history_keeps_the_last_240_frames() {
        let start = Instant::now();
        let mut metrics = Metrics::new();
        let mut readings = Readings::empty();
        let count = HISTORY as u64 + 10;
        for n in 0..count {
            // Every other frame records `sim`, so a slot written before must
            // be cleared when it is taken again.
            let record: &[(Metric, u64)] = if n % 3 == 0 { &[(SIM, 9)] } else { &[] };
            take(&mut metrics, &mut readings, start + ms(n), record);
        }
        let values = values(&readings, SIM, count + 1);
        for (n, value) in (0..).zip(values) {
            let kept = n >= 10 && n < count && n % 3 == 0;
            assert_eq!(value, kept.then_some(9.0), "frame {n}");
        }
    }

    #[test]
    fn a_new_metric_gets_its_row_and_history_when_first_recorded() {
        const NEW: Metric = Metric::new("a_game.part");
        let start = Instant::now();
        let mut metrics = Metrics::new();
        let mut readings = Readings::empty();
        take(&mut metrics, &mut readings, start, &[(SIM, 1)]);
        // Within the refresh time: a row with no numbers yet.
        take(&mut metrics, &mut readings, start + ms(1), &[(NEW, 4)]);
        assert_eq!(row(&readings, NEW).shown, None);
        assert_eq!(values(&readings, NEW, 2), [None, Some(4.0)]);
    }

    #[test]
    fn gauges_have_histories_too() {
        let mut metrics = Metrics::new();
        let mut readings = Readings::empty();
        metrics.gauge(SIM_TICKS, 3);
        metrics.end_frame(Instant::now());
        readings.take(Instant::now(), &metrics);
        let row = readings.row(SIM_TICKS, Kind::Gauge).expect("row");
        assert_eq!(readings.value(row, 0), Some(3.0));
    }

    #[test]
    fn the_worst_are_the_largest_the_newer_first_among_equals() {
        let start = Instant::now();
        let mut metrics = Metrics::new();
        let mut readings = Readings::empty();
        for (n, time) in [(0, 2), (1, 9), (2, 5), (3, 9), (4, 1)] {
            take(&mut metrics, &mut readings, start + ms(n), &[(SIM, time)]);
        }
        let worst = readings.worst(&row(&readings, SIM));
        assert_eq!(worst, [Some((3, 9.0)), Some((1, 9.0)), Some((2, 5.0))]);
        let mut readings = Readings::empty();
        take(&mut metrics, &mut readings, start + ms(9), &[(SIM, 2)]);
        let worst = readings.worst(&row(&readings, SIM));
        assert_eq!(worst, [Some((0, 2.0)), None, None], "the rest are empty");
    }

    #[test]
    fn the_scale_is_the_next_of_1_2_5_over_the_largest_as_of_the_last_read() {
        let start = Instant::now();
        for (value, top) in [
            (0, 0.01),
            (10, 0.01),
            (11, 0.02),
            (21, 0.05),
            (51, 0.1),
            (100, 0.1),
            (101, 0.2),
            (700, 1.0),
            (3_000, 5.0),
        ] {
            let mut metrics = Metrics::new();
            let mut readings = Readings::empty();
            metrics.record(SIM, Duration::from_micros(value));
            metrics.end_frame(start);
            readings.take(start, &metrics);
            let got = row(&readings, SIM).scale(None);
            assert!((got - top).abs() < top * 1e-4, "{value} us: {got}");
        }
        assert_eq!(top_of(0.0, LEAST_COUNT_TOP), 1.0);
        assert_eq!(top_of(7.0, LEAST_COUNT_TOP), 10.0);
        assert_eq!(top_of(1234.0, LEAST_COUNT_TOP), 2000.0);

        // A larger value waits for the next read; `frame` does not move, and a
        // budget over the top raises it.
        let mut metrics = Metrics::new();
        let mut readings = Readings::empty();
        take(&mut metrics, &mut readings, start, &[(SIM, 1), (FRAME, 1)]);
        take(
            &mut metrics,
            &mut readings,
            start + ms(1),
            &[(SIM, 90), (FRAME, 90)],
        );
        assert_eq!(row(&readings, SIM).scale(None), 1.0);
        assert_eq!(row(&readings, FRAME).scale(None), FRAME_TOP);
        assert_eq!(row(&readings, SIM).scale(Some(ms(4))), 4.0);
        take(&mut metrics, &mut readings, start + REFRESH, &[]);
        assert_eq!(row(&readings, SIM).scale(None), 100.0);
        assert_eq!(row(&readings, FRAME).scale(Some(ms(50))), 50.0);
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
