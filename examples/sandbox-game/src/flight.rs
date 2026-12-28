//! Camera flights: a recorded path played back with F, recorded with R and
//! flown as the benchmark, with the file format that holds one, and the
//! vertical flight, computed in code, that only the benchmark flies.
//!
//! A flight is a pose (position, yaw, pitch) per tick at the rate it was
//! recorded at. The file is little-endian: `HVFL`, `u16` version 1, `u16` tick
//! rate, `u32` count of poses, then five `f32` a pose (x, y, z, yaw, pitch).
//! The committed one, `assets/flights/default.flight`, is embedded in the
//! binary, so it plays on the web too.
//!
//! [`Pilot`] decides on each tick who flies the camera: the player, or the
//! flight. It holds no camera of its own; the game applies the poses it
//! returns and hands it the poses to record.

use std::f32::consts::{PI, TAU};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use hive_api::TickRate;
use hive_api::math::Vec3;

use super::MAX_PITCH;

/// The first bytes of a flight file.
const MAGIC: &[u8; 4] = b"HVFL";

/// The version of the format.
const VERSION: u16 = 1;

/// Magic, version, tick rate and count.
const HEADER_BYTES: usize = 12;

/// Five `f32`.
const POSE_BYTES: usize = 20;

/// The longest flight, in seconds, set by the M7 plan: at 30 Hz its file is
/// 54 KB, under the 64 KB of a plain asset (ADR 0017).
pub(super) const MAX_SECONDS: u32 = 90;

/// Ticks the benchmark holds the first pose before it flies, set by the M7
/// plan: 5 s at 30 Hz, for the window to settle and the view to load. The
/// benchmark leaves their frames out.
pub const HOLD_TICKS: u32 = 150;

/// The flight F plays and the benchmark flies.
const DEFAULT_FLIGHT: &[u8] = include_bytes!("../assets/flights/default.flight");

// The vertical flight, set by the M8b plan: down through the ground and then up
// into the sky, which the recorded flight never does. 1540 m of travel, 540
// down and 1000 up, at 40 m/s are 38.5 s.

/// Its poses a second.
const VERTICAL_HZ: u32 = 30;

/// Where it starts: the terrain's camera start, written out so that the flight
/// does not change with it.
const VERTICAL_START: Vec3 = Vec3::new(0.0, 140.0, 200.0);

/// The height it descends to, and the one it then climbs to.
const VERTICAL_BOTTOM: f32 = -400.0;
const VERTICAL_TOP: f32 = 600.0;

/// Metres a second, up or down, and eastwards (+X).
const VERTICAL_SPEED: f32 = 40.0;
const VERTICAL_DRIFT: f32 = 5.0;

/// The elevation it looks at throughout, a little down, with yaw 0.
const VERTICAL_PITCH: f32 = -0.3;

/// Where the camera is and where it looks, on one tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pose {
    pub(super) position: Vec3,
    /// Heading in radians about +Y, as `Sandbox::yaw`.
    pub(super) yaw: f32,
    /// Elevation in radians, as `Sandbox::pitch`.
    pub(super) pitch: f32,
}

/// Why a file is not a flight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FlightError {
    /// Shorter than a header, or without `HVFL` at the start.
    NotAFlight,
    /// A version other than 1.
    Version(u16),
    /// A tick rate the engine does not have.
    Rate(u16),
    /// No pose, or more than [`MAX_SECONDS`] of them.
    Count(u32),
    /// The file is not as long as its count says.
    Length,
    /// The pose of this index has a number that is not finite, or a pitch
    /// beyond the game's limit.
    Pose(usize),
}

/// A recorded flight: at least one pose per tick of its rate.
#[derive(Clone, Debug, PartialEq)]
pub struct Flight {
    rate: TickRate,
    /// Never empty.
    poses: Vec<Pose>,
}

