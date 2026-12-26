//! The fixed timestep: how many simulation ticks a frame must run.

use std::time::Duration;

use crate::TickRate;

/// Longest frame time the clock accepts; a longer one is cut to this.
///
/// 250 ms is the clamp of Glenn Fiedler's "Fix Your Timestep". It makes a stall
/// or a hidden browser tab drop time instead of running hundreds of ticks.
const MAX_FRAME: Duration = Duration::from_millis(250);

/// The largest `f32` below 1.0, the upper bound of [`FixedClock::alpha`].
const BELOW_ONE: f32 = f32::from_bits(1.0_f32.to_bits() - 1);

/// Turns the time between frames into whole simulation ticks.
///
/// Time that does not fill a tick stays in an accumulator for the next frame.
/// All arithmetic is in integer nanoseconds, so the same sequence of frame
/// times always gives the same sequence of tick counts.
#[derive(Clone, Debug)]
pub struct FixedClock {
    tick_ns: u64,
    /// Time received but not yet run as ticks; always below `tick_ns`.
    accumulator_ns: u64,
}

impl FixedClock {
    /// A clock with an empty accumulator.
    pub fn new(rate: TickRate) -> Self {
        Self {
            tick_ns: rate.tick_duration().as_nanos() as u64,
            accumulator_ns: 0,
        }
    }

    /// Adds `elapsed` (cut to 250 ms) and returns how many ticks to run.
    ///
    /// One frame runs at most `(250 ms + one tick) / tick` ticks: 8 at 30 Hz.
    pub fn advance(&mut self, elapsed: Duration) -> u32 {
        self.accumulator_ns += elapsed.min(MAX_FRAME).as_nanos() as u64;
        let ticks = self.accumulator_ns / self.tick_ns;
        self.accumulator_ns %= self.tick_ns;
        ticks as u32
    }

    /// How far the present lies between the last two ticks, in `[0, 1)`.
    ///
    /// The ratio is exact in integers, but a remainder of one nanosecond less
    /// than a tick rounds to 1.0 as an `f32`; it is clamped to the largest `f32`
    /// below 1 so that interpolation never reaches the next tick's value.
    pub fn alpha(&self) -> f32 {
        let ratio = self.accumulator_ns as f64 / self.tick_ns as f64;
        (ratio as f32).min(BELOW_ONE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clock_30() -> FixedClock {
        FixedClock::new(TickRate::DEFAULT)
    }

    fn run(clock: &mut FixedClock, frames: u32, each: Duration) -> u32 {
        (0..frames).map(|_| clock.advance(each)).sum()
    }

    #[test]
    fn thousand_frames_of_one_ms_give_30_ticks() {
        let mut clock = clock_30();
        assert_eq!(run(&mut clock, 1000, Duration::from_millis(1)), 30);
    }

    #[test]
    fn four_frames_of_250_ms_give_30_ticks() {
        let mut clock = clock_30();
        assert_eq!(run(&mut clock, 4, Duration::from_millis(250)), 30);
    }

    #[test]
    fn seven_frames_of_143_ms_give_30_ticks() {
        let mut clock = clock_30();
        assert_eq!(run(&mut clock, 7, Duration::from_millis(143)), 30);
    }

    #[test]
    fn a_five_second_frame_is_cut_to_7_ticks_from_empty() {
        let mut clock = clock_30();
        assert_eq!(clock.advance(Duration::from_secs(5)), 7);
    }

    #[test]
    fn a_five_second_frame_after_20_ms_left_over_gives_8_ticks() {
        let mut clock = clock_30();
        // 20 ms is less than a tick (33.3 ms), so it stays in the accumulator.
        assert_eq!(clock.advance(Duration::from_millis(20)), 0);
        assert_eq!(clock.advance(Duration::from_secs(5)), 8);
    }

    #[test]
    fn zero_elapsed_gives_no_tick() {
        let mut clock = clock_30();
        assert_eq!(clock.advance(Duration::ZERO), 0);
        assert_eq!(clock.alpha().to_bits(), 0.0_f32.to_bits());
    }

    #[test]
    fn alpha_is_the_fraction_of_a_tick_left_over() {
        let mut clock = clock_30();
        let half = TickRate::DEFAULT.tick_duration() / 2;
        assert_eq!(clock.advance(half), 0);
        assert!((clock.alpha() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn alpha_stays_below_one_with_a_remainder_of_a_tick_minus_a_nanosecond() {
        // At 20 Hz (50 ms), 1 ns is 2e-8 of a tick, under half the gap between
        // 1.0 and the f32 below it (6e-8), so the exact ratio rounds to 1.0.
        // (At 30 Hz it is 3e-8 and still rounds down: the clamp is not reached.)
        let mut clock = FixedClock::new(TickRate::new(20).unwrap());
        assert_eq!(clock.advance(Duration::from_nanos(49_999_999)), 0);
        assert_eq!(
            ((49_999_999.0_f64 / 50_000_000.0) as f32).to_bits(),
            1.0_f32.to_bits()
        );
        assert!(clock.alpha() < 1.0);
        assert_eq!(clock.alpha().to_bits(), BELOW_ONE.to_bits());
    }
}
