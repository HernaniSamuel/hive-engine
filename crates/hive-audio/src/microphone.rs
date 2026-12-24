//! The player's voice (ADR 0029): a ring that the capture's thread fills and
//! the mixer reads, at a speed that keeps the two devices' clocks together,
//! and the loudness measured on the way in.
//!
//! [`MicrophoneJack`] and [`MicrophoneFeed`] are the capture's side; `Reader`
//! is the mixer's. Neither waits on the other.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use crate::mixer::{GAIN_SNAP, approach};
use crate::shared::{Shared, SharedF32};

/// The samples the ring holds (the plan of M10b): some 0.7 s at 48 kHz, far
/// more than a slow frame of the web lets gather. A power of two, so that a
/// count that wraps keeps its place in the ring.
const RING: usize = 32_768;

/// The windows the loudness is the RMS of, per second: each is 10 ms (the plan
/// of M10b).
const WINDOWS_PER_SECOND: u32 = 100;

/// What the reader keeps waiting beyond one `write` and one `render`, in
/// seconds: at first, how much it grows each time the ring runs dry, and at
/// most (the plan of M10b).
const FIRST_MARGIN: f32 = 0.005;
const MARGIN_STEP: f32 = 0.01;
const MAX_MARGIN: f32 = 0.1;

/// How far past twice its target the fill may go before the reader gives up
/// catching up and jumps, in seconds (the plan of M10b).
const BACKLOG: f32 = 0.1;

/// The time constant of the average of the fill, in seconds: long enough to
/// smooth the sawtooth of blocks written and read whole.
const MEAN_SECONDS: f32 = 1.0;

/// The speed's correction per part the mean fill is off its target, and the
/// most it is (ADR 0029): 0.5 % is below what is heard as a change of pitch,
/// and above what two sound clocks differ by.
const CORRECTION: f64 = 0.01;
const MAX_CORRECTION: f64 = 0.005;

/// What the capture's side and the mixer share of the microphone.
pub(crate) struct Capture {
    samples: Box<[SharedF32]>,
    /// How many samples were ever written; wraps.
    written: AtomicUsize,
    /// Raised by each new jack; 0 before the first.
    generation: AtomicUsize,
    /// The generation of the latest feed dropped while it was current.
    ended: AtomicUsize,
    /// The samples per second of the current feed.
    rate: AtomicU32,
    /// The longest `write` of the current feed.
    largest_write: AtomicUsize,
    /// What the samples are multiplied by.
    gain: SharedF32,
    /// The bits of the highest loudness not taken yet, plus 1; 0 is none. The
    /// bits of floats that are not negative order as the floats do.
    loudness: AtomicU32,
}

impl Default for Capture {
    fn default() -> Self {
        let gain = SharedF32::default();
        gain.store(1.0);
        Self {
            samples: (0..RING).map(|_| SharedF32::default()).collect(),
            written: AtomicUsize::new(0),
            generation: AtomicUsize::new(0),
            ended: AtomicUsize::new(0),
            rate: AtomicU32::new(1),
            largest_write: AtomicUsize::new(0),
            gain,
            loudness: AtomicU32::new(0),
        }
    }
}

// Not the samples: they are the player's voice (ADR 0029), and many.
impl fmt::Debug for Capture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Capture")
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl Capture {
    /// Where the sample counted `at` is in the ring.
    fn sample(&self, at: usize) -> &SharedF32 {
        &self.samples[at & (RING - 1)]
    }

    pub(crate) fn set_gain(&self, gain: f32) {
        self.gain.store(gain);
    }

    pub(crate) fn take_loudness(&self) -> Option<f32> {
        let bits = self.loudness.swap(0, Ordering::Relaxed);
        bits.checked_sub(1).map(f32::from_bits)
    }
}

/// A place to plug a microphone in, from
/// [`Voices::microphone`](crate::Voices::microphone): it goes to whoever
/// learns the capture's rate.
#[derive(Debug)]
pub struct MicrophoneJack {
    shared: Arc<Shared>,
    generation: usize,
}

