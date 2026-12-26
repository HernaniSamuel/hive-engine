//! The sounds of the game, heard from the frame's camera (ADR 0027, ADR 0028),
//! and the player's voice (ADR 0029): joins `hive-audio`'s mixer to
//! `hive-platform`'s devices and casts the rays it needs.
//!
//! [`Audio`] owns the decoded clips, the output, the [`Voices`], the [`Room`]
//! and the microphone. Before the ticks of a frame, [`Audio::listen`] opens or
//! closes the microphone and reports how loud the voice is; after them,
//! [`Audio::frame`] takes the requests the ticks made, starts them and says how
//! every sound under way is heard now. When to open the output, to try again
//! and to give up is decided by [`Schedule`], which touches no device. The
//! devices are behind [`Devices`], so that tests open none.

use std::fmt;
use std::time::Duration;

use hive_assets::{SoundClip, SoundError};
use hive_audio::{
    AUDIO, AUDIO_MIX, AUDIO_VOICE, AUDIO_VOICES, AudioSettings, Hearing, Room, Voices,
};
use hive_diagnostics::{Metrics, Stopwatch};
use hive_platform::microphone::{MicrophoneError, MicrophoneState};
use hive_platform::time::Instant;

use super::devices::{CaptureDevice, Devices, OutputDevice, Platform};
use crate::math::Vec3;
use crate::{Camera, Loudness, Program, Ray, Runner, SoundDef, SoundPlay, WorldPos, WorldState};

/// The least time between two attempts to open the output (the plan of M10a).
const RETRY_INTERVAL: Duration = Duration::from_secs(1);

/// How many times in a row a lost output is opened again before it is given up.
const MAX_REOPENS: u32 = 5;

/// How long an output must last for the count of reopens to start again.
const STEADY: Duration = Duration::from_secs(10);

/// How far short of the point it looks at a ray of [`occluded`] stops, in
/// blocks, so that the ground under a footstep, which the ray ends on, does not
/// muffle it (the plan of M10a).
const SHORT_OF_SOURCE: f32 = 0.05;

/// Decodes the files of the game's sounds, in the order of their ids.
///
/// # Errors
///
/// The name of the first sound that cannot be used, and why.
pub(super) fn decode(defs: &[SoundDef]) -> Result<Vec<SoundClip>, (String, SoundError)> {
    defs.iter()
        .map(|def| SoundClip::from_wav(&def.wav).map_err(|error| (def.name.clone(), error)))
        .collect()
}

/// Whether the sound of `source` is behind blocks for a listener at `listener`.
///
/// Rays go to `source` and to the centres of the faces of its cell that are
/// turned to the listener; the sound is muffled if every one of them is
/// blocked by a block other than the one of the cell. The faces keep a block
/// broken in view clear: the ray to the middle of its hole often crosses the
/// block beside it. A listener inside a block hears everything muffled.
pub(super) fn occluded(world: &WorldState, listener: Vec3, source: Vec3) -> bool {
    let cell = source.floor();
    let own = WorldPos::new(cell.x as i64, cell.y as i64, cell.z as i64);
    let blocked = |point: Vec3| {
        let to = point - listener;
        world
            .raycast(&Ray {
                origin: listener,
                direction: to,
                reach: to.length() - SHORT_OF_SOURCE,
            })
            .is_some_and(|hit| hit.block != own)
    };
    blocked(source)
        && (0..3).all(|axis| {
            let face = if listener[axis] > cell[axis] + 1.0 {
                cell[axis] + 1.0
            } else if listener[axis] < cell[axis] {
                cell[axis]
            } else {
                // Neither face of this axis is turned to the listener.
                return true;
            };
            let mut point = cell + Vec3::splat(0.5);
            point[axis] = face;
            blocked(point)
        })
}

/// Where the output is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// It may not be opened yet: no renderer, or on the web no press.
    Closed,
    /// It is to be opened for the first time.
    Due,
    Open {
        since: Instant,
    },
    /// It was lost; to be opened again from `at`.
    Retry {
        at: Instant,
    },
    /// Never opened again: the first opening failed, it was given up, or this
    /// run has no sound.
    Silent,
}

/// When to open the output, try again and give up.
#[derive(Debug)]
struct Schedule {
    phase: Phase,
    /// Attempts to open it again in a row.
    reopens: u32,
}

impl Schedule {
    fn new() -> Self {
        Self {
            phase: Phase::Closed,
            reopens: 0,
        }
    }

    /// The output may be opened from now on.
    fn allow(&mut self) {
        if self.phase == Phase::Closed {
            self.phase = Phase::Due;
        }
    }

    /// The output is never to be opened.
    fn never(&mut self) {
        self.phase = Phase::Silent;
    }

    /// Whether it is never to be opened again.
    fn is_silent(&self) -> bool {
        self.phase == Phase::Silent
    }

    /// Whether to open it now. The caller then says [`opened`](Self::opened) or
    /// [`failed`](Self::failed).
    fn due(&self, now: Instant) -> bool {
        match self.phase {
            Phase::Due => true,
            Phase::Retry { at } => now >= at,
            Phase::Closed | Phase::Open { .. } | Phase::Silent => false,
        }
    }

