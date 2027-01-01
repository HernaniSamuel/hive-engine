//! A run of a game measured frame by frame: [`benchmark`] and its
//! [`BenchmarkReport`].
//!
//! The window is [`run`](super::run)'s, driven by the same [`app`](super::app);
//! what differs is in [`BenchmarkRun`], which holds no window and no clock of
//! its own, so that tests give it frame times and sizes.
//!
//! A page is measured the same way, by
//! [`benchmark_served`](super::benchmark_served), which [`served`](super::served)
//! implements with the same [`BenchmarkRun`]. Nothing takes its result there,
//! so `BenchmarkRun::publish` writes the report to the log and into the page.
//!
//! A frame's time is the gap from the start of its redraw to the start of the
//! next one, which is what the metric `frame` measures: the frame's work and
//! the time the loop took to come back. Its work (`frame.work`) is only the
//! first of the two, which is what tells frames apart where the screen sets
//! their pace, as in a browser. There the page's thread also receives the
//! workers' answers, between frames (`jobs.messages`): the page's time of a
//! frame is the sum of the two.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use hive_diagnostics::{Metric, Metrics};
use hive_platform::IS_WEB;
use hive_platform::time::Instant;
use hive_platform::window::show_report;
use hive_render::{FrustumCulling, RenderSettings};

use super::drawing::ChunkSettings;
use super::jobs::JobSettings;
use super::panel::{CHUNKS_WAITING, FRAME, FRAME_WORK, JOBS_IN_FLIGHT, JOBS_MESSAGES};
use super::{ChunkDrawing, Config, Mode, RunError, Values, fatal, start};
use crate::{Game, GameFault, Tick, TickRate};

/// How many of the slowest frames a report lists.
const SLOWEST: usize = 5;

/// The start of the name of a time the GPU measured (`hive-render`'s
/// `gpu.scene` and `gpu.ui`, and the passes to come), which is that of an
/// earlier frame than the one it is recorded in (ADR 0041).
const GPU_PREFIX: &str = "gpu.";

/// What [`benchmark`] and [`benchmark_served`](super::benchmark_served) run and
/// what they measure against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Benchmark {
    /// The window title, which a page does not show.
    pub title: String,
    /// The simulation's ticks per second, as in [`Config`].
    pub tick_rate: TickRate,
    /// The size of the window, or of the canvas of a page, in physical pixels,
    /// width then height. The run fails if it does not get it.
    pub size: (u32, u32),
    /// Ticks run before frames count: time for the window to settle and the
    /// world around the start to load.
    pub skip_ticks: u32,
    /// Ticks measured, after the skipped ones. The window closes after them.
    pub ticks: u32,
    /// The longest a frame may take; the report counts those over it.
    pub budget: Duration,
    /// Whether the chunks outside the camera's view are left out
    /// (`RenderSettings::frustum_culling`): what a run with `Off` measures
    /// against one with `On`.
    pub frustum_culling: FrustumCulling,
    /// How the chunks are drawn: what a run with one mesher measures against
    /// one with another. A large or streamed world draws `cubes` and `naive`
    /// as `greedy`, as the panel's choice does.
    pub chunk_drawing: ChunkDrawing,
    /// Whether the web's workers take jobs (ADR 0043): what a page run with
    /// `false` measures against one with `true`. Nothing on native, whose
    /// threads always run.
    pub workers: bool,
    /// Whether the debug panel is shown, to measure what it costs. The
    /// keyboard and the mouse do not reach it, so it is laid out and drawn as
    /// it opens.
    pub panel: bool,
    /// Values to set before the first tick ([`Values`]), over what the fields
    /// above set. A drawing the world cannot draw is refused after the first
    /// tick, as for [`Config::values`](crate::Config::values).
    pub values: Values,
}

