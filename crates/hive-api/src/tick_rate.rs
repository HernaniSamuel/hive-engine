//! How many ticks a second the simulation runs.

use std::num::NonZeroU32;
use std::time::Duration;

/// Simulation ticks per second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TickRate(NonZeroU32);

impl TickRate {
    /// The default, 30 Hz: 33 ms of input latency at most, and cheap enough
    /// for the heavy systems planned (lighting, world generation).
    pub const DEFAULT: Self = Self(NonZeroU32::new(30).unwrap());
    /// The lowest rate accepted.
    pub const MIN_HZ: u32 = 1;
    /// The highest rate accepted: at 240 Hz a clamped frame already runs 60
    /// ticks, and no game needs more.
    pub const MAX_HZ: u32 = 240;

    /// A rate of `hz` ticks per second, or `None` outside
    /// [`MIN_HZ`](Self::MIN_HZ)..=[`MAX_HZ`](Self::MAX_HZ).
    pub fn new(hz: u32) -> Option<Self> {
        if !(Self::MIN_HZ..=Self::MAX_HZ).contains(&hz) {
            return None;
        }
        NonZeroU32::new(hz).map(Self)
    }

    /// Ticks per second.
    pub fn hz(self) -> u32 {
        self.0.get()
    }

    /// The length of one tick: `1e9 / hz` nanoseconds, rounded down.
    ///
    /// Integer nanoseconds keep the clock exact. At 30 Hz this is 33 333 333 ns,
    /// so the simulation runs 30.0000003 ticks per second, a drift nobody can see.
    pub fn tick_duration(self) -> Duration {
        Duration::from_nanos(1_000_000_000 / u64::from(self.hz()))
    }
}

impl Default for TickRate {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_rate_accepts_1_to_240_only() {
        assert!(TickRate::new(0).is_none());
        assert_eq!(TickRate::new(1).map(TickRate::hz), Some(1));
        assert_eq!(TickRate::new(240).map(TickRate::hz), Some(240));
        assert!(TickRate::new(241).is_none());
    }

    #[test]
    fn tick_duration_is_integer_nanoseconds() {
        assert_eq!(
            TickRate::DEFAULT.tick_duration(),
            Duration::from_nanos(33_333_333)
        );
        assert_eq!(
            TickRate::new(2).map(TickRate::tick_duration),
            Some(Duration::from_millis(500))
        );
    }
}
