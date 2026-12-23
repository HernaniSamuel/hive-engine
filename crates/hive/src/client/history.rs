//! The last frame times, which the debug panel draws as a graph, and the budget
//! they are held against.

use std::collections::VecDeque;
use std::time::Duration;

use hive_diagnostics::{Settings, SettingsVisitor};

use super::panel::FRAME;

/// How many frame times are kept: the bars of the graph, 4 s of frames at
/// 60 Hz.
pub(super) const FRAMES: usize = 240;

/// The frame budget until the panel changes it: a frame of a 60 Hz display,
/// rounded to the tenth of a millisecond above it.
const DEFAULT_BUDGET: Duration = Duration::from_micros(16_700);

/// The newest [`FRAMES`] frame times, oldest first.
///
/// [`Metrics`](hive_diagnostics::Metrics) keeps only the mean and maximum of a
/// second, so the graph, which shows each frame, keeps its own.
#[derive(Debug, Default)]
pub(super) struct FrameHistory(VecDeque<Duration>);

impl FrameHistory {
    /// Adds the newest frame time, dropping the oldest of a full history.
    pub(super) fn push(&mut self, time: Duration) {
        if self.0.len() == FRAMES {
            self.0.pop_front();
        }
        self.0.push_back(time);
    }

    /// The frame times, oldest first; at most [`FRAMES`].
    pub(super) fn times(&self) -> impl ExactSizeIterator<Item = Duration> + '_ {
        self.0.iter().copied()
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_history_keeps_the_newest_frames_oldest_first() {
        let ms = Duration::from_millis;
        let mut history = FrameHistory::default();
        assert_eq!(history.times().len(), 0);
        history.push(ms(5));
        history.push(ms(3));
        assert_eq!(history.times().collect::<Vec<_>>(), [ms(5), ms(3)]);

        let mut history = FrameHistory::default();
        for i in 0..FRAMES as u64 + 10 {
            history.push(ms(i));
        }
        let times: Vec<_> = history.times().collect();
        assert_eq!(times.len(), 240);
        assert_eq!(times, (10..250).map(ms).collect::<Vec<_>>());
    }
}