impl MicrophoneJack {
    /// Silences what an older jack feeds, forgets its loudness and gives the
    /// new one.
    pub(crate) fn plug(shared: &Arc<Shared>) -> Self {
        let capture = &shared.microphone;
        // First, so that an older feed writes nothing after what is forgotten.
        let generation = capture
            .generation
            .fetch_add(1, Ordering::Release)
            .wrapping_add(1);
        capture.largest_write.store(0, Ordering::Relaxed);
        capture.loudness.store(0, Ordering::Relaxed);
        Self {
            shared: Arc::clone(shared),
            generation,
        }
    }

    /// The feed of a capture of `rate` samples per second. A rate of 0 is
    /// taken as 1.
    pub fn connect(self, rate: u32) -> MicrophoneFeed {
        let rate = rate.max(1);
        MicrophoneFeed {
            shared: self.shared,
            generation: self.generation,
            rate,
            window: (rate / WINDOWS_PER_SECOND).max(1),
            squares: 0.0,
            measured: 0,
        }
    }
}

/// The capture's end of a microphone, for the capture's thread. Dropping it
/// ends the voice.
#[derive(Debug)]
pub struct MicrophoneFeed {
    shared: Arc<Shared>,
    generation: usize,
    rate: u32,
    /// The samples of one window of the loudness.
    window: u32,
    /// The sum of the squares of the window under way, and its samples so far.
    squares: f32,
    measured: u32,
}

impl MicrophoneFeed {
    /// Takes the next mono samples of the microphone: each is multiplied by
    /// the microphone's gain and clamped to `-1.0..=1.0`, and one that is not
    /// finite is taken as 0.
    ///
    /// It never waits: a mixer that stopped reading loses the oldest. It
    /// neither allocates, locks nor panics. Once a newer jack exists, it does
    /// nothing.
    pub fn write(&mut self, samples: &[f32]) {
        let capture = &self.shared.microphone;
        if samples.is_empty() || capture.generation.load(Ordering::Relaxed) != self.generation {
            return;
        }
        let gain = capture.gain.load();
        let mut written = capture.written.load(Ordering::Relaxed);
        for &sample in samples {
            let sample = sample * gain;
            let sample = if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            capture.sample(written).store(sample);
            written = written.wrapping_add(1);
            self.squares += sample * sample;
            self.measured += 1;
            if self.measured >= self.window {
                let rms = (self.squares / self.measured as f32).sqrt();
                capture
                    .loudness
                    .fetch_max(rms.to_bits() + 1, Ordering::Relaxed);
                self.squares = 0.0;
                self.measured = 0;
            }
        }
        capture.rate.store(self.rate, Ordering::Relaxed);
        capture
            .largest_write
            .fetch_max(samples.len(), Ordering::Relaxed);
        // Release: the mixer that sees the count sees the samples and the rate.
        capture.written.store(written, Ordering::Release);
    }
}

impl Drop for MicrophoneFeed {
    fn drop(&mut self) {
        let capture = &self.shared.microphone;
        if capture.generation.load(Ordering::Relaxed) == self.generation {
            capture.ended.store(self.generation, Ordering::Release);
        }
    }
}

/// What the reader is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Silent until enough waits in the ring.
    Waiting,
    /// Reading, its gain rising to 1.
    Playing,
    /// Its gain falling to 0, and then what `Then` says.
    Fading(Then),
}

/// What a fading reader does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Then {
    /// Holds the last sample, then waits: the ring ran dry, or the feed was
    /// replaced.
    Rest,
    /// Reads on, then jumps to the target and rises again: too much waits.
    Jump,
    /// Reads on, then waits: the feed was dropped.
    End,
}

/// The mixer's end of the microphone. Positions and fills are in samples of
/// the microphone.
#[derive(Debug)]
pub(crate) struct Reader {
    /// The output's samples per second.
    output_rate: f32,
    /// The part of the way to its target the gain goes in one sample.
    ramp: f32,
    generation: usize,
    state: State,
    /// The count of the next sample to read, and how far past it.
    at: usize,
    fraction: f64,
    /// The last sample read.
    held: f32,
    gain: f32,
    /// The average of the fill.
    mean: f64,
    /// In seconds.
    margin: f32,
    /// The longest `render` so far, in frames of the output.
    largest_render: usize,
    /// Of the render under way: the count written, the fill aimed at, what
    /// one output sample advances without correction and with it.
    written: usize,
    target: usize,
    ratio: f64,
    step: f64,
}

