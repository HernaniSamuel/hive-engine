//! The metrics' side of the panel: the frame rate, the tick and the graph on
//! top, and under them, scrolling, a row per metric.

use std::time::Duration;

use hive_diagnostics::{Metric, Quality, Settings, SettingsVisitor, Slider};
use hive_render::egui::{self, RichText};

use super::super::readings::{Kind, Numbers, Readings, Row};
use super::{FRAME, OVER_BUDGET, PanelData, graph, scrolled};

/// What stands before the name of a metric that is a part of a group.
const PART_INDENT: &str = "  ";

/// What stands in place of a number that was never read.
pub(super) const NO_NUMBER: &str = "-";

/// Draws what stays on top, then the rows under it.
pub(super) fn show(ui: &mut egui::Ui, data: &PanelData<'_, '_, '_>, budgets: &Budgets) {
    frame_summary(ui, data.readings);
    ui.label(format!(
        "tick {} at {} Hz",
        data.tick.0,
        data.tick_rate.hz()
    ));
    graph::frame_graph(ui, data.history, budgets.of(FRAME));
    ui.separator();
    scrolled(ui, "rows", |ui| metrics_table(ui, data.readings, budgets));
}

/// The frame rate, from the mean of the `frame` metric.
fn frame_summary(ui: &mut egui::Ui, readings: &Readings) {
    let frame = readings.row(FRAME, Kind::Timing).and_then(|row| row.shown);
    match frame {
        Some(Numbers::Timing { mean, .. }) if !mean.is_zero() => {
            ui.label(format!("{:.0} FPS", 1.0 / mean.as_secs_f64()));
        }
        // The first frame of a window, or of a screenshot with one tick, has
        // no predecessor to measure from.
        _ => {
            ui.label("FPS: no frame time yet");
        }
    }
}

/// The width, in characters, of every number column of the metrics table:
/// `999.999` (ms) fits, the longest time under the largest budget the panel
/// offers. A fixed width keeps the columns from changing size: egui sizes a
/// grid's columns from the frame before, so a value that grew in this frame
/// used to overflow into its neighbour.
const NUMBER_WIDTH: usize = 10;

/// One table of the metrics, a row per row of the readings in their order.
/// Each group, the first segment of the names, starts with its head: the
/// metric of that name if there is one, else the name alone. The parts are
/// under it, indented, by their last segment. A timing shows its mean and
/// maximum in milliseconds, red when the mean is over its budget; a gauge its
/// last value and maximum; an idle row is grey. The numbers are monospace and
/// right-aligned in [`NUMBER_WIDTH`] characters.
fn metrics_table(ui: &mut egui::Ui, readings: &Readings, budgets: &Budgets) {
    egui::Grid::new("metrics").striped(true).show(ui, |ui| {
        let [name, first, second] = ["ms", "mean/last", "max"];
        ui.label(RichText::new(name).weak());
        ui.label(RichText::new(number(first)).monospace().weak());
        ui.label(RichText::new(number(second)).monospace().weak());
        ui.end_row();
        let mut group = "";
        for row in readings.rows() {
            if row.group() != group {
                group = row.group();
                if row.metric.name() != group {
                    ui.label(RichText::new(group).monospace());
                    ui.end_row();
                }
            }
            metric_row(ui, row, budgets);
        }
    });
}

/// The cells of one metric: its name, then its two numbers.
fn metric_row(ui: &mut egui::Ui, row: &Row, budgets: &Budgets) {
    let name = row.metric.name();
    let name = match name.rsplit_once('.') {
        Some((_, part)) => format!("{PART_INDENT}{part}"),
        None => name.to_owned(),
    };
    let (first, second, over) = match row.shown {
        Some(Numbers::Timing { mean, max }) => {
            (millis(mean), millis(max), budgets.over(row.metric, mean))
        }
        Some(Numbers::Gauge { last, max }) => (last.to_string(), max.to_string(), false),
        None => (NO_NUMBER.to_owned(), NO_NUMBER.to_owned(), false),
    };
    let grey = ui.visuals().weak_text_color();
    for text in [name, number(&first), number(&second)] {
        let text = RichText::new(text).monospace();
        ui.label(if row.idle {
            text.color(grey)
        } else if over {
            text.color(OVER_BUDGET)
        } else {
            text
        });
    }
    ui.end_row();
}

/// `text` right-aligned in a number column.
fn number(text: &str) -> String {
    format!("{text:>NUMBER_WIDTH$}")
}

/// A time in milliseconds with three decimals (microseconds), without the
/// unit, which the table's head says once.
fn millis(time: Duration) -> String {
    format!("{:.3}", time.as_secs_f64() * 1000.0)
}

/// The budgets that the settings declare, by metric.
#[derive(Default)]
pub(super) struct Budgets(pub(super) Vec<(Metric, Duration)>);

impl Budgets {
    /// The budget of `metric`, if a setting declares one.
    pub(super) fn of(&self, metric: Metric) -> Option<Duration> {
        self.0
            .iter()
            .find(|&&(budgeted, _)| budgeted == metric)
            .map(|&(_, limit)| limit)
    }

    /// Whether `mean` exceeds the budget of `metric`, if it has one.
    fn over(&self, metric: Metric, mean: Duration) -> bool {
        self.0
            .iter()
            .any(|&(budgeted, limit)| budgeted == metric && mean > limit)
    }
}

impl Budgets {
    /// The budgets that `groups` declare. The table that marks them is not
    /// drawn with the settings that hold them, so they are read on their own.
    pub(super) fn read(groups: &mut [&mut dyn Settings]) -> Self {
        let mut budgets = Self::default();
        for group in groups {
            group.visit(&mut budgets);
        }
        budgets
    }
}

impl SettingsVisitor for Budgets {
    fn toggle(&mut self, _: &'static str, _: &mut bool) {}

    fn quality(&mut self, _: &'static str, _: &mut Quality) {}

    fn budget(&mut self, metric: Metric, value: &mut Duration) {
        self.0.push((metric, *value));
    }

    fn choice(&mut self, _: &'static str, _: &'static [&'static str], _: &mut usize) {}

    fn slider(&mut self, _: &Slider, _: &mut f32) {}
}