/// The frame times of a [`benchmark`], counted after its skipped ticks, and
/// how long the world took to load, counted from the first frame.
///
/// Its `Display` is the report as text, one figure per line. With no frame
/// counted every time is zero and there are no averages.
#[derive(Clone, Debug, PartialEq)]
pub struct BenchmarkReport {
    /// Frames counted.
    pub frames: usize,
    /// The mean frame time.
    pub mean: Duration,
    /// The middle frame time: half of the frames took at most this.
    pub median: Duration,
    /// The 99th percentile: 99% of the frames took at most this.
    pub percentile_99: Duration,
    /// The longest frame time.
    pub max: Duration,
    /// The work of the counted frames (the metric `frame.work`: what the loop
    /// did, without the wait for the next frame). A frame without it counts as
    /// zero.
    pub work: TimeSpread,
    /// What the counted frames cost the thread that draws them: the sum of
    /// `frame.work` and of the metric `jobs.messages` (receiving the web
    /// workers' answers that arrived since the frame before, which is in no
    /// other timing) of each. A frame without one of them counts it as zero,
    /// so on native, which has no messages, this is
    /// [`BenchmarkReport::work`].
    pub page: TimeSpread,
    /// The time from the start of the first frame drawn, skipped ones
    /// included, to the start of the first frame with no job in flight
    /// (`jobs.in_flight` of zero) and nothing left of streaming besides
    /// (`chunks.waiting` of zero: no chunk waiting to be unloaded or owed an
    /// order, and no change the meshes have not looked at) after a frame that had a job. `None` if no
    /// frame had a job in flight, or if the run ended with the world still
    /// loading.
    pub loaded: Option<Duration>,
    /// The budget the frames were held against.
    pub budget: Duration,
    /// Frames that took longer than the budget.
    pub over_budget: usize,
    /// Each timing metric recorded in a counted frame, by name, in name order:
    /// its sum over the counted frames divided by their number, truncated to
    /// the nanosecond, so that a frame without it counts as zero. The metric
    /// `frame` is left out, as in [`SlowFrame::timings`], which also says how
    /// the others overlap, and so are the GPU's times
    /// ([`BenchmarkReport::gpu`]).
    pub timings: Vec<(&'static str, Duration)>,
    /// How long each of the [`timings`](BenchmarkReport::timings) got, by
    /// name, in name order: what a mean over all the frames hides of one that
    /// is rare, such as a large edit's.
    pub longest: Vec<LongestTime>,
    /// Each gauge set in a counted frame, by name, in name order, averaged as
    /// [`BenchmarkReport::timings`] is.
    pub gauges: Vec<(&'static str, f64)>,
    /// The GPU's times (`gpu.scene`, `gpu.ui`), by name, in name order: none
    /// where the device has no timestamp queries (ADR 0041). A time arrives
    /// some frames after the one it measures, so these are those recorded in
    /// the counted frames: the first may be of skipped frames, and those of
    /// the last are missing.
    pub gpu: Vec<GpuAverage>,
    /// The slowest frames, at most five, slowest first.
    pub slowest: Vec<SlowFrame>,
}

/// How one time was spread over the counted frames of a [`BenchmarkReport`].
///
/// The percentiles are by nearest rank: the value at position
/// `ceil(p% of the count)` of the sorted times, so each is a time that
/// happened. With no frame counted every time is zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimeSpread {
    /// The mean, truncated to the nanosecond.
    pub mean: Duration,
    /// The middle time: half of the frames took at most this.
    pub median: Duration,
    /// The 95th percentile: 95% of the frames took at most this.
    pub percentile_95: Duration,
    /// The 99th percentile: 99% of the frames took at most this.
    pub percentile_99: Duration,
    /// The longest time.
    pub max: Duration,
}

impl TimeSpread {
    /// The spread of `times`, given in any order.
    fn of(times: impl IntoIterator<Item = Duration>) -> Self {
        let mut sorted: Vec<Duration> = times.into_iter().collect();
        sorted.sort_unstable();
        let count = sorted.len();
        let percentile = |percent: usize| {
            // Ranks count from 1.
            let rank = (count * percent).div_ceil(100);
            rank.checked_sub(1)
                .map_or(Duration::ZERO, |index| sorted[index])
        };
        let total: u128 = sorted.iter().map(Duration::as_nanos).sum();
        let mean = total.checked_div(count as u128).unwrap_or(0);
        Self {
            // A mean of `Duration`s is no longer than the longest, which
            // fits 64 bits of nanoseconds for any run that ends.
            mean: Duration::from_nanos(mean as u64),
            median: percentile(50),
            percentile_95: percentile(95),
            percentile_99: percentile(99),
            max: sorted.last().copied().unwrap_or(Duration::ZERO),
        }
    }
}

/// The longest a counted frame recorded of one timing metric, in a
/// [`BenchmarkReport`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LongestTime {
    /// The metric's name.
    pub name: &'static str,
    /// The most one counted frame recorded of it.
    pub time: Duration,
    /// How many counted frames recorded it.
    pub frames: usize,
}

/// The mean of one of the GPU's times in a [`BenchmarkReport`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuAverage {
    /// The metric's name.
    pub name: &'static str,
    /// Its sum divided by [`GpuAverage::frames`], truncated to the nanosecond:
    /// unlike [`BenchmarkReport::timings`], a frame without it does not count
    /// as zero.
    pub mean: Duration,
    /// How many counted frames recorded it.
    pub frames: usize,
}

/// One of the slowest frames of a [`BenchmarkReport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlowFrame {
    /// How many ticks the simulation had run when the frame was drawn, the
    /// skipped ones included.
    pub tick: Tick,
    /// How long the frame took.
    pub time: Duration,
    /// The timing metrics recorded in the frame, by name, longest first: which
    /// part of the engine held its time.
    ///
    /// They overlap and do not add up to `time`: `frame.work` holds all the
    /// loop did (what `time` has beyond it passed outside the frame's work),
    /// `render` holds the `render.*`, and `worldgen`, `audio.mix` and, in a
    /// streamed world, `mesh` are work of other threads. The GPU's times are
    /// not here: they are of an earlier frame.
    pub timings: Vec<(&'static str, Duration)>,
}

/// What [`Totals`] keeps of one timing.
#[derive(Debug, Default)]
struct Timing {
    sum: Duration,
    /// The most one frame recorded.
    longest: Duration,
    /// How many frames recorded it.
    frames: usize,
}

/// The sum of every metric over the frames counted, by name. It is added up as
/// the frames come, so that a run does not keep every frame's gauges, and the
/// maps iterate in name order, which the report lists them in.
#[derive(Debug, Default)]
struct Totals {
    timings: BTreeMap<&'static str, Timing>,
    gauges: BTreeMap<&'static str, u64>,
    /// The sum of each GPU time and how many frames recorded it.
    gpu: BTreeMap<&'static str, (Duration, u32)>,
}

