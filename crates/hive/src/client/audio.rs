//! The sounds of the game, heard from the frame's camera (ADR 0027, ADR 0028):
//! joins `hive-audio`'s mixer to `hive-platform`'s device and casts the rays
//! both need.
//!
//! [`Audio`] owns the decoded clips, the output, the [`Voices`] and the
//! [`Room`]. Once a frame it takes the requests the ticks made, starts them and
//! says how every sound under way is heard now. When to open the device, to try
//! again and to give up is decided by [`Schedule`], which touches no device.

use std::time::Duration;

use hive_assets::{SoundClip, SoundError};
use hive_audio::{AUDIO, AUDIO_MIX, AUDIO_VOICES, AudioSettings, Hearing, Room, Voices};
use hive_diagnostics::{Metrics, Stopwatch};
use hive_platform::audio::AudioOutput;
use hive_platform::time::Instant;

use crate::math::Vec3;
use crate::{Camera, Game, Ray, Runner, SoundDef, SoundPlay, World, WorldPos};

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
pub(super) fn occluded(world: &World, listener: Vec3, source: Vec3) -> bool {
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
struct Output {
    device: AudioOutput,
    voices: Voices,
}

/// The sound of a run of the game.
pub(super) struct Audio {
    // Before `clips`: the mixer is dropped with the output, while the list
    // still holds every clip, so its thread frees none.
    output: Option<Output>,
    /// By the index of their [`SoundId`](crate::SoundId).
    clips: Vec<SoundClip>,
    room: Room,
    schedule: Schedule,
    /// Whether the loop is neither asleep nor hidden.
    awake: bool,
    /// The requests of the frame, kept for their allocation.
    requests: Vec<SoundPlay>,
    /// A failure to open was logged.
    failure_logged: bool,
}

impl Audio {
    /// The sound of a game with these clips. No output is opened until
    /// [`start`](Self::start) or [`press`](Self::press).
    pub(super) fn new(clips: Vec<SoundClip>) -> Self {
        Self {
            output: None,
            clips,
            room: Room::default(),
            schedule: Schedule::new(),
            awake: true,
            requests: Vec::new(),
            failure_logged: false,
        }
    }

    /// Makes this run one that never opens an output, as a benchmark is.
    pub(super) fn disable(&mut self) {
        self.output = None;
        self.schedule.never();
    }

    /// Opens the output now, if it may be.
    pub(super) fn start(&mut self, now: Instant) {
        self.schedule.allow();
        self.open(now);
    }

    /// A key or mouse press on the web, where a browser keeps sound off until
    /// one: opens the output at the first, and resumes it at the later ones.
    pub(super) fn press(&mut self, now: Instant) {
        match &self.output {
            Some(output) if self.awake => output.device.set_playing(true),
            _ => self.start(now),
        }
    }

    /// Pauses the output while the loop is asleep or hidden, and lets it go on
    /// after.
    pub(super) fn set_awake(&mut self, awake: bool) {
        if self.awake == awake {
            return;
        }
        self.awake = awake;
        if let Some(output) = &self.output {
            output.device.set_playing(awake);
        }
    }

    /// The sound of one frame, after its ticks: takes the requests of
    /// `runner`'s game, starts them as heard from `camera`, and updates the
    /// sounds under way. With no output the requests are discarded.
    ///
    /// Records [`AUDIO`], [`AUDIO_MIX`] (only if the device asked for samples
    /// since the last frame) and the gauge [`AUDIO_VOICES`].
    pub(super) fn frame<G: Game>(
        &mut self,
        now: Instant,
        runner: &mut Runner<G>,
        camera: &Camera,
        settings: AudioSettings,
        metrics: &mut Metrics,
    ) {
        let stopwatch = Stopwatch::start();
        if self.output.as_ref().is_some_and(|o| o.device.is_lost()) {
            // The mixer goes with the output, and the sounds under way with it.
            self.output = None;
            if self.schedule.lost(now) {
                log_gave_up();
            }
        }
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
        metrics.gauge(AUDIO_VOICES, playing as u64);
        metrics.record(AUDIO, stopwatch.elapsed());
    }

    /// Opens the output if the schedule says so.
    fn open(&mut self, now: Instant) {
        if !self.schedule.due(now) {
            return;
        }
        let mut voices = None;
        let device = AudioOutput::open(|rate| {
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

fn log_gave_up() {
    log::warn!(
        "the sound output was lost and {MAX_REOPENS} attempts in a row did not bring it back: \
         the game goes on in silence"
    );
}

#[cfg(test)]
mod tests {
    use hive_jobs::Jobs;
    use hive_world::{BlockId, BlockProperties, RegistryBuilder};

    use super::*;
    use crate::{Frame, PresentInput, Setup, SetupError, SoundId, TickInput, TickRate};

    /// A world with no block yet, and the block to fill it with.
    fn world() -> (World, BlockId) {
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
        (World::new(builder.build(), &Jobs::inline()), stone)
    }

    /// Fills the blocks of the three ranges.
    fn fill(
        world: &mut World,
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
    fn straight_is_blocked(world: &World, listener: Vec3, source: Vec3) -> bool {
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

    #[test]
    fn a_benchmark_opens_nothing() {
        let now = Instant::now();
        let mut audio = Audio::new(Vec::new());
        audio.disable();
        audio.start(now);
        audio.press(now);
        assert!(audio.output.is_none());
        assert!(!audio.schedule.due(at(now, 60_000)));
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
