//! The metrics' side of the panel: the frame rate, the tick, the large graph of
//! the chosen metric, its worst frames and the picked one on top, and under
//! them, scrolling, a row per metric with a small graph.
//!
//! A press on a bar of the large graph, or on one of the worst values, picks a
//! frame and freezes. It is looked up in the picture the panel last drew
//! ([`Snapshot`]), that is, in the bars that were on the screen.

use std::time::Duration;

use hive_diagnostics::{Metric, Quality, Settings, SettingsVisitor, Slider};
use hive_render::egui::{self, Pos2, Response, RichText, Sense};

use super::super::edits::{Set, SetNumbers};
use super::super::readings::{self, Kind, Numbers, Readings, Row};
use super::{FRAME, OVER_BUDGET, Snapshot, View, graph, scrolled};
use crate::TickRate;

/// What stands before the name of a metric that is a part of a group.
const PART_INDENT: &str = "  ";

/// What stands in place of a number that was never read.
pub(super) const NO_NUMBER: &str = "-";

/// What the metrics' side remembers: the metric of the large graph and what is
/// frozen.
#[derive(Clone, Copy, Debug)]
pub(super) struct State {
    /// The metric of the large graph.
    pub(super) chosen: (Metric, Kind),
    /// The panel shows the picture it drew when it was frozen.
    pub(super) frozen: bool,
    /// The number of the picked frame, only while frozen.
    pub(super) picked: Option<u64>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            chosen: (FRAME, Kind::Timing),
            frozen: false,
            picked: None,
        }
    }
}

/// Draws what stays on top, then the rows under it. `view` is what is shown, the
/// live readings or the frozen ones, and `drawn` what the last run showed, in
/// which a press is looked up. `other` is the set of values not in force and
/// its numbers, if there is one.
pub(super) fn show(
    ui: &mut egui::Ui,
    view: View<'_>,
    drawn: Option<&Snapshot>,
    state: &mut State,
    tick_rate: TickRate,
    budgets: &Budgets,
    other: Option<(Set, &SetNumbers)>,
) {
    let readings = view.readings;
    // As of the start of the run: a press in it shows in the next one.
    let frozen = state.frozen;
    let picked = state.picked.filter(|_| frozen);
    header(ui, view, tick_rate, state);

    let chosen = readings.row(state.chosen.0, state.chosen.1);
    let budget = chosen.and_then(|row| budgets.of_row(row));
    let of = chosen.map(|row| graph::Of {
        readings,
        row,
        budget,
    });
    ui.label(match of {
        Some(of) => format!(
            "{}, up to {}",
            of.row.metric.name(),
            top_text(of.row, budget)
        ),
        None => state.chosen.0.name().to_owned(),
    });
    let response = graph::large(ui, of, picked);
    if let Some(at) = pressed(ui, &response) {
        pick(state, drawn, |readings, row| {
            graph::frame_under(readings, response.rect, at.x)
                .filter(|&number| readings.value(row, number).is_some())
        });
    }
    worst_frames(ui, readings, chosen, drawn, state);
    ui.label(picked_line(readings, frozen, picked));
    ui.separator();
    scrolled(ui, "rows", |ui| {
        metrics_table(ui, readings, picked, budgets, other, state);
    });
}

/// The frames per second and the tick, and the button that freezes or resumes.
fn header(ui: &mut egui::Ui, view: View<'_>, tick_rate: TickRate, state: &mut State) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            frame_summary(ui, view.readings);
            ui.label(format!("tick {} at {} Hz", view.tick.0, tick_rate.hz()));
        });
        // At the right edge, where no text that changes length pushes it.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            let label = if state.frozen { "resume" } else { "freeze" };
            if ui.button(label).clicked() {
                state.frozen = !state.frozen;
                state.picked = None;
            }
        });
    });
}

/// Where the pointer pressed `response` in this run, if it did. A press and not
/// a click: by the release the bars have moved.
fn pressed(ui: &egui::Ui, response: &Response) -> Option<Pos2> {
    let at = ui.input(|input| {
        let pointer = &input.pointer;
        pointer
            .primary_pressed()
            .then(|| pointer.interact_pos())
            .flatten()
    })?;
    response.contains_pointer().then_some(at)
}

