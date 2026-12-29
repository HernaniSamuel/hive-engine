//! The group `frame` of the panel: the budget a frame is held against. The
//! frame times of the graphs are in [`readings`](super::readings).

use std::time::Duration;

use hive_diagnostics::{Settings, SettingsVisitor};

use super::panel::FRAME;

/// The frame budget until the panel changes it: a frame of a 60 Hz display,
/// rounded to the tenth of a millisecond above it.
const DEFAULT_BUDGET: Duration = Duration::from_micros(16_700);

/// The panel's group `frame`: the time a whole frame may take, on the metric
/// `frame`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FrameSettings {
    budget: Duration,
}

impl Default for FrameSettings {
    fn default() -> Self {
        Self {
            budget: DEFAULT_BUDGET,
        }
    }
}

impl Settings for FrameSettings {
    fn name(&self) -> &'static str {
        "frame"
    }

    fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
        visitor.budget(FRAME, &mut self.budget);
    }
}