    fn opened(&mut self, now: Instant) {
        if matches!(self.phase, Phase::Retry { .. }) {
            self.reopens += 1;
        }
        self.phase = Phase::Open { since: now };
    }

    /// The opening failed. The first one is final; one of a lost output is
    /// tried again. Returns whether this gave up on a lost output.
    fn failed(&mut self, now: Instant) -> bool {
        if !matches!(self.phase, Phase::Retry { .. }) {
            self.phase = Phase::Silent;
            return false;
        }
        self.reopens += 1;
        self.retry(now + RETRY_INTERVAL)
    }

    /// The open output was lost. Returns whether this gave up on it.
    fn lost(&mut self, now: Instant) -> bool {
        let Phase::Open { since } = self.phase else {
            return false;
        };
        if now.saturating_duration_since(since) >= STEADY {
            self.reopens = 0;
        }
        self.retry(since + RETRY_INTERVAL)
    }

    /// Plans another attempt from `at`, unless there were enough.
    fn retry(&mut self, at: Instant) -> bool {
        let gave_up = self.reopens >= MAX_REOPENS;
        self.phase = if gave_up {
            Phase::Silent
        } else {
            Phase::Retry { at }
        };
        gave_up
    }
}

/// An open output and the main thread's half of the mixer that fills it.
struct Output<O> {
    device: O,
    voices: Voices,
}

/// An open microphone.
struct Capture<C> {
    device: C,
    /// Whether a loudness of this capture was measured yet.
    heard: bool,
}

/// The sound of a run of the game.
pub(super) struct Audio<D: Devices = Platform> {
    devices: D,
    // Before `output`: the device is released before the mixer it feeds goes.
    microphone: Option<Capture<D::Capture>>,
    // Before `clips`: the mixer is dropped with the output, while the list
    // still holds every clip, so its thread frees none.
    output: Option<Output<D::Output>>,
    /// By the index of their [`SoundId`](crate::SoundId).
    clips: Vec<SoundClip>,
    /// The clips of modules since replaced, kept while the mixer may still
    /// play one of them.
    retired: Vec<SoundClip>,
    room: Room,
    schedule: Schedule,
    /// Whether the loop is neither asleep nor hidden.
    awake: bool,
    /// An output was lost while the microphone was on, and
    /// [`listen`](Audio::listen) has yet to turn it off.
    lost_with_microphone: bool,
    /// Why the microphone had failed when [`set_awake`](Audio::set_awake)
    /// released it, for [`listen`](Audio::listen) to turn it off.
    failed_microphone: Option<MicrophoneError>,
    /// The loudness last reported to the game, for the metric.
    voice: Loudness,
    /// The requests of the frame, kept for their allocation.
    requests: Vec<SoundPlay>,
    /// A failure to open was logged.
    failure_logged: bool,
}

impl Audio {
    /// The sound of a game with these clips. No output is opened until
    /// [`start`](Self::start) or [`press`](Self::press), and no microphone
    /// without an output.
    pub(super) fn new(clips: Vec<SoundClip>) -> Self {
        Self::with_devices(clips, Platform)
    }
}

impl<D: Devices> Audio<D> {
    /// As [`Audio::new`], opening `devices`.
    fn with_devices(clips: Vec<SoundClip>, devices: D) -> Self {
        Self {
            devices,
            microphone: None,
            output: None,
            clips,
            retired: Vec::new(),
            room: Room::default(),
            schedule: Schedule::new(),
            awake: true,
            lost_with_microphone: false,
            failed_microphone: None,
            voice: Loudness::ZERO,
            requests: Vec::new(),
            failure_logged: false,
        }
    }

    /// Makes this run one that never opens a device, as a benchmark is.
    pub(super) fn disable(&mut self) {
        self.microphone = None;
        self.output = None;
        self.schedule.never();
    }

    /// Replaces the clips with those of a new module (ADR 0036). The sounds
    /// under way finish: the old clips are kept until none plays, so that the
    /// mixer frees none on its thread.
    pub(super) fn replace_clips(&mut self, clips: Vec<SoundClip>) {
        let old = std::mem::replace(&mut self.clips, clips);
        if self.output.is_some() {
            self.retired.extend(old);
        }
    }

    /// The number of clips of the game, and of replaced ones still kept.
    #[cfg(test)]
    pub(super) fn clip_counts(&self) -> (usize, usize) {
        (self.clips.len(), self.retired.len())
    }

    /// Opens the output now, if it may be.
    pub(super) fn start(&mut self, now: Instant) {
        self.schedule.allow();
        self.open(now);
    }

    /// A key or mouse press on the web, where a browser keeps sound off until
    /// one: opens the output at the first, and resumes it at the later ones,
    /// and the microphone's capture with it.
    pub(super) fn press(&mut self, now: Instant) {
        match &self.output {
            Some(output) if self.awake => output.device.set_playing(true),
            _ => self.start(now),
        }
        if let Some(capture) = &self.microphone {
            capture.device.resume();
        }
    }