impl Flight {
    /// The committed flight.
    ///
    /// # Panics
    ///
    /// If the embedded file is not a flight, which a test rules out.
    pub fn embedded() -> Self {
        Self::parse(DEFAULT_FLIGHT).expect("the committed flight is valid")
    }

    /// The vertical flight: from (0, 140, 200) down to y = -400 and up to 600
    /// at 40 m/s, drifting east at 5 m/s, looking the same way throughout.
    ///
    /// # Panics
    ///
    /// Never: its rate is one the engine has.
    pub fn vertical() -> Self {
        let rate = TickRate::new(VERTICAL_HZ).expect("VERTICAL_HZ is a valid tick rate");
        let hz = VERTICAL_HZ as f32;
        let descent = VERTICAL_START.y - VERTICAL_BOTTOM;
        // Both are whole: 405 ticks down and 750 up.
        let down = (descent * hz / VERTICAL_SPEED) as u16;
        let up = ((VERTICAL_TOP - VERTICAL_BOTTOM) * hz / VERTICAL_SPEED) as u16;
        // Each pose from its tick, not from the one before, so that no error
        // adds up.
        let poses = (0..=down + up)
            .map(|tick| {
                let after = f32::from(tick);
                let travelled = after * VERTICAL_SPEED / hz;
                let y = if tick <= down {
                    VERTICAL_START.y - travelled
                } else {
                    VERTICAL_BOTTOM + (travelled - descent)
                };
                let x = VERTICAL_START.x + after * VERTICAL_DRIFT / hz;
                Pose {
                    position: Vec3::new(x, y, VERTICAL_START.z),
                    yaw: 0.0,
                    pitch: VERTICAL_PITCH,
                }
            })
            .collect();
        Self { rate, poses }
    }

    /// Reads a flight file.
    ///
    /// # Errors
    ///
    /// The [`FlightError`] of the first thing wrong with `bytes`.
    pub(super) fn parse(bytes: &[u8]) -> Result<Self, FlightError> {
        if bytes.len() < HEADER_BYTES || !bytes.starts_with(MAGIC) {
            return Err(FlightError::NotAFlight);
        }
        let word = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        let version = word(4);
        if version != VERSION {
            return Err(FlightError::Version(version));
        }
        let hz = word(6);
        let rate = TickRate::new(u32::from(hz)).ok_or(FlightError::Rate(hz))?;
        let count = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        if count == 0 || count > MAX_SECONDS * rate.hz() {
            return Err(FlightError::Count(count));
        }
        let body = &bytes[HEADER_BYTES..];
        if body.len() != count as usize * POSE_BYTES {
            return Err(FlightError::Length);
        }
        let poses = body
            .chunks_exact(POSE_BYTES)
            .enumerate()
            .map(|(index, pose)| {
                let mut numbers = [0.0; 5];
                for (number, four) in numbers.iter_mut().zip(pose.chunks_exact(4)) {
                    *number = f32::from_le_bytes([four[0], four[1], four[2], four[3]]);
                }
                let [x, y, z, yaw, pitch] = numbers;
                let finite = numbers.iter().all(|number| number.is_finite());
                if !finite || pitch.abs() > MAX_PITCH {
                    return Err(FlightError::Pose(index));
                }
                Ok(Pose {
                    position: Vec3::new(x, y, z),
                    yaw,
                    pitch,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { rate, poses })
    }

    /// The tick rate it was recorded at.
    pub fn rate(&self) -> TickRate {
        self.rate
    }

    /// Its length in ticks of its own rate: the number of its poses.
    pub fn ticks(&self) -> usize {
        self.poses.len()
    }

    /// Where it starts.
    pub(super) fn first(&self) -> Pose {
        self.poses[0]
    }

    /// The pose `phase / hz` poses into the flight, for a game at `hz` ticks a
    /// second: whole numbers, so that at the flight's own rate every tick is
    /// exactly a recorded pose.
    ///
    /// Between two poses the position and the pitch are interpolated in a line
    /// and the yaw the short way round. From the last pose on it is the last
    /// one, so that a repeating flight cuts to its start instead of sweeping
    /// back.
    fn sample(&self, phase: u64, hz: u32) -> Pose {
        let hz = u64::from(hz);
        let index = (phase / hz) as usize;
        let last = self.poses.len() - 1;
        if index >= last {
            return self.poses[last];
        }
        let from = self.poses[index];
        let fraction = (phase % hz) as f32 / hz as f32;
        if fraction == 0.0 {
            return from;
        }
        let to = self.poses[index + 1];
        let turn = (to.yaw - from.yaw + PI).rem_euclid(TAU) - PI;
        Pose {
            position: from.position.lerp(to.position, fraction),
            yaw: (from.yaw + turn * fraction).rem_euclid(TAU),
            pitch: from.pitch + (to.pitch - from.pitch) * fraction,
        }
    }
}

/// The bytes of a flight file of `poses` recorded at `rate`.
fn encode(rate: TickRate, poses: &[Pose]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER_BYTES + poses.len() * POSE_BYTES);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&VERSION.to_le_bytes());
    // `TickRate::MAX_HZ` is 240, and a recording is at most 90 s of it.
    bytes.extend_from_slice(&(rate.hz() as u16).to_le_bytes());
    bytes.extend_from_slice(&(poses.len() as u32).to_le_bytes());
    for pose in poses {
        let Vec3 { x, y, z } = pose.position;
        for number in [x, y, z, pose.yaw, pose.pitch] {
            bytes.extend_from_slice(&number.to_le_bytes());
        }
    }
    bytes
}

/// The poses of a recording, shared between the game, which fills it, and the
/// launcher, which takes its file once the window has closed.
#[derive(Clone, Debug, Default)]
pub struct Recording(Arc<Mutex<Vec<Pose>>>);

impl Recording {
    /// The bytes of the flight file of what was recorded at `rate`, and its
    /// number of poses; `None` when nothing was recorded.
    pub fn file(&self, rate: TickRate) -> Option<(usize, Vec<u8>)> {
        let poses = self.lock();
        (!poses.is_empty()).then(|| (poses.len(), encode(rate, &poses)))
    }

