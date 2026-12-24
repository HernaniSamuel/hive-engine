//! The device's half: turns the sounds under way into samples.

use std::f32::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;

use hive_assets::SoundClip;

use crate::microphone::Reader;
use crate::reverb::Reverb;
use crate::shared::{SLOTS, Shared, Start, Targets};

/// The time constant of every ramp towards a target, in seconds (the plan of
/// M10a): long enough that nothing clicks, too short to be heard as a fade.
const RAMP_SECONDS: f32 = 0.01;

/// A gain this close to its target is on it: -80 dB of full scale, inaudible.
pub(crate) const GAIN_SNAP: f32 = 1e-4;

/// The same for a cutoff, in Hz.
const CUTOFF_SNAP: f32 = 1.0;

/// A state of a filter or of the reverb below this is 0: arithmetic on denormals is slow.
pub(crate) const SILENCE: f32 = 1e-15;

/// Where the output starts to bend: below it the sum passes unchanged.
const KNEE: f32 = 0.8;

/// The frames mixed at a time, in buffers on the stack. Any size gives the same
/// samples; this one is a few kilobytes of stack.
const BLOCK: usize = 128;

/// The device's half of a mixer (see [`channel`](crate::channel)).
#[derive(Debug)]
pub struct Mixer {
    shared: Arc<Shared>,
    starts: Receiver<Start>,
    /// By slot.
    voices: [Option<Voice>; SLOTS],
    smoothing: Smoothing,
    reverb: Reverb,
    /// The player's voice.
    microphone: Reader,
    /// The master volume now.
    volume: f32,
}

impl Mixer {
    pub(crate) fn new(shared: Arc<Shared>, starts: Receiver<Start>, rate: u32) -> Self {
        let smoothing = Smoothing::new(rate as f32);
        Self {
            shared,
            starts,
            voices: std::array::from_fn(|_| None),
            smoothing,
            microphone: Reader::new(rate as f32, smoothing.step),
            reverb: Reverb::new(rate as f32),
            volume: 0.0,
        }
    }

    /// Fills `out` with the next frames of `channels` interleaved samples each:
    /// the sounds under way and the echoes of the reverb, which go on after
    /// the last of them has ended. The player's voice goes into the reverb
    /// only, so it is heard as echoes alone (ADR 0029).
    ///
    /// The first channel is the left and the second the right. One channel gets
    /// the mean of the two, and channels past the second get silence, as do the
    /// samples of an incomplete last frame. Every sample is in `-1.0..=1.0`.
    /// It neither allocates, locks nor panics.
    pub fn render(&mut self, out: &mut [f32], channels: usize) {
        if channels == 0 {
            out.fill(0.0);
            return;
        }
        // Nothing was sounding, so the volume can be taken as it is: ramping
        // from a stale one would be heard at the start of the next sound.
        let silent = self.voices.iter().all(Option::is_none) && !self.reverb.is_sounding();
        self.take_starts();
        for (voice, slot) in self.voices.iter_mut().zip(&self.shared.slots) {
            if let Some(voice) = voice {
                voice.target = slot.load();
            }
        }
        self.reverb
            .set_targets(self.shared.wet.load(), self.shared.decay.load());
        let volume = self.shared.volume.load();
        if silent {
            self.volume = volume;
        }
        self.microphone
            .begin(&self.shared.microphone, out.len() / channels);

        for block in out.chunks_mut(channels.saturating_mul(BLOCK)) {
            let mut left = [0.0; BLOCK];
            let mut right = [0.0; BLOCK];
            // What goes into the reverb.
            let mut send = [0.0; BLOCK];
            let frames = block.len() / channels;
            for (voice, slot) in self.voices.iter_mut().zip(&self.shared.slots) {
                let ended = voice.as_mut().is_some_and(|voice| {
                    let (left, right) = (&mut left[..frames], &mut right[..frames]);
                    !voice.mix(left, right, &mut send[..frames], self.smoothing)
                });
                if ended {
                    *voice = None;
                    // Release: the main thread may take the slot again.
                    slot.busy.store(false, Ordering::Release);
                }
            }
            self.microphone
                .mix(&self.shared.microphone, &mut send[..frames]);
            self.reverb
                .process(&send[..frames], &mut left[..frames], &mut right[..frames]);
            let mut interleaved = block.chunks_exact_mut(channels);
            for (frame, (left, right)) in interleaved.by_ref().zip(left.iter().zip(&right)) {
                self.volume = approach(self.volume, volume, self.smoothing.step, GAIN_SNAP);
                let left = limit(left * self.volume);
                let right = limit(right * self.volume);
                match frame {
                    [mono] => *mono = 0.5 * (left + right),
                    [first, second, rest @ ..] => {
                        *first = left;
                        *second = right;
                        rest.fill(0.0);
                    }
                    [] => {}
                }
            }
            interleaved.into_remainder().fill(0.0);
        }
    }

    /// Makes a voice of each sound started since the last call.
    fn take_starts(&mut self) {
        while let Ok(start) = self.starts.try_recv() {
            let slots = self
                .voices
                .get_mut(start.slot)
                .zip(self.shared.slots.get(start.slot));
            if let Some((voice, slot)) = slots {
                // A new sound starts on its targets, so that one behind a
                // wall is dull from its first sample.
                let targets = slot.load();
                *voice = Some(Voice {
                    clip: start.clip,
                    position: 0.0,
                    step: start.step,
                    now: targets,
                    target: targets,
                    coefficient: self.smoothing.coefficient(targets.cutoff),
                    filtered: 0.0,
                });
            }
        }
    }
}