/// Picks the frame that `number` finds in what was on the screen, and freezes.
/// Nothing for the GPU's metrics, whose bars are not of the frames they stand
/// at, or if `number` finds none.
fn pick(
    state: &mut State,
    drawn: Option<&Snapshot>,
    number: impl FnOnce(&Readings, &Row) -> Option<u64>,
) {
    let Some(drawn) = drawn else { return };
    let (metric, kind) = state.chosen;
    let Some(row) = drawn.readings.row(metric, kind) else {
        return;
    };
    if !row.is_of_its_frame() {
        return;
    }
    if let Some(number) = number(&drawn.readings, row) {
        state.frozen = true;
        state.picked = Some(number);
    }
}

/// The largest values of the chosen metric's history, a button each, always
/// three of them, however few the frames.
fn worst_frames(
    ui: &mut egui::Ui,
    readings: &Readings,
    chosen: Option<&Row>,
    drawn: Option<&Snapshot>,
    state: &mut State,
) {
    let worst = chosen.map(|row| readings.worst(row)).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label(RichText::new("worst").weak());
        for (index, held) in worst.into_iter().enumerate() {
            let text = match (held, chosen) {
                (Some((_, value)), Some(row)) => value_text(row.kind, value),
                _ => NO_NUMBER.to_owned(),
            };
            let response = ui.button(RichText::new(number(&text)).monospace());
            if pressed(ui, &response).is_some() {
                pick(state, drawn, |readings, row| {
                    readings.worst(row)[index].map(|(number, _)| number)
                });
            }
        }
    });
}

/// The line, always there, that says what is frozen.
fn picked_line(readings: &Readings, frozen: bool, picked: Option<u64>) -> String {
    let Some(picked) = picked else {
        return if frozen {
            "frozen: press a bar to pick a frame".to_owned()
        } else {
            "press a bar to pick a frame".to_owned()
        };
    };
    let before = readings.taken().saturating_sub(picked + 1);
    let frame = readings
        .row(FRAME, Kind::Timing)
        .and_then(|row| readings.value(row, picked))
        .map_or_else(|| NO_NUMBER.to_owned(), |ms| value_text(Kind::Timing, ms));
    format!("{before} frames before the last: frame {frame} ms")
}

/// One value of a history, as the columns write it.
fn value_text(kind: Kind, value: f32) -> String {
    match kind {
        Kind::Timing => format!("{value:.3}"),
        Kind::Gauge => format!("{value:.0}"),
    }
}

/// The value the top of the large graph of `row` stands for, with its unit and
/// no trailing zeros.
fn top_text(row: &Row, budget: Option<Duration>) -> String {
    let top = format!("{:.3}", row.scale(budget));
    let top = top.trim_end_matches('0').trim_end_matches('.');
    match row.kind {
        Kind::Timing => format!("{top} ms"),
        Kind::Gauge => top.to_owned(),
    }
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
/// offers, and leaves room for the small graph in the window. A fixed width
/// keeps the columns from changing size: egui sizes a grid's columns from the
/// frame before, so a value that grew in this frame used to overflow into its
/// neighbour.
const NUMBER_WIDTH: usize = 7;

/// The head of the first number column while no frame is picked. It is the
/// widest text of that column, so the head of a picked frame is padded to it:
/// a pick then moves nothing.
const LIVE_HEAD: &str = "mean/last";

/// The space between the columns of the metrics table, in points: half of
/// egui's, or the small graph would not fit in the window.
const COLUMN_GAP: f32 = 4.0;

/// One table of the metrics, a row per row of the readings in their order.
/// Each group, the first segment of the names, starts with its head: the
/// metric of that name if there is one, else the name alone. The parts are
/// under it, indented, by their last segment. A timing shows its mean and
/// maximum in milliseconds, red when the mean is over its budget; a gauge its
/// last value and maximum; an idle row is grey. The numbers are monospace and
/// right-aligned in [`NUMBER_WIDTH`] characters. Each metric has its small
/// graph, and a click on its row chooses it for the large one. With a `picked`
/// frame the first column shows that frame's values and the second is empty.
/// With an `other` set of values the second column is instead, under its name,
/// the numbers it was left with, `-` in a row it has none for.
fn metrics_table(
    ui: &mut egui::Ui,
    readings: &Readings,
    picked: Option<u64>,
    budgets: &Budgets,
    other: Option<(Set, &SetNumbers)>,
    state: &mut State,
) {
    let spacing = [COLUMN_GAP, ui.spacing().item_spacing.y];
    let grid = egui::Grid::new("metrics").striped(true).spacing(spacing);
    grid.show(ui, |ui| {
        let [name, first, second] = match picked {
            Some(_) => ["ms", "picked", ""],
            None => ["ms", LIVE_HEAD, other.map_or("max", |(set, _)| set.name())],
        };
        ui.label(RichText::new(name).weak());
        let first = format!("{first:>width$}", width = LIVE_HEAD.len());
        ui.label(RichText::new(first).monospace().weak());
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
            let other = other.map(|(_, numbers)| numbers);
            if metric_row(ui, readings, row, picked, budgets, other).clicked() {
                state.chosen = (row.metric, row.kind);
            }
        }
    });
}