impl Totals {
    /// Adds one counted frame's metrics. `gpu` holds its GPU times, which are
    /// not in `timings`.
    fn add(
        &mut self,
        timings: &[(&'static str, Duration)],
        gauges: impl IntoIterator<Item = (&'static str, u64)>,
        gpu: &[(&'static str, Duration)],
    ) {
        for &(name, time) in timings {
            let timing = self.timings.entry(name).or_default();
            timing.sum = timing.sum.saturating_add(time);
            timing.longest = timing.longest.max(time);
            timing.frames += 1;
        }
        for (name, value) in gauges {
            let sum = self.gauges.entry(name).or_default();
            *sum = sum.saturating_add(value);
        }
        for &(name, time) in gpu {
            let (sum, frames) = self.gpu.entry(name).or_default();
            *sum = sum.saturating_add(time);
            *frames = frames.saturating_add(1);
        }
    }
}

impl BenchmarkReport {
    /// The statistics of `frames`, given in the order they were drawn, with
    /// the averages of `totals`, their metrics' sums, and the run's loading
    /// time.
    fn new(
        frames: &[SlowFrame],
        totals: &Totals,
        loaded: Option<Duration>,
        budget: Duration,
    ) -> Self {
        let time = TimeSpread::of(frames.iter().map(|f| f.time));
        let work = TimeSpread::of(frames.iter().map(|f| f.timing(FRAME_WORK)));
        let page = TimeSpread::of(
            frames
                .iter()
                .map(|f| f.timing(FRAME_WORK).saturating_add(f.timing(JOBS_MESSAGES))),
        );
        let count = frames.len();
        let over_budget = frames.iter().filter(|f| f.time > budget).count();
        let mut slowest = frames.to_vec();
        // Stable: of two equal times the earlier frame is listed first.
        slowest.sort_by_key(|frame| std::cmp::Reverse(frame.time));
        slowest.truncate(SLOWEST);
        // A total comes from a counted frame, so `count` is not zero where
        // these divide by it. A run of 2^32 frames does not end.
        let frames = u32::try_from(count).unwrap_or(u32::MAX);
        let timings = totals
            .timings
            .iter()
            .map(|(&name, timing)| (name, timing.sum / frames))
            .collect();
        let longest = totals
            .timings
            .iter()
            .map(|(&name, timing)| LongestTime {
                name,
                time: timing.longest,
                frames: timing.frames,
            })
            .collect();
        let gauges = totals
            .gauges
            .iter()
            .map(|(&name, &sum)| (name, sum as f64 / f64::from(frames)))
            .collect();
        let gpu = totals
            .gpu
            .iter()
            .map(|(&name, &(sum, frames))| GpuAverage {
                name,
                // An entry is made by a frame that recorded it: not zero.
                mean: sum / frames,
                frames: frames as usize,
            })
            .collect();
        Self {
            frames: count,
            mean: time.mean,
            median: time.median,
            percentile_99: time.percentile_99,
            max: time.max,
            work,
            page,
            loaded,
            budget,
            over_budget,
            timings,
            longest,
            gauges,
            gpu,
            slowest,
        }
    }
}

impl SlowFrame {
    /// The frame's time of `metric`, zero if it recorded none.
    fn timing(&self, metric: Metric) -> Duration {
        let found = self
            .timings
            .iter()
            .find(|&&(name, _)| name == metric.name());
        found.map_or(Duration::ZERO, |&(_, time)| time)
    }
}

/// The lines of `spread` in the report, each starting with `name`.
fn write_spread(f: &mut fmt::Formatter<'_>, name: &str, spread: TimeSpread) -> fmt::Result {
    for (figure, time) in [
        ("mean", spread.mean),
        ("median", spread.median),
        ("95th percentile", spread.percentile_95),
        ("99th percentile", spread.percentile_99),
        ("maximum", spread.max),
    ] {
        writeln!(f, "{name} {figure}: {}", Millis(time))?;
    }
    Ok(())
}

/// A time in milliseconds with two decimals, as the report writes it.
struct Millis(Duration);

impl fmt::Display for Millis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.2} ms", self.0.as_secs_f64() * 1e3)
    }
}

impl fmt::Display for BenchmarkReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "frames: {}", self.frames)?;
        writeln!(f, "mean: {}", Millis(self.mean))?;
        writeln!(f, "median: {}", Millis(self.median))?;
        writeln!(f, "99th percentile: {}", Millis(self.percentile_99))?;
        writeln!(f, "maximum: {}", Millis(self.max))?;
        writeln!(f, "over {}: {}", Millis(self.budget), self.over_budget)?;
        write_spread(f, "work", self.work)?;
        write_spread(f, "page", self.page)?;
        if let Some(loaded) = self.loaded {
            // In seconds: a world takes that long to load, not a frame.
            writeln!(f, "loaded: {:.2} s", loaded.as_secs_f64())?;
        }
        writeln!(f, "average per frame:")?;
        for (name, time) in &self.timings {
            // Four decimals: a part of a frame can be a few microseconds.
            writeln!(f, "  {name} {:.4} ms", time.as_secs_f64() * 1e3)?;
        }
        for (name, value) in &self.gauges {
            writeln!(f, "  {name} {value:.2}")?;
        }
        writeln!(f, "longest, and in how many frames:")?;
        for LongestTime { name, time, frames } in &self.longest {
            let millis = time.as_secs_f64() * 1e3;
            writeln!(f, "  {name} {millis:.4} ms in {frames} frames")?;
        }
        if !self.gpu.is_empty() {
            writeln!(f, "average on the GPU:")?;
            for GpuAverage { name, mean, frames } in &self.gpu {
                let millis = mean.as_secs_f64() * 1e3;
                writeln!(f, "  {name} {millis:.4} ms over {frames} frames")?;
            }
        }
        write!(f, "slowest:")?;
        for frame in &self.slowest {
            write!(f, "\n  {} at tick {}", Millis(frame.time), frame.tick.0)?;
            for (index, (name, time)) in frame.timings.iter().enumerate() {
                let before = if index == 0 { ": " } else { ", " };
                write!(f, "{before}{name} {}", Millis(*time))?;
            }
        }
        Ok(())
    }
}

/// A benchmark under way: what the app tells it, frame by frame.
#[derive(Debug)]
// `panel` is a choice of the run and the others are what it has seen: four
// flags, each on its own.
#[allow(clippy::struct_excessive_bools)]
pub(super) struct BenchmarkRun {
    size: (u32, u32),
    skip_ticks: u64,
    /// The skipped ticks and the measured ones.
    end_tick: u64,
    budget: Duration,
    frustum_culling: FrustumCulling,
    chunk_drawing: ChunkDrawing,
    /// Whether the run has the debug panel shown.
    panel: bool,
    /// Whether the workers take jobs, as the app is to hold it.
    job_settings: JobSettings,
    /// Where the last frame started and the ticks run when it was drawn.
    previous: Option<(Instant, Tick)>,
    frames: Vec<SlowFrame>,
    /// The metrics of `frames`, added up.
    totals: Totals,
    /// Where the first frame started.
    first: Option<Instant>,
    /// Some frame so far had a job in flight.
    had_jobs: bool,
    /// [`BenchmarkReport::loaded`], once it is known.
    loaded: Option<Duration>,
    /// The skipped ticks are over and the window had the size asked for: from
    /// here on a change of the window spoils the run.
    measuring: bool,
    finished: bool,
}