    /// The poses. A panic of whoever held the lock leaves whole poses, so they
    /// are still good.
    fn lock(&self) -> MutexGuard<'_, Vec<Pose>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Who flies the camera.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// The player.
    Free,
    /// The flight, repeating; `phase` is as in [`Flight::sample`].
    Playing { phase: u64 },
    /// The flight as the benchmark flies it: held at its start for
    /// [`HOLD_TICKS`], then once through; `ticks` have run.
    Benchmark { ticks: u64 },
    /// The player, with every pose kept.
    Recording,
}

/// The pose a flight gives a tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Flown {
    pub(super) pose: Pose,
    /// The camera jumped here: there is nothing to interpolate from.
    pub(super) cut: bool,
}

/// Starts, stops and records flights, one tick at a time.
#[derive(Debug)]
pub(super) struct Pilot {
    /// `None` in a world with no flight.
    flight: Option<Flight>,
    /// `None` without `--record`.
    recording: Option<Recording>,
    mode: Mode,
    /// The game's ticks per second.
    hz: u32,
}

impl Pilot {
    /// A pilot with the player flying.
    pub(super) fn new(flight: Option<Flight>) -> Self {
        Self {
            flight,
            recording: None,
            mode: Mode::Free,
            hz: TickRate::DEFAULT.hz(),
        }
    }

    /// Sets the game's tick rate.
    pub(super) fn set_rate(&mut self, hz: u32) {
        self.hz = hz;
    }

    /// Lets R record into `recording`.
    pub(super) fn record_into(&mut self, recording: Recording) {
        self.recording = Some(recording);
    }