/// The cells of one metric: its name, its two numbers and its small graph.
/// Returns the row's response, which senses a click anywhere in it.
///
/// With a `picked` frame the row shows what that frame recorded, grey with `-`
/// if nothing, as for every metric of the GPU.
fn metric_row(
    ui: &mut egui::Ui,
    readings: &Readings,
    row: &Row,
    picked: Option<u64>,
    budgets: &Budgets,
    other: Option<&SetNumbers>,
) -> Response {
    let full = row.metric.name();
    let name = match full.rsplit_once('.') {
        Some((_, part)) => format!("{PART_INDENT}{part}"),
        None => full.to_owned(),
    };
    let budget = budgets.of_row(row);
    let (first, second, over, grey) = if let Some(frame) = picked {
        let value = readings.value(row, frame);
        match value.filter(|_| row.is_of_its_frame()) {
            Some(value) => {
                let over = budget.is_some_and(|b| value > readings::milliseconds(b));
                (value_text(row.kind, value), String::new(), over, false)
            }
            None => (NO_NUMBER.to_owned(), String::new(), false, true),
        }
    } else {
        let (first, second, over) = match row.shown {
            Some(Numbers::Timing { mean, max }) => {
                let over = budget.is_some_and(|budget| mean > budget);
                (millis(mean), millis(max), over)
            }
            Some(Numbers::Gauge { last, max }) => (last.to_string(), max.to_string(), false),
            None => (NO_NUMBER.to_owned(), NO_NUMBER.to_owned(), false),
        };
        let second = match other {
            Some(numbers) => numbers
                .get(row.metric, row.kind)
                .map_or_else(|| NO_NUMBER.to_owned(), first_column),
            None => second,
        };
        (first, second, over, row.idle)
    };
    let weak = ui.visuals().weak_text_color();
    let height = ui.text_style_height(&egui::TextStyle::Monospace);
    let cells = [name, number(&first), number(&second)].map(|text| {
        let text = RichText::new(text).monospace();
        ui.label(if grey {
            text.color(weak)
        } else if over {
            text.color(OVER_BUDGET)
        } else {
            text
        })
    });
    let of = graph::Of {
        readings,
        row,
        budget,
    };
    let graph = graph::small(ui, of, height);
    ui.end_row();
    let whole = cells
        .iter()
        .fold(graph.rect, |rect, cell| rect.union(cell.rect));
    // Over the labels, which would otherwise take the click to select text.
    ui.interact(
        whole,
        ui.scope_id().with(("row", full, row.kind)),
        Sense::click(),
    )
}

/// The number of the first column: a timing's mean, a gauge's last value.
fn first_column(numbers: Numbers) -> String {
    match numbers {
        Numbers::Timing { mean, .. } => millis(mean),
        Numbers::Gauge { last, .. } => last.to_string(),
    }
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

    /// The budget of the metric of `row`: only a time has one.
    fn of_row(&self, row: &Row) -> Option<Duration> {
        self.of(row.metric).filter(|_| row.kind == Kind::Timing)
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