impl BenchmarkRun {
    pub(super) fn new(benchmark: &Benchmark) -> Self {
        let skip_ticks = u64::from(benchmark.skip_ticks);
        Self {
            size: benchmark.size,
            skip_ticks,
            end_tick: skip_ticks + u64::from(benchmark.ticks),
            budget: benchmark.budget,
            frustum_culling: benchmark.frustum_culling,
            chunk_drawing: benchmark.chunk_drawing,
            panel: benchmark.panel,
            job_settings: JobSettings {
                web_workers: benchmark.workers,
            },
            previous: None,
            frames: Vec::new(),
            totals: Totals::default(),
            first: None,
            had_jobs: false,
            loaded: None,
            measuring: false,
            finished: false,
        }
    }

    /// The size the window is asked for.
    pub(super) fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Whether the debug panel is shown during the run.
    pub(super) fn panel(&self) -> bool {
        self.panel
    }

    /// Makes `settings` those the run is measured with: vsync off, so that no
    /// frame waits for the screen, and the benchmark's culling.
    pub(super) fn set_render_settings(&self, settings: &mut RenderSettings) {
        settings.vsync = false;
        settings.frustum_culling = self.frustum_culling;
    }

    /// The settings of jobs the run is measured with: the benchmark's workers.
    pub(super) fn job_settings(&self) -> JobSettings {
        self.job_settings
    }

    /// The settings of the chunks the run is measured with: the benchmark's
    /// drawing, rebuilding only what changed.
    pub(super) fn chunk_settings(&self) -> ChunkSettings {
        ChunkSettings::drawing(self.chunk_drawing)
    }

    /// Takes a frame that started at `now`, after its ticks brought the
    /// simulation to `tick`, in a window of `window` pixels. Returns whether
    /// the run is over.
    ///
    /// This is when the frame before it ends, so its time is counted now,
    /// if it was drawn after more than the skipped ticks. `metrics` must have
    /// that frame as the last one closed. Its `jobs.in_flight` also tells
    /// whether the world has loaded, skipped or not.
    ///
    /// # Errors
    ///
    /// [`RunError::WindowSize`] if the skipped ticks just ended and the window
    /// does not have the benchmark's size.
    pub(super) fn frame(
        &mut self,
        now: Instant,
        tick: Tick,
        window: (u32, u32),
        metrics: &Metrics,
    ) -> Result<bool, RunError> {
        if self.finished {
            return Ok(true);
        }
        let first = *self.first.get_or_insert(now);
        let previous = self.previous.replace((now, tick));
        if let Some((started, _)) = previous {
            self.watch_loading(started.saturating_duration_since(first), metrics);
        }
        if let Some((started, ran)) = previous
            && ran.0 > self.skip_ticks
        {
            // Without `frame`, which is recorded in the frame after the one it
            // measures: here it would be the time of the frame before. The
            // GPU's times are of earlier frames too, so they are kept apart.
            let (gpu, mut timings): (Vec<_>, Vec<_>) = metrics
                .last_frame()
                .filter(|&(metric, _)| metric != FRAME)
                .map(|(metric, time)| (metric.name(), time))
                .partition(|(name, _)| name.starts_with(GPU_PREFIX));
            let gauges = metrics
                .last_frame_gauges()
                .map(|(metric, value)| (metric.name(), value));
            self.totals.add(&timings, gauges, &gpu);
            timings.sort_by_key(|&(_, time)| std::cmp::Reverse(time));
            self.frames.push(SlowFrame {
                tick: ran,
                time: now.saturating_duration_since(started),
                timings,
            });
            if ran.0 >= self.end_tick {
                self.finished = true;
                return Ok(true);
            }
        }
        if !self.measuring && tick.0 >= self.skip_ticks {
            if window != self.size {
                return Err(RunError::WindowSize {
                    wanted: self.size,
                    actual: window,
                });
            }
            self.measuring = true;
        }
        Ok(false)
    }

    /// Takes what the game failed with, if it has, before each
    /// [`frame`](Self::frame) after its ticks: a paused game runs no tick, so
    /// the run would never end.
    ///
    /// # Errors
    ///
    /// [`RunError::Fault`] with `fault`, unless the run is over.
    pub(super) fn game_ran(&self, fault: Option<&GameFault>) -> Result<(), RunError> {
        match fault {
            Some(fault) if !self.finished => Err(RunError::Fault(fault.clone())),
            _ => Ok(()),
        }
    }

    /// Takes the jobs in flight and the chunks waiting of the last frame
    /// closed, which started `since` the first one, to find when the world had
    /// loaded.
    fn watch_loading(&mut self, since: Duration, metrics: &Metrics) {
        if self.loaded.is_some() {
            return;
        }
        // A frame that drew no streamed world has no such gauge, and says
        // nothing either way.
        let gauge = |wanted| {
            metrics
                .last_frame_gauges()
                .find(|&(metric, _)| metric == wanted)
                .map(|(_, value)| value)
        };
        // Chunks may wait to leave with no job left.
        let waiting = gauge(CHUNKS_WAITING).unwrap_or(0);
        match gauge(JOBS_IN_FLIGHT) {
            Some(0) if self.had_jobs && waiting == 0 => self.loaded = Some(since),
            Some(jobs) => self.had_jobs |= jobs > 0,
            None => {}
        }
    }

    /// Takes the state of the window after something happened to it: its size
    /// and whether it is hidden.
    ///
    /// # Errors
    ///
    /// [`RunError::Interrupted`] if frames are being measured and the window
    /// is hidden or no longer has the benchmark's size.
    pub(super) fn window_changed(&self, window: (u32, u32), hidden: bool) -> Result<(), RunError> {
        if self.measuring && !self.finished && (hidden || window != self.size) {
            return Err(RunError::Interrupted);
        }
        Ok(())
    }

    /// In a page, where the run returns to nobody, writes the report of a run
    /// that is over to the log and into the page. Nothing on desktop, where
    /// [`benchmark`] returns it.
    pub(super) fn publish(&self) {
        if IS_WEB && let Some(report) = self.report() {
            let text = report.to_string();
            log::info!("{text}");
            show_report(&text);
        }
    }