    /// Pauses the output while the loop is asleep or hidden, and lets it go on
    /// after. The microphone is released at once, since no frame may run while
    /// the loop sleeps; the next [`listen`](Self::listen) awake opens it again,
    /// unless it had already failed, which that `listen` treats as any failure.
    pub(super) fn set_awake(&mut self, awake: bool) {
        if self.awake == awake {
            return;
        }
        self.awake = awake;
        if !awake
            && let Some(capture) = self.microphone.take()
            && let MicrophoneState::Failed(error) = capture.device.state()
        {
            // Forgotten, the next `listen` would open whichever microphone is
            // now the system's default (ADR 0029).
            self.failed_microphone = Some(error);
        }
        if let Some(output) = &self.output {
            output.device.set_playing(awake);
        }
    }

    /// The voice of one frame, before its ticks: opens the microphone while
    /// `settings.microphone` is on, the loop is awake and the output is open,
    /// closes it otherwise, and reports its loudness to `runner` (zero until it
    /// measured one, then nothing in a frame that measured none).
    ///
    /// A microphone that fails or is refused, an output that will never open
    /// and an output lost with the setting on log why and turn the setting off,
    /// so that no microphone goes live unasked (ADR 0029).
    pub(super) fn listen<P: Program>(
        &mut self,
        now: Instant,
        settings: &mut AudioSettings,
        runner: &mut Runner<P>,
    ) {
        // Here and not only in `frame`, which runs later: no microphone is
        // opened on an output that is already gone.
        self.drop_lost_output(now, settings.microphone);
        if std::mem::take(&mut self.lost_with_microphone) {
            turn_off(settings, "the sound output was lost");
        }
        if let Some(error) = self.failed_microphone.take() {
            turn_off(settings, error);
        }
        if self.schedule.is_silent() {
            turn_off(settings, "there is no sound output");
        }
        match &mut self.output {
            Some(output) if settings.microphone && self.awake => {
                if self.microphone.is_none() {
                    let jack = output.voices.microphone();
                    let device = self.devices.open_microphone(move |rate| {
                        let mut feed = jack.connect(rate);
                        move |samples: &[f32]| feed.write(samples)
                    });
                    self.microphone = Some(Capture {
                        device,
                        heard: false,
                    });
                }
            }
            _ => self.microphone = None,
        }
        if let Some(capture) = &self.microphone
            && let MicrophoneState::Failed(error) = capture.device.state()
        {
            turn_off(settings, error);
            self.microphone = None;
        }

        let loudness = match (&mut self.microphone, &mut self.output) {
            (Some(capture), Some(output)) => {
                let measured = output.voices.take_loudness();
                capture.heard |= measured.is_some();
                if capture.heard {
                    measured.map(Loudness::new)
                } else {
                    Some(Loudness::ZERO)
                }
            }
            _ => Some(Loudness::ZERO),
        };
        if let Some(loudness) = loudness {
            self.voice = loudness;
            runner.input_voice(loudness);
        }
    }

    /// Closes an output that was lost, and the microphone with it.
    /// `microphone_on` is the setting at this moment.
    fn drop_lost_output(&mut self, now: Instant, microphone_on: bool) {
        if self.output.as_ref().is_some_and(|o| o.device.is_lost()) {
            self.microphone = None;
            // The mixer goes with the output, and the sounds under way with it.
            self.output = None;
            self.lost_with_microphone |= microphone_on;
            if self.schedule.lost(now) {
                log_gave_up();
            }
        }
    }

    /// The sound of one frame, after its ticks: takes the requests of
    /// `runner`'s game, starts them as heard from `camera`, and updates the
    /// sounds under way. With no output the requests are discarded.
    ///
    /// Records [`AUDIO`], [`AUDIO_MIX`] (only if the device asked for samples
    /// since the last frame) and the gauges [`AUDIO_VOICES`] and
    /// [`AUDIO_VOICE`].
    pub(super) fn frame<P: Program>(
        &mut self,
        now: Instant,
        runner: &mut Runner<P>,
        camera: &Camera,
        settings: AudioSettings,
        metrics: &mut Metrics,
    ) {
        let stopwatch = Stopwatch::start();
        self.drop_lost_output(now, settings.microphone);
        self.open(now);

        self.requests.clear();
        runner.take_sounds(&mut self.requests);
        let world = runner.world();
        let listener = camera.position;
        self.room.probe(|direction| {
            world
                .raycast(&Ray {
                    origin: listener,
                    direction,
                    reach: Room::REACH,
                })
                .map(|hit| hit.distance)
        });
        let mut playing = 0;
        if let Some(output) = &mut self.output {
            let hearing = Hearing {
                position: listener,
                rotation: camera.rotation,
            };
            let muffled = |source| occluded(world, listener, source);
            for request in &self.requests {
                let Some(clip) = self.clips.get(request.sound.index()) else {
                    continue;
                };
                output.voices.play(
                    clip,
                    request.position,
                    request.volume,
                    request.pitch,
                    &hearing,
                    &settings,
                    muffled,
                );
            }
            output
                .voices
                .update(&hearing, &settings, self.room.sound(&settings), muffled);
            let longest = output.device.take_longest_fill();
            if !longest.is_zero() {
                metrics.record(AUDIO_MIX, longest);
            }
            playing = output.voices.playing();
        }
        // A slot is freed after its clip is let go of.
        if playing == 0 {
            self.retired.clear();
        }
        metrics.gauge(AUDIO_VOICES, playing as u64);
        metrics.gauge(AUDIO_VOICE, (self.voice.get() * 100.0).round() as u64);
        metrics.record(AUDIO, stopwatch.elapsed());
    }