impl Reader {
    /// A reader for an output of `output_rate` samples per second, whose gain
    /// moves by `ramp` of the way in one sample.
    pub(crate) fn new(output_rate: f32, ramp: f32) -> Self {
        Self {
            output_rate,
            ramp,
            generation: 0,
            state: State::Waiting,
            at: 0,
            fraction: 0.0,
            held: 0.0,
            gain: 0.0,
            mean: 0.0,
            margin: FIRST_MARGIN,
            largest_render: 0,
            written: 0,
            target: 0,
            ratio: 0.0,
            step: 0.0,
        }
    }

    /// What waits in the ring; negative when the reader is past the writer.
    fn fill(&self) -> isize {
        self.written.wrapping_sub(self.at) as isize
    }

    /// Looks at what the capture's side did, before a render of `frames`.
    pub(crate) fn begin(&mut self, capture: &Capture, frames: usize) {
        let generation = capture.generation.load(Ordering::Acquire);
        let ended = capture.ended.load(Ordering::Acquire);
        self.written = capture.written.load(Ordering::Acquire);
        if generation != self.generation {
            // Start over: nothing of the older feed is read again.
            self.generation = generation;
            self.at = self.written;
            self.fraction = 0.0;
            self.margin = FIRST_MARGIN;
            self.largest_render = 0;
            self.state = if self.gain > 0.0 {
                State::Fading(Then::Rest)
            } else {
                State::Waiting
            };
        }
        let rate = capture.rate.load(Ordering::Relaxed).max(1) as f32;
        self.ratio = f64::from(rate) / f64::from(self.output_rate);
        self.largest_render = self.largest_render.max(frames);
        let render = (self.largest_render as f64 * self.ratio).ceil() as usize;
        self.target = render
            .saturating_add(capture.largest_write.load(Ordering::Relaxed))
            .saturating_add((self.margin * rate) as usize)
            .clamp(2, RING / 2);
        let alive = ended != generation;
        match self.state {
            State::Waiting if alive && self.fill() >= self.target as isize => self.jump(),
            State::Playing | State::Fading(Then::Jump) if !alive => {
                self.state = State::Fading(Then::End);
            }
            State::Playing => {
                let limit = (2 * self.target + (BACKLOG * rate) as usize).min(RING / 4 * 3);
                if self.fill() > limit as isize {
                    self.state = State::Fading(Then::Jump);
                } else {
                    let part = 1.0 - (-(frames as f32) / (MEAN_SECONDS * self.output_rate)).exp();
                    self.mean += (self.fill() as f64 - self.mean) * f64::from(part);
                }
            }
            _ => {}
        }
        self.correct();
    }

    /// Sets the speed by how far the mean fill is from the target.
    fn correct(&mut self) {
        let target = self.target as f64;
        let correction =
            (CORRECTION * (self.mean - target) / target).clamp(-MAX_CORRECTION, MAX_CORRECTION);
        self.step = self.ratio * (1.0 + correction);
    }

    /// Reads from the target behind the writer on; the mean starts there, so
    /// that the speed starts uncorrected.
    fn jump(&mut self) {
        self.at = self.written.wrapping_sub(self.target);
        self.fraction = 0.0;
        self.mean = self.target as f64;
        self.state = State::Playing;
        self.correct();
    }

    /// Adds the next samples of the voice to `send`, the reverb's input.
    pub(crate) fn mix(&mut self, capture: &Capture, send: &mut [f32]) {
        for send in send {
            match self.state {
                State::Waiting => return,
                State::Fading(Then::Rest) => {}
                State::Playing | State::Fading(Then::Jump | Then::End) => self.read(capture),
            }
            let to = if self.state == State::Playing {
                1.0
            } else {
                0.0
            };
            self.gain = approach(self.gain, to, self.ramp, GAIN_SNAP);
            *send += self.held * self.gain;
            if let State::Fading(then) = self.state
                && self.gain <= 0.0
            {
                if then == Then::Jump {
                    self.jump();
                } else {
                    self.state = State::Waiting;
                }
            }
        }
    }