    /// The report, once the run is over.
    pub(super) fn report(&self) -> Option<BenchmarkReport> {
        self.finished
            .then(|| BenchmarkReport::new(&self.frames, &self.totals, self.loaded, self.budget))
    }
}

/// How a measured run is played: without hot reload and without a save.
pub(super) fn config(benchmark: &Benchmark) -> Config {
    Config {
        title: benchmark.title.clone(),
        tick_rate: benchmark.tick_rate,
        hot_reload: false,
        save: None,
        values: benchmark.values.clone(),
        start: String::new(),
    }
}

/// Runs `game` in a window as [`run`](super::run) does, measures every frame
/// and closes the window by itself. Desktop only; a page is measured with
/// [`benchmark_served`](super::benchmark_served).
///
/// The window has no decorations, sits at the top left of the screen and has
/// `benchmark.size` physical pixels. Vsync and hot reload are off, the debug
/// panel is shown only with `benchmark.panel`, and the keyboard and mouse
/// reach neither the game nor the panel, so that nothing the user touches
/// changes the run. Frames count once `skip_ticks` ticks have run,
/// until `ticks` more have. Times are measured as they are: run it in release.
///
/// # Errors
///
/// What [`run`](super::run) returns, and:
///
/// - [`RunError::Unsupported`] on the web;
/// - [`RunError::WindowSize`] if the window does not have `size` when the
///   skipped ticks end, as on a smaller screen;
/// - [`RunError::Fault`] if the game fails ([`Runner::fault`](crate::Runner::fault)),
///   as when a stage of generation does;
/// - [`RunError::Interrupted`] if the window is closed before the end, or
///   hidden or resized after the skipped ticks.
pub fn benchmark<G: Game>(game: G, benchmark: &Benchmark) -> Result<BenchmarkReport, RunError> {
    if IS_WEB {
        return Err(fatal(RunError::Unsupported));
    }
    let run = Rc::new(RefCell::new(BenchmarkRun::new(benchmark)));
    start(game, config(benchmark), Mode::Benchmark(Rc::clone(&run)))?;
    // Bound first, to end the borrow before `run` is dropped.
    let report = run.borrow().report();
    report.ok_or_else(|| fatal(RunError::Interrupted))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (1920, 1080);

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    fn spec(skip_ticks: u32, ticks: u32) -> Benchmark {
        Benchmark {
            title: "test".to_owned(),
            tick_rate: TickRate::DEFAULT,
            size: SIZE,
            skip_ticks,
            ticks,
            budget: ms(10),
            frustum_culling: FrustumCulling::On,
            chunk_drawing: ChunkDrawing::default(),
            workers: true,
            panel: false,
            values: Values::default(),
        }
    }

    #[test]
    fn a_run_measures_without_vsync_and_with_the_culling_asked_for() {
        for culling in [
            FrustumCulling::On,
            FrustumCulling::Off,
            FrustumCulling::Frozen,
        ] {
            let run = BenchmarkRun::new(&Benchmark {
                frustum_culling: culling,
                ..spec(0, 1)
            });
            let mut settings = RenderSettings {
                vsync: true,
                ..RenderSettings::default()
            };
            run.set_render_settings(&mut settings);
            assert!(!settings.vsync);
            assert_eq!(settings.frustum_culling, culling);
        }
    }

    #[test]
    fn a_run_draws_the_chunks_as_asked() {
        for drawing in [ChunkDrawing::CullingMesh, ChunkDrawing::GreedyMesh] {
            let run = BenchmarkRun::new(&Benchmark {
                chunk_drawing: drawing,
                ..spec(0, 1)
            });
            assert_eq!(run.chunk_settings(), ChunkSettings::drawing(drawing));
        }
    }

    #[test]
    fn a_run_has_the_workers_as_asked() {
        for workers in [false, true] {
            let run = BenchmarkRun::new(&Benchmark {
                workers,
                ..spec(0, 1)
            });
            assert_eq!(run.job_settings().web_workers, workers);
        }
    }

    fn frames(times: impl IntoIterator<Item = u64>) -> Vec<SlowFrame> {
        times
            .into_iter()
            .zip(1..)
            .map(|(time, tick)| SlowFrame {
                tick: Tick(tick),
                time: ms(time),
                timings: Vec::new(),
            })
            .collect()
    }

    #[test]
    fn the_statistics_of_known_frame_times() {
        // 1 to 200 ms, out of order: 7 and 200 have no common factor.
        let times = (0..200).map(|i| i * 7 % 200 + 1);
        let report = BenchmarkReport::new(&frames(times), &Totals::default(), None, ms(197));
        assert_eq!(report.frames, 200);
        assert_eq!(report.mean, Duration::from_micros(100_500));
        assert_eq!(report.median, ms(100));
        assert_eq!(report.percentile_99, ms(198));
        assert_eq!(report.max, ms(200));
        // A frame of exactly the budget is not over it.
        assert_eq!(report.over_budget, 3);
        let slowest: Vec<Duration> = report.slowest.iter().map(|f| f.time).collect();
        assert_eq!(slowest, [ms(200), ms(199), ms(198), ms(197), ms(196)]);
        // Time `t` was made at index `i` with `i * 7 % 200 == t - 1`, and
        // ticks count from 1: 199 * 143 % 200 == 57, 143 being 1/7 mod 200.
        assert_eq!(report.slowest[0].tick, Tick(58));
    }

    #[test]
    fn few_frames_and_none() {
        let one = BenchmarkReport::new(&frames([4]), &Totals::default(), None, ms(10));
        assert_eq!(
            (one.median, one.percentile_99, one.max),
            (ms(4), ms(4), ms(4))
        );
        assert_eq!(one.slowest.len(), 1);

        // An even count: the median is the lower of the two middle times.
        let two = BenchmarkReport::new(&frames([8, 2]), &Totals::default(), None, ms(10));
        assert_eq!((two.median, two.percentile_99), (ms(2), ms(8)));

        let none = BenchmarkReport::new(&[], &Totals::default(), None, ms(10));
        assert_eq!(none.frames, 0);
        assert_eq!(
            (none.mean, none.median, none.percentile_99, none.max),
            (ms(0), ms(0), ms(0), ms(0))
        );
        assert!(none.slowest.is_empty());
        assert_eq!(none.work, TimeSpread::default());
        assert_eq!(none.page, TimeSpread::default());
        assert!(none.timings.is_empty() && none.gauges.is_empty() && none.gpu.is_empty());
    }

    #[test]
    fn the_work_of_known_frames() {
        // Work of 1 to 200 ms, out of order, in frames that all took as long:
        // the spread is of the work, not of the frames' times.
        let mut counted = frames([300; 200]);
        for (i, frame) in (0..).zip(&mut counted) {
            frame.timings = vec![("mesh", ms(900)), ("frame.work", ms(i * 7 % 200 + 1))];
        }
        let report = BenchmarkReport::new(&counted, &Totals::default(), None, ms(400));
        assert_eq!(
            report.work,
            TimeSpread {
                mean: Duration::from_micros(100_500),
                median: ms(100),
                percentile_95: ms(190),
                percentile_99: ms(198),
                max: ms(200),
            }
        );
        assert_eq!((report.median, report.max), (ms(300), ms(300)));
    }

    #[test]
    fn the_pages_time_is_the_work_and_the_messages_of_each_frame() {
        let mut counted = frames([10, 10, 10, 10]);
        counted[0].timings = vec![("jobs.messages", ms(3)), ("frame.work", ms(5))];
        counted[1].timings = vec![("frame.work", ms(6)), ("mesh", ms(900))];
        counted[2].timings = vec![("jobs.messages", ms(2))];
        counted[3].timings = vec![("frame.work", ms(1)), ("jobs.messages", ms(9))];
        let report = BenchmarkReport::new(&counted, &Totals::default(), None, ms(10));
        // 8, 6 (the work alone), 2 (no work) and 10 ms.
        assert_eq!(
            report.page,
            TimeSpread {
                mean: Duration::from_micros(6500),
                median: ms(6),
                percentile_95: ms(10),
                percentile_99: ms(10),
                max: ms(10),
            }
        );
        // The messages are not part of the work.
        assert_eq!((report.work.mean, report.work.max), (ms(3), ms(6)));
    }

    #[test]
    fn a_frame_without_work_counts_as_zero() {
        let mut counted = frames([10, 10, 10, 10]);
        counted[1].timings = vec![("frame.work", ms(8))];
        counted[2].timings = vec![("mesh", ms(9))];
        counted[3].timings = vec![("frame.work", ms(4))];
        let report = BenchmarkReport::new(&counted, &Totals::default(), None, ms(10));
        assert_eq!(
            report.work,
            TimeSpread {
                mean: ms(3),
                median: ms(0),
                percentile_95: ms(8),
                percentile_99: ms(8),
                max: ms(8),
            }
        );
    }

    /// Gives `run` a frame every 10 ms, each with the next of `jobs` as its
    /// `jobs.in_flight` (`None` for a frame that records none), and one more
    /// to close the last.
    fn load(run: &mut BenchmarkRun, jobs: &[Option<u64>]) {
        let gauges: Vec<_> = jobs.iter().map(|&jobs| (jobs, None)).collect();
        load_waiting(run, &gauges);
    }

    /// As [`load`], each frame also with a `chunks.waiting`.
    fn load_waiting(run: &mut BenchmarkRun, gauges: &[(Option<u64>, Option<u64>)]) {
        let mut metrics = Metrics::new();
        let mut now = Instant::now();
        for (tick, &(jobs, waiting)) in (1..).zip(gauges) {
            run.frame(now, Tick(tick), SIZE, &metrics).unwrap();
            if let Some(jobs) = jobs {
                metrics.gauge(JOBS_IN_FLIGHT, jobs);
            }
            if let Some(waiting) = waiting {
                metrics.gauge(CHUNKS_WAITING, waiting);
            }
            now += ms(10);
            metrics.end_frame(now);
        }
        let next = Tick(gauges.len() as u64 + 1);
        run.frame(now, next, SIZE, &metrics).unwrap();
    }

    #[test]
    fn a_game_whose_stage_fails_ends_the_run_with_its_fault() {
        use crate::Runner;
        use crate::module_game::tests::{fixture, options};
        // A stage of a linked game: one of a module gives the same fault.
        let started = |block| {
            let options = options(&[
                ("terrain", "1"),
                ("view", "0:7:0:4"),
                ("ball", "1"),
                ("ball_block", block),
            ]);
            let game = fixture::create(&options);
            let mut runner = Runner::new(game, TickRate::DEFAULT).unwrap();
            runner.step();
            runner.finish_loading();
            runner
        };
        let mut run = BenchmarkRun::new(&spec(0, 2));
        assert!(run.game_ran(started("fixture:stone").fault()).is_ok());
        let broken = started("unknown");
        let Err(RunError::Fault(fault)) = run.game_ran(broken.fault()) else {
            panic!("the run goes on");
        };
        assert!(matches!(&fault, GameFault::Stage { stage, .. } if stage == "fixture:ball"));

        // What was measured stays, whatever the game does while the window closes.
        load(&mut run, &[None, None]);
        assert!(run.report().is_some());
        assert!(run.game_ran(broken.fault()).is_ok());
    }

    #[test]
    fn the_world_has_loaded_at_the_first_frame_with_no_job_after_one_had_some() {
        // The first three frames are skipped ones: the time counts from the
        // first frame drawn all the same. The jobs that come after the world
        // loaded change nothing.
        let mut run = BenchmarkRun::new(&spec(3, 5));
        let jobs = [
            None,
            Some(0),
            Some(7),
            None,
            Some(2),
            Some(0),
            Some(3),
            Some(0),
        ];
        load(&mut run, &jobs);
        let report = run.report().expect("the run is over");
        // The sixth frame started 50 ms after the first.
        assert_eq!(report.loaded, Some(ms(50)));
    }

    #[test]
    fn the_world_has_not_loaded_while_chunks_wait_to_leave() {
        let mut run = BenchmarkRun::new(&spec(0, 4));
        let gauges = [(7, 3), (0, 5), (0, 1), (0, 0)].map(|(j, w)| (Some(j), Some(w)));
        load_waiting(&mut run, &gauges);
        let report = run.report().expect("the run is over");
        // The fourth frame started 30 ms after the first.
        assert_eq!(report.loaded, Some(ms(30)));
    }

    #[test]
    fn a_world_that_loads_within_the_skipped_ticks_has_its_loading_time() {
        // As the sandbox's benchmark does: it holds still, skipped, while the
        // world loads.
        let mut run = BenchmarkRun::new(&spec(3, 2));
        load(&mut run, &[Some(7), Some(0), None, None, None]);
        let report = run.report().expect("the run is over");
        assert_eq!(report.loaded, Some(ms(10)));
    }

    #[test]
    fn a_world_with_no_job_in_flight_or_still_loading_has_no_loading_time() {
        for jobs in [[None; 4], [Some(0); 4], [Some(0), Some(5), Some(5), None]] {
            let mut run = BenchmarkRun::new(&spec(0, 4));
            load(&mut run, &jobs);
            let report = run.report().expect("the run is over");
            assert_eq!(report.loaded, None, "{jobs:?}");
        }
    }

    #[test]
    fn frames_of_the_skipped_ticks_are_left_out() {
        let mut run = BenchmarkRun::new(&spec(2, 3));
        let mut now = Instant::now();
        // Each frame: the ticks run by the time it is drawn, and how long it
        // then takes. The long ones are those that must not count.
        let script = [
            (0, 500),
            (1, 400),
            (2, 300),
            (2, 300),
            (3, 4),
            (3, 5),
            (4, 6),
            (5, 7),
        ];
        for (tick, takes) in script {
            assert!(
                !run.frame(now, Tick(tick), SIZE, &Metrics::new()).unwrap(),
                "tick {tick}"
            );
            assert_eq!(run.report(), None);
            now += ms(takes);
        }
        // The next frame's start ends the last frame counted.
        assert!(run.frame(now, Tick(6), SIZE, &Metrics::new()).unwrap());
        let report = run.report().expect("the run is over");
        assert_eq!(report.frames, 4);
        assert_eq!(report.max, ms(7));
        assert_eq!(report.over_budget, 0);
        assert_eq!(report.slowest[0].tick, Tick(5));

        // What comes after the end changes nothing.
        assert!(
            run.frame(now + ms(900), Tick(9), (1, 1), &Metrics::new())
                .unwrap()
        );
        assert!(run.window_changed((1, 1), true).is_ok());
        assert_eq!(run.report(), Some(report));
    }

    #[test]
    fn a_frame_is_given_its_own_timings_longest_first() {
        const SIM: Metric = Metric::new("sim");
        const MESH: Metric = Metric::new("mesh");
        let mut run = BenchmarkRun::new(&spec(0, 2));
        let mut metrics = Metrics::new();
        let start = Instant::now();
        assert!(!run.frame(start, Tick(1), SIZE, &metrics).unwrap());
        metrics.record(MESH, ms(1));
        metrics.record(SIM, ms(3));
        metrics.end_frame(start + ms(4));

        // The loop records `frame` before it hands the frame over.
        metrics.record(FRAME, ms(5));
        let second = start + ms(5);
        assert!(!run.frame(second, Tick(2), SIZE, &metrics).unwrap());
        metrics.record(MESH, ms(6));
        metrics.end_frame(second + ms(6));

        metrics.record(FRAME, ms(7));
        assert!(run.frame(second + ms(7), Tick(3), SIZE, &metrics).unwrap());
        let report = run.report().expect("the run is over");
        assert_eq!(report.slowest[0].time, ms(7));
        // Neither `sim`, of the frame before, nor `frame`.
        assert_eq!(report.slowest[0].timings, [("mesh", ms(6))]);
        assert_eq!(report.slowest[1].timings, [("sim", ms(3)), ("mesh", ms(1))]);
    }

    #[test]
    fn every_metric_is_averaged_over_the_counted_frames() {
        const SIM: Metric = Metric::new("sim");
        const MESH: Metric = Metric::new("mesh");
        const TRIANGLES: Metric = Metric::new("render.triangles");
        const CHUNKS: Metric = Metric::new("render.chunks");
        let mut run = BenchmarkRun::new(&spec(1, 3));
        let mut metrics = Metrics::new();
        let mut now = Instant::now();
        // What each frame records, with the ticks run when it is drawn. The
        // first is drawn within the skipped ticks.
        let script: [(u64, &[_], &[_]); 4] = [
            (1, &[(SIM, ms(900)), (MESH, ms(900))], &[(CHUNKS, 900)]),
            (2, &[(SIM, ms(3))], &[(TRIANGLES, 10), (CHUNKS, 1)]),
            (3, &[(SIM, ms(4)), (MESH, ms(6))], &[(CHUNKS, 2)]),
            (4, &[(SIM, ms(5))], &[(TRIANGLES, 1), (CHUNKS, 2)]),
        ];
        for (tick, timings, gauges) in script {
            assert!(!run.frame(now, Tick(tick), SIZE, &metrics).unwrap());
            for &(metric, time) in timings {
                metrics.record(metric, time);
            }
            for &(metric, value) in gauges {
                metrics.gauge(metric, value);
            }
            now += ms(10);
            metrics.end_frame(now);
            // Recorded by the loop before it hands the next frame over.
            metrics.record(FRAME, ms(10));
        }
        assert!(run.frame(now, Tick(5), SIZE, &metrics).unwrap());
        let report = run.report().expect("the run is over");
        assert_eq!(report.frames, 3);
        // `mesh` was in one frame of the three, and counts zero in the others.
        assert_eq!(report.timings, [("mesh", ms(2)), ("sim", ms(4))]);
        assert_eq!(
            report.gauges,
            [
                ("render.chunks", 5.0 / 3.0),
                ("render.triangles", 11.0 / 3.0)
            ]
        );
    }

    #[test]
    fn the_longest_of_each_timing_and_the_frames_that_recorded_it() {
        let mut totals = Totals::default();
        for (mesh, render) in [(3, Some(1)), (12, None), (5, Some(2))] {
            let mut timings = vec![("mesh.swap", ms(mesh))];
            timings.extend(render.map(|time| ("render", ms(time))));
            totals.add(&timings, [], &[("gpu.scene", ms(9))]);
        }
        let report = BenchmarkReport::new(&frames([4, 4, 4]), &totals, None, ms(16));
        let longest = |name, time, frames| LongestTime {
            name,
            time: ms(time),
            frames,
        };
        // The GPU's times are not among them.
        assert_eq!(
            report.longest,
            [longest("mesh.swap", 12, 3), longest("render", 2, 2)]
        );
    }

    #[test]
    fn gpu_times_are_averaged_over_the_frames_that_have_them_and_left_out_of_the_slowest() {
        const SIM: Metric = Metric::new("sim");
        const SCENE: Metric = Metric::new("gpu.scene");
        const UI: Metric = Metric::new("gpu.ui");
        let mut run = BenchmarkRun::new(&spec(0, 4));
        let mut metrics = Metrics::new();
        let mut now = Instant::now();
        // What each of the four frames records.
        let script: [&[_]; 4] = [
            &[(SIM, ms(1))],
            &[(SIM, ms(1)), (SCENE, ms(30)), (UI, ms(1))],
            &[(SIM, ms(1))],
            &[(SIM, ms(1)), (SCENE, ms(10))],
        ];
        for (tick, timings) in (1..).zip(script) {
            assert!(!run.frame(now, Tick(tick), SIZE, &metrics).unwrap());
            for &(metric, time) in timings {
                metrics.record(metric, time);
            }
            now += ms(5);
            metrics.end_frame(now);
        }
        assert!(run.frame(now, Tick(5), SIZE, &metrics).unwrap());
        let report = run.report().expect("the run is over");
        assert_eq!(
            report.gpu,
            [
                GpuAverage {
                    name: "gpu.scene",
                    mean: ms(20),
                    frames: 2,
                },
                GpuAverage {
                    name: "gpu.ui",
                    mean: ms(1),
                    frames: 1,
                },
            ]
        );
        assert_eq!(report.timings, [("sim", ms(1))]);
        for frame in &report.slowest {
            assert_eq!(frame.timings, [("sim", ms(1))]);
        }
    }

    #[test]
    fn the_window_must_have_the_size_when_the_skipped_ticks_end() {
        let mut run = BenchmarkRun::new(&spec(2, 3));
        let now = Instant::now();
        let small = (1280, 720);
        // Before that the window may be anything, hidden too.
        assert!(!run.frame(now, Tick(1), small, &Metrics::new()).unwrap());
        assert!(run.window_changed((0, 0), true).is_ok());
        match run.frame(now + ms(5), Tick(2), small, &Metrics::new()) {
            Err(RunError::WindowSize { wanted, actual }) => {
                assert_eq!((wanted, actual), (SIZE, small));
            }
            other => panic!("expected WindowSize, got {other:?}"),
        }
        assert_eq!(run.report(), None);
    }

    #[test]
    fn a_window_hidden_or_resized_while_measuring_interrupts() {
        let mut run = BenchmarkRun::new(&spec(2, 3));
        assert!(
            !run.frame(Instant::now(), Tick(2), SIZE, &Metrics::new())
                .unwrap()
        );
        assert!(run.window_changed(SIZE, false).is_ok());
        for (window, hidden) in [(SIZE, true), ((1920, 1079), false), ((0, 0), false)] {
            assert!(matches!(
                run.window_changed(window, hidden),
                Err(RunError::Interrupted)
            ));
        }
    }

    #[test]
    fn the_reports_text() {
        let budget = Duration::from_micros(16_700);
        let mut frames = frames([4, 20, 5]);
        frames[1].timings = vec![("frame.work", ms(19)), ("mesh", ms(12))];
        frames[2].timings = vec![("jobs.messages", ms(2))];
        let mut totals = Totals::default();
        totals.add(
            &[("render.scene", Duration::from_micros(318))],
            [("render.chunks", 2000)],
            &[("gpu.scene", Duration::from_micros(106))],
        );
        totals.add(&[("mesh", ms(12))], [("render.chunks", 2)], &[]);
        let loaded = Some(Duration::from_millis(4530));
        let report = BenchmarkReport::new(&frames, &totals, loaded, budget);
        assert_eq!(
            report.to_string(),
            "frames: 3\n\
             mean: 9.67 ms\n\
             median: 5.00 ms\n\
             99th percentile: 20.00 ms\n\
             maximum: 20.00 ms\n\
             over 16.70 ms: 1\n\
             work mean: 6.33 ms\n\
             work median: 0.00 ms\n\
             work 95th percentile: 19.00 ms\n\
             work 99th percentile: 19.00 ms\n\
             work maximum: 19.00 ms\n\
             page mean: 7.00 ms\n\
             page median: 2.00 ms\n\
             page 95th percentile: 19.00 ms\n\
             page 99th percentile: 19.00 ms\n\
             page maximum: 19.00 ms\n\
             loaded: 4.53 s\n\
             average per frame:\n  \
             mesh 4.0000 ms\n  \
             render.scene 0.1060 ms\n  \
             render.chunks 667.33\n\
             longest, and in how many frames:\n  \
             mesh 12.0000 ms in 1 frames\n  \
             render.scene 0.3180 ms in 1 frames\n\
             average on the GPU:\n  \
             gpu.scene 0.1060 ms over 1 frames\n\
             slowest:\n  \
             20.00 ms at tick 2: frame.work 19.00 ms, mesh 12.00 ms\n  \
             5.00 ms at tick 3: jobs.messages 2.00 ms\n  \
             4.00 ms at tick 1"
        );

        // A run whose world never loaded has no line for it.
        let unloaded = BenchmarkReport::new(&frames, &totals, None, budget);
        assert!(!unloaded.to_string().contains("loaded"));
    }
}
