//! The reverb: a feedback delay network that the mixer feeds with the sounds
//! under way, and whose echoes it adds to them.
//!
//! Eight delay lines of different lengths feed each other through a matrix
//! that loses no energy (`x_i - (2/8) Σx`), so that how fast the echoes die is
//! set by the lines' gains and low-passes alone.

use std::f32::consts::TAU;

use crate::mixer::{GAIN_SNAP, SILENCE, approach};
use crate::room::{MAX_DECAY, MAX_WET, MIN_DECAY};

const LINES: usize = 8;

/// The lengths of the lines, in samples at [`LENGTH_RATE`]: the plan of M10a's,
/// all prime, so that their echoes rarely fall together.
const LENGTHS: [u32; LINES] = [1031, 1327, 1523, 1801, 2053, 2311, 2617, 2903];

/// The samples per second [`LENGTHS`] are written for.
const LENGTH_RATE: f32 = 48_000.0;

/// The highest rate the lines are lengthened for, the highest of sound devices:
/// without a limit a wild rate would allocate gigabytes.
const MAX_LINE_RATE: f32 = 384_000.0;

/// The cutoff of the low-pass in each line, in Hz: high frequencies die first,
/// as in a room.
const DAMPING_CUTOFF: f32 = 5_000.0;

/// The time constant of the ramps of the wet level and the lines' gains, in
/// seconds: the room is heard to change, not to jump.
const RAMP_SECONDS: f32 = 0.1;

/// What each line gets of the input, `1/√8`: the eight together get its energy.
const INPUT_GAIN: f32 = 0.353_553_38;

/// What each side gets of the sum of its four lines.
const OUTPUT_GAIN: f32 = 0.5;

/// One delay line.
#[derive(Debug)]
struct Line {
    /// The samples on their way, the next one out at `at`.
    samples: Box<[f32]>,
    at: usize,
    /// What the line keeps of a sample each time round, now and to be.
    gain: f32,
    target: f32,
    /// The low-pass's last output.
    filtered: f32,
}

/// The network, at one output rate.
#[derive(Debug)]
pub(crate) struct Reverb {
    lines: [Line; LINES],
    /// The output's samples per second.
    rate: f32,
    /// The coefficient of the lines' low-passes.
    damping: f32,
    /// The part of the way to its target the wet level or a line's gain goes
    /// in one sample.
    step: f32,
    wet: f32,
    wet_target: f32,
    /// How many samples in a row left nothing but zeros in the network.
    quiet: usize,
    /// The length of the longest line: after that many quiet samples every
    /// line holds only zeros.
    longest: usize,
}

impl Reverb {
    /// An empty network for an output of `rate` samples per second, at least 1.
    pub(crate) fn new(rate: f32) -> Self {
        let scale = rate.min(MAX_LINE_RATE) / LENGTH_RATE;
        let lines = LENGTHS.map(|length| Line {
            samples: vec![0.0; ((length as f32 * scale).round() as usize).max(1)].into(),
            at: 0,
            gain: 0.0,
            target: 0.0,
            filtered: 0.0,
        });
        let longest = lines.iter().map(|line| line.samples.len()).max();
        let longest = longest.unwrap_or(0);
        Self {
            lines,
            rate,
            damping: 1.0 - (-TAU * DAMPING_CUTOFF / rate).exp(),
            step: 1.0 - (-1.0 / (RAMP_SECONDS * rate)).exp(),
            wet: 0.0,
            wet_target: 0.0,
            quiet: longest,
            longest,
        }
    }

    /// Sets where the wet level and the decay time, in seconds, are to go. A
    /// wet level is taken within 0 to 2, outside the loop, and a decay time
    /// within 0.1 to 3 s, so that the network is always stable; a number that
    /// is not finite counts as the smallest.
    pub(crate) fn set_targets(&mut self, wet: f32, decay: f32) {
        self.wet_target = if wet.is_finite() {
            wet.clamp(0.0, MAX_WET)
        } else {
            0.0
        };
        let decay = if decay.is_finite() {
            decay.clamp(MIN_DECAY, MAX_DECAY)
        } else {
            MIN_DECAY
        };
        for line in &mut self.lines {
            // 60 dB, a thousandth, lost over `decay` seconds.
            let turns = line.samples.len() as f32 / (decay * self.rate);
            line.target = 10f32.powf(-3.0 * turns);
        }
    }

    /// Whether the network holds nothing.
    fn is_silent(&self) -> bool {
        self.quiet >= self.longest
    }