    /// Flies the flight as the benchmark does from the next tick on, and
    /// returns where it starts; `None`, and nothing changes, without a flight.
    pub(super) fn benchmark(&mut self) -> Option<Pose> {
        let start = self.flight.as_ref()?.first();
        self.mode = Mode::Benchmark { ticks: 0 };
        Some(start)
    }

    /// Whether the flight has the camera, so the movement keys and the mouse
    /// do nothing.
    pub(super) fn flying(&self) -> bool {
        matches!(self.mode, Mode::Playing { .. } | Mode::Benchmark { .. })
    }

    /// How many ticks the benchmark's flight had been moving on the latest
    /// tick, 0 on the last tick it held its start; `None` before that, once
    /// its flight is over, and outside the benchmark.
    pub(super) fn benchmarked(&self) -> Option<u64> {
        let (Mode::Benchmark { ticks }, Some(flight)) = (self.mode, &self.flight) else {
            return None;
        };
        // `ticks` counts the latest one.
        let moving = ticks.checked_sub(1 + u64::from(HOLD_TICKS))?;
        let length = flight.ticks() as u64 * u64::from(self.hz);
        (moving * u64::from(flight.rate.hz()) < length).then_some(moving)
    }

    /// Whether poses are being recorded.
    pub(super) fn recording(&self) -> bool {
        self.mode == Mode::Recording
    }

    /// Takes a tick's presses of F (`play`) and R (`record`) and returns where
    /// the flight puts the camera on this tick, or `None` if the player flies.
    ///
    /// F does nothing without a flight, while recording or in the benchmark;
    /// R does nothing without a recording to fill or while a flight flies.
    pub(super) fn tick(&mut self, play: bool, record: bool) -> Option<Flown> {
        match self.mode {
            Mode::Free => {
                if play && let Some(flight) = &self.flight {
                    self.mode = Mode::Playing { phase: 0 };
                    return Some(Flown {
                        pose: flight.first(),
                        cut: true,
                    });
                }
                if record && let Some(recording) = &self.recording {
                    recording.lock().clear();
                    self.mode = Mode::Recording;
                }
                None
            }
            Mode::Recording => {
                if record {
                    self.mode = Mode::Free;
                }
                None
            }
            Mode::Playing { phase } => {
                if play {
                    self.mode = Mode::Free;
                    return None;
                }
                let flight = self.flight.as_ref()?;
                let period = flight.ticks() as u64 * u64::from(self.hz);
                let next = phase + u64::from(flight.rate.hz());
                let phase = next % period;
                self.mode = Mode::Playing { phase };
                Some(Flown {
                    pose: flight.sample(phase, self.hz),
                    cut: next >= period,
                })
            }
            Mode::Benchmark { ticks } => {
                let flight = self.flight.as_ref()?;
                self.mode = Mode::Benchmark { ticks: ticks + 1 };
                // Past the end, `sample` holds the last pose.
                let phase =
                    ticks.saturating_sub(u64::from(HOLD_TICKS)) * u64::from(flight.rate.hz());
                Some(Flown {
                    pose: flight.sample(phase, self.hz),
                    cut: false,
                })
            }
        }
    }