/// How fast things move at the output's rate.
#[derive(Clone, Copy, Debug)]
struct Smoothing {
    /// The output's samples per second.
    rate: f32,
    /// The part of the way to its target a value goes in one sample.
    step: f32,
}

impl Smoothing {
    /// The smoothing of an output of `rate` samples per second.
    fn new(rate: f32) -> Self {
        Self {
            rate,
            step: 1.0 - (-1.0 / (RAMP_SECONDS * rate)).exp(),
        }
    }

    /// The coefficient of a one-pole low-pass of `cutoff` Hz.
    fn coefficient(self, cutoff: f32) -> f32 {
        1.0 - (-TAU * cutoff / self.rate).exp()
    }
}

/// One sound under way.
#[derive(Debug)]
struct Voice {
    clip: SoundClip,
    /// In samples of the clip.
    position: f64,
    /// What one sample of the output adds to `position`.
    step: f64,
    now: Targets,
    target: Targets,
    /// The low-pass's, for `now.cutoff`.
    coefficient: f32,
    /// The low-pass's last output.
    filtered: f32,
}

impl Voice {
    /// Adds the next samples to `left`, `right` and `send`, the reverb's
    /// input, which are as long, and says whether the sound goes on.
    fn mix(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        send: &mut [f32],
        smoothing: Smoothing,
    ) -> bool {
        let samples = self.clip.samples();
        for ((left, right), send) in left.iter_mut().zip(right).zip(send) {
            let index = self.position as usize;
            let Some(&here) = samples.get(index) else {
                return false;
            };
            // Past the last sample is silence.
            let next = samples.get(index + 1).copied().unwrap_or(0.0);
            let fraction = (self.position - index as f64) as f32;
            let sample = here + (next - here) * fraction;

            let step = smoothing.step;
            self.now.left = approach(self.now.left, self.target.left, step, GAIN_SNAP);
            self.now.right = approach(self.now.right, self.target.right, step, GAIN_SNAP);
            self.now.send = approach(self.now.send, self.target.send, step, GAIN_SNAP);
            // Before the low-pass: what muffles the direct sound does not
            // muffle the room.
            *send += sample * self.now.send;
            // Exactness is the test: `approach` ends on the target itself.
            // The exponential is paid only while the cutoff moves.
            #[allow(clippy::float_cmp)]
            if self.now.cutoff != self.target.cutoff {
                self.now.cutoff = approach(self.now.cutoff, self.target.cutoff, step, CUTOFF_SNAP);
                self.coefficient = smoothing.coefficient(self.now.cutoff);
            }
            self.filtered += self.coefficient * (sample - self.filtered);
            if self.filtered.abs() < SILENCE {
                self.filtered = 0.0;
            }
            *left += self.filtered * self.now.left;
            *right += self.filtered * self.now.right;
            self.position += self.step;
        }
        (self.position as usize) < samples.len()
    }
}

/// `now` moved by `step` of the way to `target`, or `target` when within `snap`
/// or when the step is too small to move an `f32`: at the small steps of high
/// rates that happens farther off than `snap`, and the ramp would never end.
pub(crate) fn approach(now: f32, target: f32, step: f32, snap: f32) -> f32 {
    let next = now + (target - now) * step;
    #[allow(clippy::float_cmp)] // exactly the value that did not move
    let stuck = next == now;
    if stuck || (target - next).abs() < snap {
        target
    } else {
        next
    }
}

/// `x` unchanged up to [`KNEE`] on either side of 0, then bent towards 1, which
/// it never passes: many loud sounds saturate instead of wrapping or clipping
/// hard.
fn limit(x: f32) -> f32 {
    let size = x.abs();
    if size <= KNEE {
        return x;
    }
    let headroom = 1.0 - KNEE;
    (KNEE + headroom * ((size - KNEE) / headroom).tanh()).copysign(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limiter_leaves_quiet_alone_and_bends_the_loud_below_one() {
        for x in [0.0, 0.3, -0.5, 0.8, -0.8] {
            assert!((limit(x) - x).abs() < f32::EPSILON);
        }
        // Smooth at the knee: the slope just above is still 1.
        assert!((limit(0.801) - 0.801).abs() < 1e-5);
        let mut last = KNEE;
        for x in [0.9, 1.0, 1.5, 4.0, 1000.0, f32::INFINITY] {
            let y = limit(x);
            assert!(y >= last && y <= 1.0, "{x} gives {y}");
            assert!((limit(-x) + y).abs() < f32::EPSILON);
            last = y;
        }
    }

    #[test]
    fn a_ramp_ends_on_its_target() {
        let ramps = [
            (0.0, 1.0, GAIN_SNAP),
            (1.0, 0.0, GAIN_SNAP),
            (0.001, 0.9, GAIN_SNAP),
            (0.0, 1.5, GAIN_SNAP),
            (0.0, 4.0, GAIN_SNAP),
            (800.0, 20_000.0, CUTOFF_SNAP),
            (20_000.0, 800.0, CUTOFF_SNAP),
        ];
        // The usual device rates and the highest ones.
        for rate in [48_000.0, 96_000.0, 192_000.0, 384_000.0] {
            let step = Smoothing::new(rate).step;
            for (from, to, snap) in ramps {
                let mut now = from;
                // 40 time constants, far past the end of any of them.
                for _ in 0..(40.0 * RAMP_SECONDS * rate) as usize {
                    now = approach(now, to, step, snap);
                }
                assert!(
                    (now - to).abs() == 0.0,
                    "{from} to {to} at {rate} Hz stops at {now}"
                );
            }
        }
    }

    #[test]
    fn the_mixer_can_go_to_another_thread() {
        fn send<T: Send + 'static>() {}
        send::<Mixer>();
    }
}
