//! `hive-diagnostics`, the foundation every other crate can use to say how long
//! it took and what it can be tuned to: metric names, a stopwatch, per-frame
//! statistics, and the quality-settings pattern.
//!
//! This crate implements contract 5 of `docs/ARCHITECTURE.md` (metrics) and
//! ADR 0008, and the types of contract 4 (quality settings). It is layer 0, so
//! it depends on no HIVE crate.
//!
//! # What it does
//!
//! - [`Metric`]: the stable name of a metric (`render.ui`), checked by a
//!   `const fn`, so a bad name in a `const` does not compile.
//! - [`Stopwatch`]: time since a start, on desktop and on the web alike
//!   ([`Instant`] is `web-time`'s).
//! - [`Metrics`]: a recorder the caller passes around. [`Metrics::record`]
//!   adds a time to the open frame, [`Metrics::gauge`] sets a count,
//!   [`Metrics::end_frame`] closes the frame, and [`Metrics::timings`] and
//!   [`Metrics::gauges`] give the mean and maximum of each name over the last
//!   second ([`TimingStats`], [`GaugeStats`]).
//! - [`Settings`], [`SettingsVisitor`], [`Slider`] and [`Quality`]: the pattern
//!   a crate follows to expose its quality levels, numbers and time budgets. The
//!   crate's settings struct lists its fields to a visitor; whoever draws them
//!   (the debug panel) implements the visitor, so no crate knows the UI.
//!
//! # What it deliberately does not do
//!
//! - No global or thread-local recorder: whoever records receives a
//!   `&mut Metrics`, so a test builds one and reads it back (ADR 0008).
//!   A job on a worker thread records nothing: `hive-jobs` measures its time,
//!   and whoever takes the result records it (ADR 0020).
//! - No clock of its own: `end_frame` takes the instant, so tests drive time
//!   exactly. Only [`Stopwatch`] reads the clock.
//! - No timeline, flame graph or GPU timing of its own: the renderer times its
//!   passes on the GPU and records them like any other time (ADR 0041).
//!
//! # Invariants
//!
//! - A metric name is `[a-z0-9_]+` segments joined by single dots.
//! - The window holds the frames closed strictly less than one second before
//!   the newest, and at most the newest 1024. A metric's statistics count only
//!   the frames in which it was recorded; a frame that did not record it is
//!   not a zero.
//! - Memory is bounded: a metric keeps at most 1024 samples, and once its
//!   storage has grown to the window's size a frame allocates nothing.

mod metric;
mod metrics;
mod settings;

pub use metric::Metric;
pub use metrics::{GaugeStats, Metrics, Stopwatch, TimingStats};
pub use settings::{Quality, Settings, SettingsVisitor, Slider};
pub use web_time::Instant;