    /// Keeps `pose`, where the player's tick left the camera, if recording,
    /// and stops the recording once it is [`MAX_SECONDS`] long.
    pub(super) fn record(&mut self, pose: Pose) {
        if self.mode != Mode::Recording {
            return;
        }
        if let Some(recording) = &self.recording {
            let mut poses = recording.lock();
            poses.push(pose);
            if poses.len() >= (MAX_SECONDS * self.hz) as usize {
                self.mode = Mode::Free;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use hive::math::Vec2;
    use hive::{Button, Color, Frame, PresentInput, Runner};

    use super::*;
    use crate::tests::{camera_of, fly};
    use crate::{RECORDING_COLOR, Sandbox, WorldKind, orientation};

    /// Three poses that turn from just left of -Z to just right of it, across
    /// the wrap of the yaw.
    fn short() -> Flight {
        let pose = |x: f32, yaw: f32, pitch: f32| Pose {
            position: Vec3::new(x, 100.0, -x),
            yaw,
            pitch,
        };
        Flight {
            rate: TickRate::new(30).unwrap(),
            poses: vec![
                pose(0.0, 0.2, -0.1),
                pose(10.0, TAU - 0.2, -0.3),
                pose(20.0, TAU - 0.6, -0.5),
            ],
        }
    }

    fn bytes_of(flight: &Flight) -> Vec<u8> {
        encode(flight.rate, &flight.poses)
    }

    #[test]
    fn a_flight_round_trips_through_its_bytes() {
        let flight = short();
        let bytes = bytes_of(&flight);
        assert_eq!(bytes.len(), 12 + 3 * 20);
        assert_eq!(&bytes[..12], b"HVFL\x01\0\x1e\0\x03\0\0\0");
        // The second pose's x.
        assert_eq!(bytes[32..36], 10.0_f32.to_le_bytes());
        assert_eq!(Flight::parse(&bytes), Ok(flight));
    }

    #[test]
    fn bad_files_are_refused() {
        let good = bytes_of(&short());
        let with = |at: usize, new: &[u8]| {
            let mut bytes = good.clone();
            bytes[at..at + new.len()].copy_from_slice(new);
            Flight::parse(&bytes).unwrap_err()
        };
        assert_eq!(Flight::parse(&[]), Err(FlightError::NotAFlight));
        assert_eq!(Flight::parse(&good[..11]), Err(FlightError::NotAFlight));
        assert_eq!(with(0, b"X"), FlightError::NotAFlight);
        assert_eq!(with(4, &[2, 0]), FlightError::Version(2));
        assert_eq!(with(6, &[0, 0]), FlightError::Rate(0));
        assert_eq!(with(6, &[241, 0]), FlightError::Rate(241));
        assert_eq!(with(8, &[0, 0, 0, 0]), FlightError::Count(0));
        // 90 s at 30 Hz are 2700 poses.
        assert_eq!(with(8, &2701_u32.to_le_bytes()), FlightError::Count(2701));
        assert_eq!(with(8, &2700_u32.to_le_bytes()), FlightError::Length);
        assert_eq!(
            with(8, &u32::MAX.to_le_bytes()),
            FlightError::Count(u32::MAX)
        );
        assert_eq!(
            Flight::parse(&good[..good.len() - 1]),
            Err(FlightError::Length)
        );
        let mut longer = good.clone();
        longer.push(0);
        assert_eq!(Flight::parse(&longer), Err(FlightError::Length));
        // The second pose starts at byte 32: x, y, z, yaw, pitch.
        for (offset, number) in [
            (0, f32::NAN),
            (4, f32::INFINITY),
            (12, f32::NEG_INFINITY),
            (16, f32::NAN),
            (16, 1.6),
            (16, -1.6),
        ] {
            assert_eq!(
                with(32 + offset, &number.to_le_bytes()),
                FlightError::Pose(1),
                "{offset} {number}"
            );
        }
        // The limit itself is a view of the game.
        let mut limit = short();
        limit.poses[0].pitch = -MAX_PITCH;
        assert!(Flight::parse(&bytes_of(&limit)).is_ok());
    }

    #[test]
    fn the_committed_flight_loads() {
        let flight = Flight::parse(DEFAULT_FLIGHT).unwrap();
        assert!(flight.ticks() as u32 <= MAX_SECONDS * flight.rate().hz());
        for pose in &flight.poses {
            assert!(pose.position.is_finite() && pose.yaw.is_finite());
            assert!(pose.pitch.abs() <= MAX_PITCH);
        }
    }

    #[test]
    fn the_vertical_flight_goes_down_and_then_up_at_a_steady_speed() {
        let flight = Flight::vertical();
        assert_eq!(flight.rate().hz(), 30);
        // 38.5 s of ticks, and the pose it starts at.
        assert_eq!(flight.ticks(), 1155 + 1);
        assert_eq!(flight.first().position, Vec3::new(0.0, 140.0, 200.0));
        // 540 m down at 40 m/s are 405 ticks.
        assert_eq!(flight.poses[405].position, Vec3::new(67.5, -400.0, 200.0));
        assert_eq!(flight.poses[1155].position, Vec3::new(192.5, 600.0, 200.0));
        for (tick, pair) in flight.poses.windows(2).enumerate() {
            let step = pair[1].position - pair[0].position;
            let climb = if tick < 405 { -40.0 } else { 40.0 };
            let want = Vec3::new(5.0, climb, 0.0) / 30.0;
            assert!((step - want).length() < 1e-4, "tick {tick}: {step}");
        }
        for pose in &flight.poses {
            assert_eq!((pose.yaw, pose.pitch), (0.0, -0.3));
        }
    }

    /// The pose of each of the next `n` ticks of a playing pilot.
    fn flown(pilot: &mut Pilot, n: usize) -> Vec<Flown> {
        (0..n)
            .map(|_| pilot.tick(false, false).expect("the flight flies"))
            .collect()
    }

    fn playing(hz: u32) -> (Pilot, Flown) {
        let mut pilot = Pilot::new(Some(short()));
        pilot.set_rate(hz);
        let start = pilot.tick(true, false).unwrap();
        (pilot, start)
    }

    #[test]
    fn playback_passes_through_every_pose_and_cuts_when_it_repeats() {
        let poses = short().poses;
        // At the flight's rate, a pose a tick.
        let (mut pilot, start) = playing(30);
        assert!(start.cut && pilot.flying());
        assert_eq!(start.pose, poses[0]);
        let ticks = flown(&mut pilot, 6);
        let got: Vec<Pose> = ticks.iter().map(|f| f.pose).collect();
        assert_eq!(
            got,
            [poses[1], poses[2], poses[0], poses[1], poses[2], poses[0]]
        );
        let cuts: Vec<bool> = ticks.iter().map(|f| f.cut).collect();
        assert_eq!(cuts, [false, false, true, false, false, true]);
        // At twice the rate, every other tick is a pose, and the last is held
        // for its whole tick before the cut.
        let (mut pilot, _) = playing(60);
        let ticks = flown(&mut pilot, 6);
        assert_eq!(ticks[1].pose, poses[1]);
        assert_eq!(ticks[3].pose, poses[2]);
        assert_eq!(ticks[4].pose, poses[2], "no sweep back");
        assert_eq!((ticks[5].pose, ticks[5].cut), (poses[0], true));
        assert_eq!(ticks[2].pose.position, Vec3::new(15.0, 100.0, -15.0));
        assert!((ticks[2].pose.pitch + 0.4).abs() < 1e-6);
        // At half the rate, a flight tick is two of the file's.
        let (mut pilot, _) = playing(15);
        let ticks = flown(&mut pilot, 2);
        assert_eq!(ticks[0].pose, poses[2]);
        assert!(ticks[1].cut);
    }

    #[test]
    fn playback_turns_the_short_way() {
        let (mut pilot, _) = playing(60);
        // Halfway from 0.2 to -0.2 is 0, not half a turn away.
        let half = flown(&mut pilot, 1)[0].pose.yaw;
        assert!(half.min(TAU - half) < 1e-5, "{half}");
        // The other direction, across the wrap too.
        let mut back = short();
        back.poses.reverse();
        let halfway = back.sample(90, 60).yaw;
        assert!(halfway.min(TAU - halfway) < 1e-5, "{halfway}");
    }

    #[test]
    fn the_benchmark_holds_the_start_and_flies_once() {
        let poses = short().poses;
        let mut pilot = Pilot::new(Some(short()));
        assert_eq!(pilot.benchmark(), Some(poses[0]));
        pilot.record_into(Recording::default());
        let ticks: Vec<Pose> = (0..HOLD_TICKS + 6)
            // F and R pressed all along do nothing.
            .map(|_| pilot.tick(true, true).unwrap().pose)
            .collect();
        let hold = HOLD_TICKS as usize;
        assert!(ticks[..=hold].iter().all(|&pose| pose == poses[0]));
        assert_eq!(ticks[hold + 1], poses[1]);
        assert!(ticks[hold + 2..].iter().all(|&pose| pose == poses[2]));
        assert!(!pilot.recording());
        assert_eq!(Pilot::new(None).benchmark(), None);
    }

    #[test]
    fn the_benchmark_counts_the_ticks_its_flight_has_moved() {
        // 3 poses at 30 Hz, flown by a game at 60: 6 ticks.
        let mut pilot = Pilot::new(Some(short()));
        pilot.set_rate(60);
        assert_eq!(pilot.benchmarked(), None, "the player flies");
        pilot.benchmark();
        assert_eq!(pilot.benchmarked(), None, "no tick has run");
        let counted: Vec<Option<u64>> = (0..HOLD_TICKS + 8)
            .map(|_| {
                pilot.tick(false, false);
                pilot.benchmarked()
            })
            .collect();
        let hold = HOLD_TICKS as usize;
        assert!(counted[..hold].iter().all(Option::is_none));
        let moving: Vec<Option<u64>> = (0..6).map(Some).chain([None, None]).collect();
        assert_eq!(counted[hold..], moving);
    }

    /// The shapes world, which is quick to step, given `flight` and, with
    /// `record`, a recording.
    fn runner(flight: Option<Flight>, record: Option<&Recording>) -> Runner<Sandbox> {
        let mut game = Sandbox::new(WorldKind::Shapes);
        game.pilot = Pilot::new(flight);
        if let Some(recording) = record {
            game.pilot.record_into(recording.clone());
        }
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        r.step();
        r
    }

    fn pose_of(r: &Runner<Sandbox>) -> Pose {
        let game = r.simulation().game();
        Pose {
            position: game.position,
            yaw: game.yaw,
            pitch: game.pitch,
        }
    }

    #[test]
    fn only_the_terrain_world_has_a_flight() {
        assert_eq!(
            Sandbox::new(WorldKind::Terrain).pilot.flight,
            Some(Flight::embedded())
        );
        assert_eq!(Sandbox::new(WorldKind::Shapes).pilot.flight, None);
    }

    #[test]
    fn f_plays_the_flight_and_gives_control_back_where_it_stopped() {
        let mut r = runner(Some(short()), None);
        let poses = short().poses;
        fly(&mut r, &[Button::F], Vec2::ZERO);
        assert_eq!(pose_of(&r), poses[0]);
        // A cut: no sweep from where the player was.
        assert_eq!(camera_of(&r, 0.0, Vec2::ZERO).position, poses[0].position);
        // Movement keys and the mouse do nothing.
        let look = Vec2::new(300.0, 100.0);
        fly(&mut r, &[Button::W, Button::E], look);
        assert_eq!(pose_of(&r), poses[1]);
        let shown = camera_of(&r, 1.0, look);
        assert_eq!(shown.position, poses[1].position);
        assert_eq!(shown.rotation, orientation(poses[1].yaw, poses[1].pitch));
        // Between ticks the position is interpolated.
        assert_eq!(
            camera_of(&r, 0.5, Vec2::ZERO).position,
            poses[0].position.lerp(poses[1].position, 0.5)
        );
        fly(&mut r, &[Button::F], Vec2::ZERO);
        assert_eq!(pose_of(&r), poses[1], "the camera stays");
        fly(&mut r, &[Button::Space], Vec2::ZERO);
        let moved = pose_of(&r).position - poses[1].position;
        assert!(moved.y > 0.0 && moved.x == 0.0, "{moved}");
        // And F starts again from the beginning.
        fly(&mut r, &[Button::F], Vec2::ZERO);
        assert_eq!(pose_of(&r), poses[0]);
    }

    #[test]
    fn a_repeating_flight_cuts_on_screen() {
        let mut r = runner(Some(short()), None);
        fly(&mut r, &[Button::F], Vec2::ZERO);
        for _ in 0..3 {
            fly(&mut r, &[], Vec2::ZERO);
        }
        let start = short().poses[0].position;
        for alpha in [0.0, 0.5, 1.0] {
            assert_eq!(camera_of(&r, alpha, Vec2::ZERO).position, start);
        }
    }

    #[test]
    fn f_does_nothing_without_a_flight() {
        let mut r = runner(None, None);
        let before = pose_of(&r);
        fly(&mut r, &[Button::F], Vec2::ZERO);
        assert_eq!(pose_of(&r), before);
        assert!(!r.simulation().game().pilot.flying());
    }

    fn color_of(r: &Runner<Sandbox>) -> Color {
        let mut frame = Frame::default();
        r.simulation().present(&PresentInput::default(), &mut frame);
        frame.clear_color
    }

    #[test]
    fn r_records_the_flight_on_a_red_background() {
        let recording = Recording::default();
        let mut r = runner(Some(short()), Some(&recording));
        assert_ne!(color_of(&r), RECORDING_COLOR);
        fly(&mut r, &[Button::R], Vec2::ZERO);
        assert_eq!(color_of(&r), RECORDING_COLOR);
        let mut want = vec![pose_of(&r)];
        // F does nothing while recording.
        fly(&mut r, &[Button::F, Button::W], Vec2::new(50.0, 0.0));
        want.push(pose_of(&r));
        assert!(!r.simulation().game().pilot.flying());
        fly(&mut r, &[Button::R], Vec2::ZERO);
        assert_ne!(color_of(&r), RECORDING_COLOR);
        fly(&mut r, &[Button::W], Vec2::ZERO);
        assert_eq!(*recording.lock(), want);
        // Starting again discards the last.
        fly(&mut r, &[Button::R], Vec2::ZERO);
        assert_eq!(*recording.lock(), [pose_of(&r)]);
    }

    #[test]
    fn r_does_nothing_in_playback_or_without_a_recording() {
        let recording = Recording::default();
        let mut r = runner(Some(short()), Some(&recording));
        fly(&mut r, &[Button::F], Vec2::ZERO);
        fly(&mut r, &[Button::R], Vec2::ZERO);
        assert!(r.simulation().game().pilot.flying());
        assert!(!r.simulation().game().pilot.recording());
        assert!(recording.lock().is_empty());
        let mut r = runner(Some(short()), None);
        fly(&mut r, &[Button::R], Vec2::ZERO);
        assert!(!r.simulation().game().pilot.recording());
        assert_ne!(color_of(&r), RECORDING_COLOR);
    }

    #[test]
    fn a_recording_stops_by_itself_after_ninety_seconds() {
        let recording = Recording::default();
        let mut pilot = Pilot::new(None);
        pilot.set_rate(2);
        pilot.record_into(recording.clone());
        pilot.tick(false, true);
        let pose = short().poses[0];
        for _ in 0..179 {
            pilot.record(pose);
            pilot.tick(false, false);
        }
        assert!(pilot.recording());
        pilot.record(pose);
        assert!(!pilot.recording());
        pilot.record(pose);
        assert_eq!(recording.lock().len(), 180);
    }

    #[test]
    fn a_recording_gives_a_flight_file_and_an_empty_one_gives_none() {
        let recording = Recording::default();
        let rate = short().rate();
        assert_eq!(recording.file(rate), None);
        recording.lock().extend(short().poses);
        let (poses, bytes) = recording.file(rate).unwrap();
        assert_eq!(poses, 3);
        assert_eq!(Flight::parse(&bytes), Ok(short()));
    }
}