    /// Opens the output if the schedule says so.
    fn open(&mut self, now: Instant) {
        if !self.schedule.due(now) {
            return;
        }
        let mut voices = None;
        let device = self.devices.open_output(|rate| {
            let (main, mut mixer) = hive_audio::channel(rate);
            voices = Some(main);
            move |out: &mut [f32], channels: usize| mixer.render(out, channels)
        });
        let error = match (device, voices) {
            (Ok(device), Some(voices)) => {
                if !self.awake {
                    device.set_playing(false);
                }
                self.output = Some(Output { device, voices });
                self.schedule.opened(now);
                return;
            }
            (Err(error), _) => error.to_string(),
            (Ok(_), None) => "the output asked for no mixer".to_owned(),
        };
        if !self.failure_logged {
            log::warn!("no sound: {error}");
            self.failure_logged = true;
        }
        if self.schedule.failed(now) {
            log_gave_up();
        }
    }
}

/// Turns the microphone's setting off, logging why if it was on.
fn turn_off(settings: &mut AudioSettings, why: impl fmt::Display) {
    if std::mem::take(&mut settings.microphone) {
        log::warn!("the microphone is off: {why}");
    }
}

fn log_gave_up() {
    log::warn!(
        "the sound output was lost and {MAX_REOPENS} attempts in a row did not bring it back: \
         the game goes on in silence"
    );
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use hive_jobs::Jobs;
    use hive_platform::audio::AudioError;
    use hive_platform::microphone::MicrophoneError;
    use hive_world::{BlockProperties, RegistryBuilder};

    use super::*;
    use crate::Game;
    use crate::convert::api_block;
    use crate::math::Quat;
    use crate::{
        BlockId, Frame, PresentInput, Setup, SetupError, SoundId, TickInput, TickRate, World,
    };

    /// A world with no block yet, and the block to fill it with.
    fn world() -> (WorldState, BlockId) {
        let mut builder = RegistryBuilder::new();
        let stone = builder
            .register(
                "test:stone",
                BlockProperties {
                    color: [0.5; 3],
                    opaque: true,
                    textures: None,
                },
            )
            .unwrap();
        (
            WorldState::new(builder.build(), &Jobs::inline()),
            api_block(stone),
        )
    }

    /// Fills the blocks of the three ranges.
    fn fill(
        world: &mut WorldState,
        block: BlockId,
        x: std::ops::Range<i64>,
        y: std::ops::Range<i64>,
        z: std::ops::Range<i64>,
    ) {
        for x in x {
            for y in y.clone() {
                for z in z.clone() {
                    world.set_block(WorldPos::new(x, y, z), block).unwrap();
                }
            }
        }
    }

    /// Whether the ray straight from `listener` to `source` meets a block
    /// other than the source's, so that a test shows the faces at work.
    fn straight_is_blocked(world: &WorldState, listener: Vec3, source: Vec3) -> bool {
        let to = source - listener;
        let own = source.floor();
        world
            .raycast(&Ray {
                origin: listener,
                direction: to,
                reach: to.length(),
            })
            .is_some_and(|hit| {
                Vec3::new(hit.block.x as f32, hit.block.y as f32, hit.block.z as f32) != own
            })
    }

    #[test]
    fn a_wall_muffles_and_open_air_does_not() {
        let (mut world, stone) = world();
        let listener = Vec3::new(0.5, 1.5, 0.5);
        let source = Vec3::new(8.5, 1.5, 0.5);
        assert!(!occluded(&world, listener, source));
        fill(&mut world, stone, 4..5, -3..6, -5..6);
        assert!(occluded(&world, listener, source));
        // A source on the near side of the wall is not behind it.
        assert!(!occluded(&world, listener, Vec3::new(3.5, 1.5, 0.5)));
    }

    #[test]
    fn the_ground_under_a_step_does_not_muffle_it() {
        let (mut world, stone) = world();
        fill(&mut world, stone, -4..12, 0..1, -4..5);
        let listener = Vec3::new(0.5, 2.6, 0.5);
        for step in [
            Vec3::new(0.5, 1.0, 0.5),
            Vec3::new(3.2, 1.0, 1.7),
            Vec3::new(9.0, 1.0, 0.5),
        ] {
            assert!(!occluded(&world, listener, step), "{step}");
        }
    }

    #[test]
    fn a_block_just_placed_does_not_muffle_itself() {
        let (mut world, stone) = world();
        fill(&mut world, stone, -4..12, 0..1, -4..5);
        world.set_block(WorldPos::new(5, 1, 0), stone).unwrap();
        let listener = Vec3::new(0.5, 2.6, 0.5);
        let placed = Vec3::new(5.5, 1.5, 0.5);
        assert!(!occluded(&world, listener, placed));
        // Another block in front of it does.
        fill(&mut world, stone, 3..4, 1..5, -3..4);
        assert!(occluded(&world, listener, placed));
    }

    #[test]
    fn a_hole_in_a_floor_is_clear() {
        let (mut world, stone) = world();
        fill(&mut world, stone, -4..12, 0..1, -4..5);
        world
            .set_block(WorldPos::new(5, 0, 0), BlockId::AIR)
            .unwrap();
        let listener = Vec3::new(0.5, 2.6, 0.5);
        let hole = Vec3::new(5.5, 0.5, 0.5);
        assert!(straight_is_blocked(&world, listener, hole));
        assert!(!occluded(&world, listener, hole));
    }

    #[test]
    fn a_hole_in_a_wall_seen_at_an_angle_is_clear() {
        let (mut world, stone) = world();
        fill(&mut world, stone, 5..6, -3..6, -6..9);
        world
            .set_block(WorldPos::new(5, 1, 3), BlockId::AIR)
            .unwrap();
        let listener = Vec3::new(0.5, 1.5, -2.5);
        let hole = Vec3::new(5.5, 1.5, 3.5);
        assert!(straight_is_blocked(&world, listener, hole));
        assert!(!occluded(&world, listener, hole));
    }

    #[test]
    fn a_listener_inside_a_block_hears_muffled() {
        let (mut world, stone) = world();
        world.set_block(WorldPos::new(0, 1, 0), stone).unwrap();
        let listener = Vec3::new(0.5, 1.5, 0.5);
        assert!(occluded(&world, listener, Vec3::new(5.5, 1.5, 0.5)));
    }

    fn at(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    #[test]
    fn the_first_opening_waits_to_be_allowed_and_its_failure_is_final() {
        let start = Instant::now();
        let mut schedule = Schedule::new();
        assert!(!schedule.due(start));
        schedule.allow();
        assert!(schedule.due(start));
        assert!(!schedule.failed(start), "nothing was lost to give up on");
        schedule.allow();
        assert!(!schedule.due(at(start, 60_000)));
    }

    #[test]
    fn an_open_output_is_not_opened_again_until_it_is_lost() {
        let start = Instant::now();
        let mut schedule = Schedule::new();
        schedule.allow();
        schedule.opened(start);
        schedule.allow();
        assert!(!schedule.due(at(start, 60_000)));
        // Lost at once: again only a second after the last attempt.
        assert!(!schedule.lost(at(start, 100)));
        assert!(!schedule.due(at(start, 999)));
        assert!(schedule.due(at(start, 1000)));
    }

    #[test]
    fn five_reopens_in_a_row_are_the_last() {
        let start = Instant::now();
        let mut schedule = Schedule::new();
        schedule.allow();
        schedule.opened(start);
        assert!(!schedule.lost(at(start, 2000)));
        // Three attempts that fail, a second apart, and two that open and are
        // lost: five in a row.
        let mut now = 2000;
        for _ in 0..3 {
            assert!(schedule.due(at(start, now)));
            assert!(!schedule.failed(at(start, now)));
            assert!(!schedule.due(at(start, now + 999)));
            now += 1000;
        }
        assert!(schedule.due(at(start, now)));
        schedule.opened(at(start, now));
        assert!(!schedule.lost(at(start, now + 500)));
        now += 1000;
        assert!(schedule.due(at(start, now)));
        schedule.opened(at(start, now));
        assert!(schedule.lost(at(start, now + 500)), "given up");
        assert!(!schedule.due(at(start, now + 60_000)));
    }

    #[test]
    fn a_fifth_attempt_that_fails_gives_up() {
        let start = Instant::now();
        let mut schedule = Schedule::new();
        schedule.allow();
        schedule.opened(start);
        assert!(!schedule.lost(start));
        let gave_up: Vec<bool> = (1..=5)
            .map(|second| schedule.failed(at(start, second * 1000)))
            .collect();
        assert_eq!(gave_up, [false, false, false, false, true]);
        assert!(!schedule.due(at(start, 60_000)));
    }

    #[test]
    fn an_output_that_lasted_starts_the_count_again() {
        let start = Instant::now();
        let mut schedule = Schedule::new();
        schedule.allow();
        schedule.opened(start);
        let mut now = 0;
        // More losses than the limit, each after 10 s.
        for _ in 0..12 {
            now += 10_000;
            assert!(!schedule.lost(at(start, now)));
            assert!(schedule.due(at(start, now)), "long since the last attempt");
            schedule.opened(at(start, now));
        }
        // Just under 10 s does not count as lasting.
        for _ in 0..4 {
            now += 9999;
            assert!(!schedule.lost(at(start, now)));
            schedule.opened(at(start, now));
        }
        assert!(schedule.lost(at(start, now + 9999)));
    }

    /// Asks for a sound every tick.
    struct Clicker {
        sound: Option<SoundId>,
    }

    impl Game for Clicker {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            // Never decoded here, so any bytes do.
            self.sound = Some(setup.sound(&SoundDef {
                name: "test:click".to_owned(),
                wav: Vec::new(),
            })?);
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, world: &mut World) {
            if let Some(sound) = self.sound {
                let _ = world.play_sound(&SoundPlay {
                    sound,
                    position: Vec3::ZERO,
                    volume: 1.0,
                    pitch: 1.0,
                });
            }
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn a_frame_with_no_output_takes_the_requests_and_measures() {
        let mut runner = Runner::new(Clicker { sound: None }, TickRate::DEFAULT).unwrap();
        runner.step();
        let mut audio = Audio::new(Vec::new());
        let mut metrics = Metrics::new();
        audio.frame(
            Instant::now(),
            &mut runner,
            &Camera::default(),
            AudioSettings::default(),
            &mut metrics,
        );
        let mut left = Vec::new();
        runner.take_sounds(&mut left);
        assert_eq!(left, []);
        metrics.end_frame(Instant::now());
        assert!(metrics.gauges().any(|(metric, _)| metric == AUDIO_VOICES));
        assert!(metrics.timings().any(|(metric, _)| metric == AUDIO));
    }

    type Write = Box<dyn FnMut(&[f32]) + Send>;
    type Fill = Box<dyn FnMut(&mut [f32], usize) + Send>;

    /// What the fake devices do, set and read by a test.
    struct Fake {
        /// Whether the open output is dead.
        lost: Cell<bool>,
        /// Whether an output cannot be opened.
        no_output: Cell<bool>,
        /// What every capture says of itself.
        state: RefCell<MicrophoneState>,
        /// Captures opened so far, and those not dropped.
        opened: Cell<u32>,
        live: Cell<u32>,
        resumed: Cell<u32>,
        /// Where the latest capture writes, while it is alive.
        write: RefCell<Option<Write>>,
    }

    impl Fake {
        /// Gives the open capture 20 ms of samples of `level`, two windows of
        /// the loudness.
        fn say(&self, level: f32) {
            let mut write = self.write.borrow_mut();
            write.as_mut().expect("a microphone is open")(&[level; 960]);
        }
    }

    struct FakeDevices(Rc<Fake>);

    struct FakeOutput {
        fake: Rc<Fake>,
        /// Holds the mixer, as a stream does.
        fill: Fill,
    }

    struct FakeCapture(Rc<Fake>);

    impl Devices for FakeDevices {
        type Output = FakeOutput;
        type Capture = FakeCapture;

        fn open_output<F>(&mut self, make: impl FnOnce(u32) -> F) -> Result<FakeOutput, AudioError>
        where
            F: FnMut(&mut [f32], usize) + Send + 'static,
        {
            if self.0.no_output.get() {
                return Err(AudioError::NoDevice);
            }
            Ok(FakeOutput {
                fake: Rc::clone(&self.0),
                fill: Box::new(make(48_000)),
            })
        }

        fn open_microphone<F>(&mut self, make: impl FnOnce(u32) -> F + 'static) -> FakeCapture
        where
            F: FnMut(&[f32]) + Send + 'static,
        {
            self.0.opened.set(self.0.opened.get() + 1);
            self.0.live.set(self.0.live.get() + 1);
            *self.0.write.borrow_mut() = Some(Box::new(make(48_000)));
            FakeCapture(Rc::clone(&self.0))
        }
    }

    impl OutputDevice for FakeOutput {
        fn set_playing(&self, _: bool) {}

        fn is_lost(&self) -> bool {
            self.fake.lost.get()
        }

        fn take_longest_fill(&self) -> Duration {
            Duration::ZERO
        }
    }

    impl CaptureDevice for FakeCapture {
        fn state(&self) -> MicrophoneState {
            self.0.state.borrow().clone()
        }

        fn resume(&self) {
            self.0.resumed.set(self.0.resumed.get() + 1);
        }
    }

    impl Drop for FakeCapture {
        fn drop(&mut self) {
            self.0.live.set(self.0.live.get() - 1);
            *self.0.write.borrow_mut() = None;
        }
    }

    /// Keeps the voice of each tick.
    struct Ears(Rc<RefCell<Vec<f32>>>);

    impl Game for Ears {
        fn init(&mut self, _: &mut Setup) -> Result<(), SetupError> {
            Ok(())
        }

        fn tick(&mut self, input: &TickInput, _: &mut World) {
            self.0.borrow_mut().push(input.voice.get());
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    /// An `Audio` on fake devices, its output open, with what it needs.
    struct Rig {
        fake: Rc<Fake>,
        audio: Audio<FakeDevices>,
        settings: AudioSettings,
        runner: Runner<Ears>,
        ticks: Rc<RefCell<Vec<f32>>>,
        metrics: Metrics,
        now: Instant,
    }

    impl Rig {
        fn new() -> Self {
            let fake = Rc::new(Fake {
                lost: Cell::new(false),
                no_output: Cell::new(false),
                state: RefCell::new(MicrophoneState::Open),
                opened: Cell::new(0),
                live: Cell::new(0),
                resumed: Cell::new(0),
                write: RefCell::new(None),
            });
            let ticks = Rc::new(RefCell::new(Vec::new()));
            let now = Instant::now();
            let mut audio = Audio::with_devices(Vec::new(), FakeDevices(Rc::clone(&fake)));
            audio.start(now);
            Self {
                fake,
                audio,
                settings: AudioSettings {
                    microphone: true,
                    ..AudioSettings::default()
                },
                runner: Runner::new(Ears(Rc::clone(&ticks)), TickRate::DEFAULT).unwrap(),
                ticks,
                metrics: Metrics::new(),
                now,
            }
        }

        fn listen(&mut self) {
            self.audio
                .listen(self.now, &mut self.settings, &mut self.runner);
        }

        fn frame(&mut self) {
            self.audio.frame(
                self.now,
                &mut self.runner,
                &Camera::default(),
                self.settings,
                &mut self.metrics,
            );
        }

        /// Runs one tick and gives the voice it got.
        fn tick(&mut self) -> f32 {
            self.runner.step();
            *self.ticks.borrow().last().expect("a tick ran")
        }

        /// The voice of the tick of a frame.
        fn heard(&mut self) -> f32 {
            self.listen();
            self.tick()
        }

        fn gauge(&mut self) -> u64 {
            self.metrics.end_frame(self.now);
            self.metrics
                .gauges()
                .find(|(metric, _)| *metric == AUDIO_VOICE)
                .expect("the voice is measured")
                .1
                .last
        }
    }

    fn close(voice: f32, level: f32) -> bool {
        (voice - level).abs() < 1e-3
    }

    #[test]
    fn replaced_clips_are_kept_until_nothing_plays() {
        let mut rig = Rig::new();
        let clip = SoundClip::from_pcm16(&[1000; 100], 48_000).expect("a sound");
        rig.audio.replace_clips(vec![clip.clone()]);
        rig.audio.replace_clips(vec![clip.clone()]);
        rig.frame();
        assert_eq!(rig.audio.clip_counts(), (1, 0), "nothing was playing");
        let hearing = Hearing {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        };
        let output = rig.audio.output.as_mut().expect("open");
        let settings = AudioSettings::default();
        assert!(
            output
                .voices
                .play(&clip, Vec3::ZERO, 1.0, 1.0, &hearing, &settings, |_| false)
        );
        rig.audio.replace_clips(Vec::new());
        rig.frame();
        assert_eq!(rig.audio.clip_counts(), (0, 1), "the sound is under way");
        // The mixer plays it to its end.
        let output = rig.audio.output.as_mut().expect("open");
        (output.device.fill)(&mut [0.0; 1024], 2);
        rig.frame();
        assert_eq!(rig.audio.clip_counts(), (0, 0));
    }

    #[test]
    fn the_microphone_is_open_only_while_the_setting_is_on() {
        let mut rig = Rig::new();
        rig.settings.microphone = false;
        rig.listen();
        assert_eq!(rig.fake.opened.get(), 0);
        rig.settings.microphone = true;
        rig.listen();
        rig.listen();
        assert_eq!((rig.fake.opened.get(), rig.fake.live.get()), (1, 1));
        rig.settings.microphone = false;
        rig.listen();
        assert_eq!(rig.fake.live.get(), 0);
    }

    #[test]
    fn an_output_not_open_yet_only_waits() {
        let mut rig = Rig::new();
        rig.audio = Audio::with_devices(Vec::new(), FakeDevices(Rc::clone(&rig.fake)));
        rig.listen();
        assert!(rig.settings.microphone);
        assert_eq!(rig.fake.opened.get(), 0);
        rig.audio.start(rig.now);
        rig.listen();
        assert_eq!(rig.fake.opened.get(), 1);
    }

    #[test]
    fn the_game_gets_zero_until_the_first_loudness_and_then_what_is_measured() {
        let mut rig = Rig::new();
        assert!(close(rig.heard(), 0.0));
        rig.fake.say(0.5);
        assert!(close(rig.heard(), 0.5));
        rig.frame();
        assert_eq!(rig.gauge(), 50);
        // A frame that measured nothing repeats it.
        assert!(close(rig.heard(), 0.5));
        rig.fake.say(0.0);
        assert!(close(rig.heard(), 0.0));
        rig.fake.say(0.25);
        assert!(close(rig.heard(), 0.25));
        // Off, the game hears silence.
        rig.settings.microphone = false;
        assert!(close(rig.heard(), 0.0));
        rig.frame();
        assert_eq!(rig.gauge(), 0);
    }

    #[test]
    fn sleeping_releases_the_microphone_at_once_and_waking_opens_another() {
        let mut rig = Rig::new();
        rig.listen();
        rig.audio.set_awake(false);
        assert_eq!(rig.fake.live.get(), 0, "with no listen after it");
        rig.listen();
        assert_eq!(rig.fake.opened.get(), 1, "none while asleep");
        assert!(rig.settings.microphone);
        rig.audio.set_awake(true);
        rig.listen();
        assert_eq!((rig.fake.opened.get(), rig.fake.live.get()), (2, 1));
    }

    #[test]
    fn a_microphone_lost_just_before_sleeping_opens_no_other() {
        let mut rig = Rig::new();
        rig.listen();
        // Lost after the last `listen` before the loop sleeps.
        *rig.fake.state.borrow_mut() = MicrophoneState::Failed(MicrophoneError::NoDevice);
        rig.audio.set_awake(false);
        // The system has another by the time it wakes.
        *rig.fake.state.borrow_mut() = MicrophoneState::Open;
        rig.audio.set_awake(true);
        rig.listen();
        assert!(!rig.settings.microphone);
        assert_eq!(rig.fake.opened.get(), 1);
        // The player turns it on again: the loss is not held against it.
        rig.settings.microphone = true;
        rig.listen();
        assert!(rig.settings.microphone);
        assert_eq!((rig.fake.opened.get(), rig.fake.live.get()), (2, 1));
    }

    #[test]
    fn what_was_said_before_sleeping_does_not_outlast_the_first_frame() {
        let mut rig = Rig::new();
        rig.listen();
        rig.fake.say(0.8);
        // Reported in a frame that ran no tick.
        rig.listen();
        rig.audio.set_awake(false);
        rig.audio.set_awake(true);
        assert!(
            close(rig.heard(), 0.8),
            "the first frame's ticks may hear it"
        );
        assert_eq!(rig.fake.opened.get(), 2);
        assert!(close(rig.heard(), 0.0));
    }

    #[test]
    fn an_output_lost_while_asleep_opens_no_microphone() {
        let mut rig = Rig::new();
        rig.listen();
        rig.audio.set_awake(false);
        rig.fake.lost.set(true);
        rig.audio.set_awake(true);
        rig.listen();
        assert!(!rig.settings.microphone);
        assert_eq!(rig.fake.opened.get(), 1);
    }

    #[test]
    fn a_failure_turns_the_setting_off_and_a_lost_output_after_it_changes_nothing() {
        let mut rig = Rig::new();
        rig.listen();
        *rig.fake.state.borrow_mut() = MicrophoneState::Failed(MicrophoneError::NotAllowed);
        rig.listen();
        assert!(!rig.settings.microphone);
        assert_eq!(rig.fake.live.get(), 0);
        rig.fake.lost.set(true);
        rig.frame();
        rig.listen();
        assert!(!rig.settings.microphone);
        assert_eq!(rig.fake.opened.get(), 1);
        // The player turns it on again.
        *rig.fake.state.borrow_mut() = MicrophoneState::Open;
        rig.fake.lost.set(false);
        rig.settings.microphone = true;
        rig.now += RETRY_INTERVAL;
        rig.frame();
        rig.listen();
        assert!(rig.settings.microphone);
        assert_eq!(rig.fake.live.get(), 1);
    }

    #[test]
    fn a_lost_output_turns_the_setting_off_though_it_opens_again_at_once() {
        let mut rig = Rig::new();
        rig.listen();
        // Seen by `frame` first, which also opens the output again, a second
        // after the last attempt.
        rig.now += RETRY_INTERVAL;
        rig.fake.lost.set(true);
        rig.frame();
        assert_eq!(rig.fake.live.get(), 0, "released as soon as it is seen");
        rig.fake.lost.set(false);
        rig.frame();
        assert!(rig.audio.output.is_some());
        *rig.fake.state.borrow_mut() = MicrophoneState::Failed(MicrophoneError::NoDevice);
        rig.listen();
        assert!(!rig.settings.microphone);
        assert_eq!(rig.fake.opened.get(), 1, "none opens by itself");
    }

    #[test]
    fn a_loss_with_the_setting_off_leaves_a_later_turn_on_to_wait() {
        let mut rig = Rig::new();
        rig.settings.microphone = false;
        rig.fake.lost.set(true);
        rig.frame();
        rig.fake.lost.set(false);
        rig.settings.microphone = true;
        rig.listen();
        assert!(rig.settings.microphone);
        rig.now += RETRY_INTERVAL;
        rig.frame();
        rig.listen();
        assert_eq!(rig.fake.live.get(), 1);
    }

    #[test]
    fn an_output_that_will_never_open_turns_the_setting_off() {
        let mut rig = Rig::new();
        rig.fake.no_output.set(true);
        rig.audio = Audio::with_devices(Vec::new(), FakeDevices(Rc::clone(&rig.fake)));
        rig.audio.start(rig.now);
        rig.listen();
        assert!(!rig.settings.microphone);
        assert_eq!(rig.fake.opened.get(), 0);
    }

    #[test]
    fn a_press_resumes_the_capture() {
        let mut rig = Rig::new();
        rig.audio.press(rig.now);
        assert_eq!(rig.fake.resumed.get(), 0);
        rig.listen();
        rig.audio.press(rig.now);
        assert_eq!(rig.fake.resumed.get(), 1);
    }

    #[test]
    fn a_benchmark_opens_nothing() {
        let mut rig = Rig::new();
        rig.audio = Audio::with_devices(Vec::new(), FakeDevices(Rc::clone(&rig.fake)));
        rig.audio.disable();
        rig.audio.start(rig.now);
        rig.audio.press(rig.now);
        rig.listen();
        assert!(rig.audio.output.is_none());
        assert_eq!(rig.fake.opened.get(), 0);
        assert!(!rig.audio.schedule.due(at(rig.now, 60_000)));
    }

    #[test]
    fn the_sounds_decode_in_order_and_a_broken_one_is_named() {
        let sound = |name: &str, wav: &[u8]| SoundDef {
            name: name.to_owned(),
            wav: wav.to_vec(),
        };
        assert_eq!(decode(&[]).map(|clips| clips.len()), Ok(0));
        let (name, error) = decode(&[sound("test:broken", b"no")]).unwrap_err();
        assert_eq!(name, "test:broken");
        assert!(matches!(error, SoundError::Decode(_)), "{error:?}");
    }
}