    /// Reads the next sample into `held`, or leaves it when the ring has none
    /// to give.
    fn read(&mut self, capture: &Capture) {
        let fill = self.fill();
        // Two to interpolate between; more than the ring holds was overwritten.
        if (2..=RING as isize).contains(&fill) {
            let here = capture.sample(self.at).load();
            let next = capture.sample(self.at.wrapping_add(1)).load();
            self.held = here + (next - here) * self.fraction as f32;
            self.fraction += self.step;
            let whole = self.fraction as usize;
            self.at = self.at.wrapping_add(whole);
            self.fraction -= whole as f64;
        } else if self.state == State::Playing {
            if fill < 2 {
                self.margin = (self.margin + MARGIN_STEP).min(MAX_MARGIN);
                self.state = State::Fading(Then::Rest);
            } else {
                self.state = State::Fading(Then::Jump);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // Silence and samples stored as they are compare exactly on purpose.
    #![allow(clippy::float_cmp)]

    use std::f32::consts::TAU;

    use super::*;

    const OUT: u32 = 48_000;
    /// The frames of one render, 10 ms.
    const FRAMES: usize = 480;
    /// The amplitude and frequency of the voice of these tests.
    const LEVEL: f32 = 0.5;
    const PITCH: f32 = 440.0;

    fn ramp() -> f32 {
        1.0 - (-1.0_f32 / 480.0).exp()
    }

    /// A capture and its reader, driven one render at a time.
    struct Rig {
        shared: Arc<Shared>,
        feed: Option<MicrophoneFeed>,
        reader: Reader,
        rate: u32,
        /// How many samples the capture has made.
        made: usize,
        /// Of them, not yet written: a block is written whole.
        due: f64,
        block: usize,
        out: Vec<f32>,
    }

    impl Rig {
        fn new(rate: u32, block: usize) -> Self {
            let shared = Arc::new(Shared::default());
            let feed = MicrophoneJack::plug(&shared).connect(rate);
            Self {
                shared,
                feed: Some(feed),
                reader: Reader::new(OUT as f32, ramp()),
                rate,
                made: 0,
                due: 0.0,
                block,
                out: Vec::new(),
            }
        }

        fn write(&mut self, samples: usize) {
            let sine: Vec<f32> = (self.made..self.made + samples)
                // The phase in integers: an `f32` of the seconds loses it
                // within a minute.
                .map(|i| (i * PITCH as usize % self.rate as usize) as f32 / self.rate as f32)
                .map(|turns| LEVEL * (TAU * turns).sin())
                .collect();
            self.made += samples;
            if let Some(feed) = &mut self.feed {
                feed.write(&sine);
            }
        }

        fn render(&mut self) {
            let mut send = [0.0; FRAMES];
            self.reader.begin(&self.shared.microphone, FRAMES);
            self.reader.mix(&self.shared.microphone, &mut send);
            self.out.extend_from_slice(&send);
        }

        /// 10 ms of a capture whose clock runs `clock` times the right speed,
        /// then a render.
        fn run(&mut self, renders: usize, clock: f64) {
            for _ in 0..renders {
                self.due += f64::from(self.rate) / 100.0 * clock;
                while self.due >= self.block as f64 {
                    self.write(self.block);
                    self.due -= self.block as f64;
                }
                self.render();
            }
        }

        /// The largest difference between neighbouring samples of the output.
        fn largest_step(&self) -> f32 {
            self.out
                .windows(2)
                .fold(0.0, |step, pair| step.max((pair[1] - pair[0]).abs()))
        }
    }

    /// The most a step can be with no click: the sine's slope at the
    /// fastest speed, and the gain's ramp.
    fn allowed_step() -> f32 {
        LEVEL * TAU * PITCH / OUT as f32 * 1.01 + LEVEL * ramp()
    }

    /// The frequency of a sine at [`OUT`], from how often it crosses 0 upwards.
    fn frequency(samples: &[f32]) -> f32 {
        let crossings: Vec<usize> = (1..samples.len())
            .filter(|&i| samples[i - 1] < 0.0 && samples[i] >= 0.0)
            .collect();
        let (first, last) = (crossings[0], crossings[crossings.len() - 1]);
        (crossings.len() - 1) as f32 * OUT as f32 / (last - first) as f32
    }

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0, |peak, x| peak.max(x.abs()))
    }

    #[test]
    fn a_voice_keeps_its_frequency_from_either_rate() {
        for rate in [44_100, 48_000] {
            let mut rig = Rig::new(rate, rate as usize / 100);
            rig.run(200, 1.0);
            let steady = &rig.out[OUT as usize..];
            let got = frequency(steady);
            assert!((got / PITCH - 1.0).abs() < 0.01, "{got} Hz from {rate}");
            assert!((peak(steady) - LEVEL).abs() < 0.01);
            assert!(rig.largest_step() <= allowed_step());
        }
    }

    #[test]
    fn clocks_apart_by_a_thousandth_leave_no_gap_and_a_bounded_delay() {
        // The block of a desktop capture, and the web's.
        for block in [480, 1024] {
            for clock in [1.001, 0.999] {
                let mut rig = Rig::new(48_000, block);
                rig.run(20, clock);
                assert_eq!(rig.reader.state, State::Playing);
                let margin = rig.reader.margin;
                for i in 0..6000 {
                    rig.run(1, clock);
                    assert_eq!(rig.reader.state, State::Playing, "{clock} {block} {i}");
                    let (fill, target) = (rig.reader.fill(), rig.reader.target as isize);
                    assert!((0..2 * target).contains(&fill), "{fill} of {target}");
                }
                assert_eq!(rig.reader.margin, margin, "it never ran dry");
                assert_eq!(rig.reader.gain, 1.0);
                assert!(rig.largest_step() <= allowed_step());
            }
        }
    }

    #[test]
    fn a_ring_run_dry_fades_grows_the_margin_and_recovers() {
        let mut rig = Rig::new(48_000, 480);
        rig.run(50, 1.0);
        // The capture stalls.
        rig.run(30, 0.0);
        assert_eq!(rig.reader.state, State::Waiting);
        assert!((rig.reader.margin - 0.015).abs() < 1e-6);
        assert_eq!(peak(&rig.out[rig.out.len() - FRAMES..]), 0.0);
        rig.run(50, 1.0);
        assert_eq!(rig.reader.state, State::Playing);
        assert!((peak(&rig.out[rig.out.len() - FRAMES..]) - LEVEL).abs() < 0.01);
        assert!(rig.largest_step() <= allowed_step());

        for _ in 0..20 {
            rig.run(30, 0.0);
            rig.run(30, 1.0);
        }
        assert_eq!(rig.reader.margin, MAX_MARGIN);
    }

    #[test]
    fn a_backlog_fades_jumps_to_the_target_and_rises() {
        // Past twice the target and 100 ms, and past what the ring holds.
        for burst in [12_000, RING + 5_000] {
            let mut rig = Rig::new(48_000, 480);
            rig.run(50, 1.0);
            // Many blocks at once, as a slow frame of the web finds them: one
            // long `write` would raise the target instead.
            for _ in 0..burst / 480 {
                rig.write(480);
            }
            rig.run(1, 1.0);
            assert_eq!(rig.reader.state, State::Fading(Then::Jump), "{burst}");
            rig.run(20, 1.0);
            assert_eq!(rig.reader.state, State::Playing);
            assert!(rig.reader.fill() <= rig.reader.target as isize);
            assert!(rig.largest_step() <= allowed_step(), "{burst}");
            let quiet = rig.out[50 * FRAMES..]
                .iter()
                .any(|x| x.abs() < f32::EPSILON);
            assert!(quiet, "it passed through silence");
            assert!((peak(&rig.out[rig.out.len() - FRAMES..]) - LEVEL).abs() < 0.01);
        }
    }

    #[test]
    fn a_dropped_feed_fades_out_and_stays_silent() {
        let mut rig = Rig::new(48_000, 480);
        rig.run(50, 1.0);
        rig.feed = None;
        rig.run(1, 1.0);
        // It reads on while it fades: a drop is not a ring run dry.
        assert_eq!(rig.reader.state, State::Fading(Then::End));
        rig.run(30, 1.0);
        assert_eq!(rig.reader.state, State::Waiting);
        assert_eq!(rig.reader.margin, FIRST_MARGIN);
        assert_eq!(peak(&rig.out[rig.out.len() - FRAMES..]), 0.0);
        assert!(rig.largest_step() <= allowed_step());
    }

    #[test]
    fn an_older_feed_is_not_heard_and_what_it_left_fades_out() {
        let mut rig = Rig::new(48_000, 480);
        rig.run(50, 1.0);
        let jack = MicrophoneJack::plug(&rig.shared);
        assert_eq!(rig.shared.microphone.take_loudness(), None);
        let written = rig.shared.microphone.written.load(Ordering::Relaxed);
        rig.run(30, 1.0);
        assert_eq!(
            rig.shared.microphone.written.load(Ordering::Relaxed),
            written
        );
        assert_eq!(rig.shared.microphone.take_loudness(), None);
        assert_eq!(peak(&rig.out[rig.out.len() - FRAMES..]), 0.0);
        assert!(rig.largest_step() <= allowed_step());

        // Dropping the old feed does not end the new one.
        let newer = jack.connect(48_000);
        rig.feed = Some(newer);
        rig.run(30, 1.0);
        assert_eq!(rig.reader.state, State::Playing);
        assert!((peak(&rig.out[rig.out.len() - FRAMES..]) - LEVEL).abs() < 0.01);
    }

    fn microphone() -> (Arc<Shared>, MicrophoneFeed) {
        let shared = Arc::new(Shared::default());
        let feed = MicrophoneJack::plug(&shared).connect(48_000);
        (shared, feed)
    }

    #[test]
    fn the_loudness_of_a_sine_is_its_rms_times_the_gain() {
        for gain in [0.5, 1.0, 2.0] {
            let (shared, mut feed) = microphone();
            shared.microphone.set_gain(gain);
            // 500 Hz: a window of 10 ms holds whole turns.
            let sine: Vec<f32> = (0..4800)
                .map(|i| 0.4 * (TAU * 500.0 * i as f32 / 48_000.0).sin())
                .collect();
            feed.write(&sine);
            let got = shared.microphone.take_loudness().unwrap();
            assert!((got - gain * 0.4 / 2.0_f32.sqrt()).abs() < 1e-4, "{got}");
        }
    }

    #[test]
    fn a_short_peak_is_kept_until_taken_and_only_once() {
        let (shared, mut feed) = microphone();
        let capture = &shared.microphone;
        feed.write(&[0.8; 479]);
        assert_eq!(capture.take_loudness(), None, "no whole window yet");
        // The window ends in the next write, and quiet ones follow.
        feed.write(&[0.8]);
        feed.write(&vec![0.0; 4800]);
        assert!((capture.take_loudness().unwrap() - 0.8).abs() < 1e-4);
        assert_eq!(capture.take_loudness(), None);
        feed.write(&[0.0; 480]);
        assert_eq!(capture.take_loudness(), Some(0.0));
    }

    #[test]
    fn samples_are_clamped_and_those_not_finite_are_silence() {
        let (shared, mut feed) = microphone();
        feed.write(&[2.0, -3.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.25]);
        let stored: Vec<f32> = (0..6).map(|i| shared.microphone.sample(i).load()).collect();
        assert_eq!(stored, [1.0, -1.0, 0.0, 0.0, 0.0, 0.25]);
        feed.write(&[f32::NAN; 480]);
        assert!(shared.microphone.take_loudness().unwrap().is_finite());
    }

    #[test]
    fn a_count_that_wraps_is_read_across() {
        let mut rig = Rig::new(48_000, 480);
        rig.shared
            .microphone
            .written
            .store(usize::MAX - 10_000, Ordering::Relaxed);
        rig.run(100, 1.0);
        assert_eq!(rig.reader.state, State::Playing);
        assert_eq!(rig.reader.margin, FIRST_MARGIN);
        assert!(rig.largest_step() <= allowed_step());
    }
}
