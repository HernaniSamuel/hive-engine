//! The graphs of the metrics' histories: a small one in each row and the large
//! one of the chosen metric.
//!
//! Each graph is one [`egui::Mesh`] of rectangles: the background, a bar per
//! value and, on the large one, the mean and the budget as lines. A graph out of
//! view makes none.

use std::time::Duration;

use hive_render::egui::{self, Color32, Mesh, Rect, Response, Sense, Shape, pos2, vec2};

use super::super::readings::{self, HISTORY, Numbers, Readings, Row};
use super::OVER_BUDGET;

/// The large graph's width in points: it fits in the metrics' window.
const WIDTH: f32 = 300.0;

/// The width of a bar of the large graph, in points: [`HISTORY`] of them fill
/// [`WIDTH`].
const BAR_WIDTH: f32 = WIDTH / HISTORY as f32;

/// The large graph's height, in points: a millisecond of the scale of `frame`
/// (33.4 ms) is about 2 points.
const HEIGHT: f32 = 64.0;

/// How many frames a bar of a small graph is the largest of (the M18b plan).
const GROUP: u64 = 4;

/// The bars of a small graph: [`HISTORY`] frames in groups of [`GROUP`].
const SMALL_BARS: u64 = HISTORY as u64 / GROUP;

/// A small graph's width in points: a point per bar.
pub(super) const SMALL_WIDTH: f32 = SMALL_BARS as f32;

/// How far over the budget a value must be for its bar to be red: with vsync at
/// 60 Hz, frame times vary around the budget itself.
const BAR_MARGIN: Duration = Duration::from_millis(1);

/// The height of a line across a graph, in points.
const LINE_HEIGHT: f32 = 1.0;

/// A graph's background.
pub(super) const BACKGROUND: Color32 = Color32::from_rgb(16, 16, 16);

/// A bar that is not red.
pub(super) const BAR: Color32 = Color32::from_rgb(112, 160, 112);

/// The bar of the picked frame.
pub(super) const PICKED: Color32 = Color32::WHITE;

/// The budget's line, unlike both colors of the bars.
pub(super) const BUDGET_LINE: Color32 = Color32::from_rgb(255, 208, 64);

/// The line of the mean of the last second.
pub(super) const MEAN_LINE: Color32 = Color32::from_rgb(112, 176, 255);

/// What a graph is drawn from: a row of `readings`, and the budget of its
/// metric, if it has one.
#[derive(Clone, Copy)]
pub(super) struct Of<'a> {
    pub(super) readings: &'a Readings,
    pub(super) row: &'a Row,
    pub(super) budget: Option<Duration>,
}

impl Of<'_> {
    fn color(self, value: f32) -> Color32 {
        let over = self.budget.is_some_and(|budget| {
            value > readings::milliseconds(budget.saturating_add(BAR_MARGIN))
        });
        if over { OVER_BUDGET } else { BAR }
    }

    /// The height of `value` in `area`, cut at the top of the graph.
    fn y(self, area: Rect, value: f32) -> f32 {
        let part = (value / self.row.scale(self.budget)).min(1.0);
        area.bottom() - part * area.height()
    }

    /// A bar of `value` from the bottom of `area`, `left` of it, `width` wide.
    fn bar(self, mesh: &mut Mesh, area: Rect, (left, width): (f32, f32), value: f32, c: Color32) {
        let bar = Rect::from_min_max(
            pos2(left, self.y(area, value)),
            pos2(left + width, area.bottom()),
        );
        mesh.add_colored_rect(bar, c);
    }
}

/// The large graph of `of`, the newest frame at the right edge: a bar per frame
/// of the history, the mean of the last second and the budget as lines. The bar
/// of the frame `picked` is [`PICKED`], unless the row's values are not of the
/// frames they stand at. Without `of` (the chosen metric has no row) only the
/// background is drawn. Senses the pointer.
pub(super) fn large(ui: &mut egui::Ui, of: Option<Of<'_>>, picked: Option<u64>) -> Response {
    let (area, response) = ui.allocate_exact_size(vec2(WIDTH, HEIGHT), Sense::click());
    if !ui.is_rect_visible(area) {
        return response;
    }
    let mut mesh = Mesh::default();
    mesh.add_colored_rect(area, BACKGROUND);
    if let Some(of) = of {
        // A late value at the picked frame's column is not that frame's.
        let picked = picked.filter(|_| of.row.is_of_its_frame());
        for column in 0..HISTORY {
            let Some(number) = frame_at(of.readings, column) else {
                continue;
            };
            let Some(value) = of.readings.value(of.row, number) else {
                continue;
            };
            let color = if picked == Some(number) {
                PICKED
            } else {
                of.color(value)
            };
            let left = area.left() + column as f32 * BAR_WIDTH;
            of.bar(&mut mesh, area, (left, BAR_WIDTH), value, color);
        }
        let mean = match of.row.shown {
            Some(Numbers::Timing { mean, .. }) if !of.row.idle => Some(mean),
            _ => None,
        };
        for (time, color) in [(mean, MEAN_LINE), (of.budget, BUDGET_LINE)] {
            let Some(time) = time else { continue };
            // Within the graph even at its top or bottom.
            let y = of.y(area, readings::milliseconds(time)) - LINE_HEIGHT / 2.0;
            let y = y.clamp(area.top(), area.bottom() - LINE_HEIGHT);
            let line = Rect::from_min_size(pos2(area.left(), y), vec2(area.width(), LINE_HEIGHT));
            mesh.add_colored_rect(line, color);
        }
    }
    ui.painter().add(Shape::mesh(mesh));
    response
}

/// The number of the frame whose bar is `column` of the large graph of
/// `readings`, from the left; `None` before the first frame taken.
fn frame_at(readings: &Readings, column: usize) -> Option<u64> {
    (readings.taken() + column as u64).checked_sub(HISTORY as u64)
}

/// The number of the frame whose column of the large graph in `area` holds the
/// screen position `x`.
pub(super) fn frame_under(readings: &Readings, area: Rect, x: f32) -> Option<u64> {
    let column = ((x - area.left()) / BAR_WIDTH).floor().max(0.0) as usize;
    frame_at(readings, column.min(HISTORY - 1))
}

/// The small graph of `of`, `height` tall: a bar per group of 4 frames, the
/// largest of them. The frames are grouped by their numbers, so that a bar
/// keeps its height as it moves left; the newest group may not be full yet.
pub(super) fn small(ui: &mut egui::Ui, of: Of<'_>, height: f32) -> Response {
    let (area, response) = ui.allocate_exact_size(vec2(SMALL_WIDTH, height), Sense::hover());
    if !ui.is_rect_visible(area) {
        return response;
    }
    let mut mesh = Mesh::default();
    mesh.add_colored_rect(area, BACKGROUND);
    let newest = of.readings.taken().saturating_sub(1) / GROUP;
    for bar in 0..SMALL_BARS {
        let Some(group) = (newest + bar + 1).checked_sub(SMALL_BARS) else {
            continue;
        };
        let largest = (group * GROUP..(group + 1) * GROUP)
            .filter_map(|number| of.readings.value(of.row, number))
            .reduce(f32::max);
        if let Some(value) = largest {
            let left = area.left() + bar as f32;
            of.bar(&mut mesh, area, (left, 1.0), value, of.color(value));
        }
    }
    ui.painter().add(Shape::mesh(mesh));
    response
}