    /// Whether echoes are being heard.
    pub(crate) fn is_sounding(&self) -> bool {
        !self.is_silent() && self.wet > 0.0
    }

    /// Takes the next samples of `input` into the network and adds its echoes
    /// to `left` and `right`, which are as long. A network that holds nothing
    /// and is given nothing costs nothing; one that starts to sound takes its
    /// targets as they are.
    pub(crate) fn process(&mut self, input: &[f32], left: &mut [f32], right: &mut [f32]) {
        if self.is_silent() {
            if input.iter().all(|&sample| sample == 0.0) {
                return;
            }
            self.wet = self.wet_target;
            for line in &mut self.lines {
                line.gain = line.target;
            }
        }
        for ((&input, left), right) in input.iter().zip(left).zip(right) {
            let mut out = [0.0; LINES];
            let mut back = [0.0; LINES];
            for ((line, out), back) in self.lines.iter_mut().zip(&mut out).zip(&mut back) {
                *out = line.samples.get(line.at).copied().unwrap_or(0.0);
                line.gain = approach(line.gain, line.target, self.step, GAIN_SNAP);
                line.filtered += self.damping * (*out * line.gain - line.filtered);
                line.filtered = flush(line.filtered);
                *back = line.filtered;
            }
            // The matrix: each line gets its own back, less a quarter of all.
            let shared = back.iter().sum::<f32>() * (2.0 / LINES as f32);
            let mut quiet = true;
            for (line, back) in self.lines.iter_mut().zip(back) {
                let next = flush(back - shared + input * INPUT_GAIN);
                quiet &= next == 0.0 && line.filtered == 0.0;
                if let Some(sample) = line.samples.get_mut(line.at) {
                    *sample = next;
                }
                line.at += 1;
                if line.at >= line.samples.len() {
                    line.at = 0;
                }
            }
            self.quiet = if quiet {
                self.quiet.saturating_add(1)
            } else {
                0
            };

            self.wet = approach(self.wet, self.wet_target, self.step, GAIN_SNAP);
            let level = self.wet * OUTPUT_GAIN;
            // Even lines to the left and odd ones to the right.
            *left += level * out.iter().step_by(2).sum::<f32>();
            *right += level * out.iter().skip(1).step_by(2).sum::<f32>();
        }
    }
}

/// `x`, or 0 when it is too small to be heard.
fn flush(x: f32) -> f32 {
    if x.abs() < SILENCE { 0.0 } else { x }
}

#[cfg(test)]
mod tests {
    // Silence and targets taken as they are compare exactly on purpose.
    #![allow(clippy::float_cmp)]

    use super::*;

    /// Feeds `input` to the network and gives its left and right echoes.
    fn echoes(reverb: &mut Reverb, input: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let mut left = vec![0.0; input.len()];
        let mut right = vec![0.0; input.len()];
        reverb.process(input, &mut left, &mut right);
        (left, right)
    }

