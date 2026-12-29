//! The graph of the last frame times, over the rows of the metrics.

use std::time::Duration;

use hive_render::egui::{self, Color32, Rect, Sense, Stroke, pos2, vec2};

use super::super::history::{FRAMES, FrameHistory};
use super::OVER_BUDGET;

/// The graph's width in points: it fits in the metrics' window.
const WIDTH: f32 = 300.0;

/// A bar's width, in points: all [`FRAMES`] bars then fill [`WIDTH`].
const BAR_WIDTH: f32 = WIDTH / FRAMES as f32;

/// The graph's height, in points: a millisecond is about 2 points of
/// [`SCALE`].
const HEIGHT: f32 = 64.0;

/// The frame time that reaches the top of the graph, unless the budget is
/// longer: two periods of a 60 Hz display, so that a frame that missed one
/// vsync still shows its height. Fixed, so that the budget's line moves when
/// the budget does.
const SCALE: Duration = Duration::from_micros(33_400);

/// How far over the budget a frame must be for its bar to be red: with vsync
/// at 60 Hz, frame times vary around the budget itself.
const BAR_MARGIN: Duration = Duration::from_millis(1);

/// The graph's background.
pub(super) const BACKGROUND: Color32 = Color32::from_rgb(16, 16, 16);

/// A bar of a frame that is not red.
pub(super) const BAR: Color32 = Color32::from_rgb(112, 160, 112);

/// The budget's line, unlike both colors of the bars.
pub(super) const BUDGET_LINE: Color32 = Color32::from_rgb(255, 208, 64);

/// A bar per frame time of `history`, the newest at the right edge, and
/// `budget` as a line across. A bar is red when over the budget by more than
/// [`BAR_MARGIN`]. A time above the top of the graph is cut there. With no
/// budget there is no line and no red bar.
pub(super) fn frame_graph(ui: &mut egui::Ui, history: &FrameHistory, budget: Option<Duration>) {
    let (area, _) = ui.allocate_exact_size(vec2(WIDTH, HEIGHT), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(area, 0.0, BACKGROUND);
    let full = SCALE.max(budget.unwrap_or_default());
    let y = |time: Duration| {
        let part = (time.as_secs_f32() / full.as_secs_f32()).min(1.0);
        area.bottom() - part * area.height()
    };
    let times = history.times();
    let first = FRAMES - times.len();
    for (slot, time) in (first..).zip(times) {
        let left = area.left() + slot as f32 * BAR_WIDTH;
        let bar = Rect::from_min_max(pos2(left, y(time)), pos2(left + BAR_WIDTH, area.bottom()));
        let over = budget.is_some_and(|budget| time > budget.saturating_add(BAR_MARGIN));
        painter.rect_filled(bar, 0.0, if over { OVER_BUDGET } else { BAR });
    }
    if let Some(budget) = budget {
        painter.hline(area.x_range(), y(budget), Stroke::new(1.0, BUDGET_LINE));
    }
}