    /// `length` samples of noise from -1 to 1, the same every time.
    fn noise(length: usize) -> Vec<f32> {
        let mut state = 1_u32;
        (0..length)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                (state as f32 / u32::MAX as f32) * 2.0 - 1.0
            })
            .collect()
    }

    /// The seconds from the first echo to where Schroeder's backward integral
    /// of the energy of the answer to an impulse is 60 dB under its start. The
    /// silence before the first echo, the shortest line's, is no part of the
    /// decay, and would be a fifth of one of 0.1 s.
    fn measured_decay(rate: f32, decay: f32) -> f32 {
        let mut reverb = Reverb::new(rate);
        reverb.set_targets(1.0, decay);
        let mut input = vec![0.0; (2.5 * decay * rate) as usize];
        input[0] = 1.0;
        let (left, right) = echoes(&mut reverb, &input);
        let energy: Vec<f64> = left
            .iter()
            .zip(&right)
            .map(|(&l, &r)| f64::from(l).powi(2) + f64::from(r).powi(2))
            .collect();
        let total: f64 = energy.iter().sum();
        let onset = energy.iter().position(|&energy| energy > 0.0).unwrap();
        let mut remaining = total;
        for (i, energy) in energy.iter().enumerate() {
            if remaining < total * 1e-6 {
                return (i - onset) as f32 / rate;
            }
            remaining -= energy;
        }
        f32::INFINITY
    }

    #[test]
    fn the_decay_is_the_time_asked() {
        for rate in [44_100.0, 48_000.0] {
            for decay in [0.1, 0.3, 1.0, 3.0] {
                let got = measured_decay(rate, decay);
                assert!(
                    (got / decay - 1.0).abs() < 0.2,
                    "{got} s, not {decay}, at {rate} Hz"
                );
            }
        }
    }

    #[test]
    fn thirty_seconds_of_loud_noise_at_the_longest_decay_stay_bounded() {
        let mut reverb = Reverb::new(48_000.0);
        reverb.set_targets(1.0, MAX_DECAY);
        let input = noise(48_000);
        let mut energies = Vec::new();
        for _ in 0..30 {
            let (left, right) = echoes(&mut reverb, &input);
            assert!(left.iter().chain(&right).all(|x| x.abs() < 50.0));
            energies.push(left.iter().map(|x| x * x).sum::<f32>());
        }
        // Full after a few decay times, and no fuller after that.
        assert!(energies[29] > 0.0);
        assert!(energies[29] < 1.2 * energies[9], "{energies:?}");
    }

    #[test]
    fn a_wet_level_of_2_is_twice_the_echo_and_stays_bounded() {
        let mut once = Reverb::new(48_000.0);
        let mut twice = Reverb::new(48_000.0);
        once.set_targets(1.0, MAX_DECAY);
        twice.set_targets(MAX_WET, MAX_DECAY);
        let input = noise(48_000);
        for _ in 0..10 {
            let (left, _) = echoes(&mut once, &input);
            let (loud, right) = echoes(&mut twice, &input);
            assert!(loud.iter().chain(&right).all(|x| x.abs() < 100.0));
            // Only the level out differs: the loop is the same.
            assert!(left.iter().zip(&loud).all(|(a, b)| 2.0 * a == *b));
        }
    }

    #[test]
    fn it_reaches_exact_silence_and_is_then_skipped() {
        let mut reverb = Reverb::new(48_000.0);
        reverb.set_targets(1.0, MAX_DECAY);
        echoes(&mut reverb, &noise(4800));
        assert!(reverb.is_sounding());
        let nothing = vec![0.0; 48_000];
        // 1e-15 is 300 dB down, five decay times of 3 s.
        for _ in 0..25 {
            echoes(&mut reverb, &nothing);
        }
        assert!(reverb.is_silent() && !reverb.is_sounding());
        for line in &reverb.lines {
            assert!(line.filtered == 0.0 && line.samples.iter().all(|&x| x == 0.0));
        }
        let (left, right) = echoes(&mut reverb, &nothing);
        assert!(left.iter().chain(&right).all(|&x| x == 0.0));
    }

    #[test]
    fn from_silence_the_targets_are_taken_at_once_and_after_that_ramped() {
        let mut reverb = Reverb::new(48_000.0);
        reverb.set_targets(0.5, 1.0);
        echoes(&mut reverb, &[1.0]);
        assert_eq!(reverb.wet, 0.5);
        assert!(reverb.lines.iter().all(|line| line.gain == line.target));

        reverb.set_targets(0.0, 3.0);
        echoes(&mut reverb, &vec![0.0; 4800]);
        // One time constant: a third of the way is left.
        assert!((0.15..0.22).contains(&reverb.wet), "{}", reverb.wet);
        assert!(reverb.lines.iter().all(|line| line.gain < line.target));
    }

    #[test]
    fn wild_targets_are_kept_stable() {
        let mut reverb = Reverb::new(48_000.0);
        for (wet, decay) in [
            (f32::NAN, f32::NAN),
            (f32::INFINITY, f32::INFINITY),
            (-1.0, 0.0),
            (9.0, 1e9),
        ] {
            reverb.set_targets(wet, decay);
            assert!((0.0..=MAX_WET).contains(&reverb.wet_target));
            assert!(
                reverb
                    .lines
                    .iter()
                    .all(|line| (0.0..1.0).contains(&line.target))
            );
        }
    }

    #[test]
    fn the_lines_follow_the_rate_within_limits() {
        let lengths = |rate| Reverb::new(rate).lines.map(|line| line.samples.len());
        assert_eq!(lengths(48_000.0), LENGTHS.map(|length| length as usize));
        assert_eq!(lengths(96_000.0), LENGTHS.map(|length| 2 * length as usize));
        assert_eq!(lengths(1.0), [1; LINES]);
        assert_eq!(lengths(4e9), lengths(MAX_LINE_RATE));
    }
}
