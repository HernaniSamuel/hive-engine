//! What the sandbox sounds like (ADR 0027): its footsteps and landings, the
//! blocks it breaks and places, the blast of a crater, and the beacon.
//!
//! The game only says which sound, where, how loud and at what pitch, in
//! `tick`, with `World::play_sound`; the engine makes it heard from the camera.
//! The files are made from recordings (`assets/CREDITS.md`): for each of stone, dirt,
//! brick and grass two steps and the sound of its breaking, and the blast. The
//! scorched block of a crater, sand, snow, frost, wood, cactus and water have
//! the sounds of dirt, leaves and needles those of grass, and sandstone those of
//! stone.

use hive_api::math::{I64Vec3, Vec2, Vec3};
use hive_api::{
    ActionId, BlockId, Button, Setup, SetupError, SoundDef, SoundId, SoundPlay, World, WorldPos,
};

use super::Blocks;
use super::player::{self, Body};

/// How far the player walks between two steps, in metres (the M10a plan's).
const STRIDE: f32 = 2.2;

/// The volume of a step, also of the landing from a low height (the plan's).
const STEP_VOLUME: f32 = 0.5;

/// A fall below this many metres makes no sound on landing, and one of at least
/// [`LOUD_FALL`] a louder one (the plan's; a jump on flat ground is 1.25).
const HEARD_FALL: f32 = 0.5;
const LOUD_FALL: f32 = 2.0;

/// How far a step's pitch is from 1 at most (the plan's ±10 %).
const PITCH_SPREAD: f32 = 0.1;

/// The pitch of a block being placed, which plays the sound of its breaking
/// (the plan's).
const PLACE_PITCH: f32 = 1.4;

/// How far from the camera a blast is played at most, towards it, in metres
/// (the M18 plan's): the engine lets nothing past 48 m be heard, and a crater
/// can be blown much farther.
const BLAST_HEARD: f32 = 30.0;

/// The sounds of one block.
#[derive(Clone, Copy, Debug)]
pub(super) struct Material {
    block: BlockId,
    /// Its two steps, which alternate.
    steps: [SoundId; 2],
    /// Its breaking.
    broken: SoundId,
}

/// The sounds of the game's fourteen blocks.
#[derive(Clone, Copy, Debug)]
pub(super) struct Materials([Material; 14]);

impl Materials {
    /// Declares the twelve sounds, in the order stone, dirt, brick, grass, each
    /// with its two steps and then its breaking. The scorched block, sand,
    /// snow, frost, wood, cactus and water share those of dirt, leaves and
    /// needles those of grass, and sandstone those of stone.
    ///
    /// # Errors
    ///
    /// Those of [`Setup::sound`].
    pub(super) fn declare(setup: &mut Setup, blocks: Blocks) -> Result<Self, SetupError> {
        let mut material = |block, [first, second, broken]: [SoundDef; 3]| {
            Ok::<_, SetupError>(Material {
                block,
                steps: [setup.sound(&first)?, setup.sound(&second)?],
                broken: setup.sound(&broken)?,
            })
        };
        let stone = material(
            blocks.stone,
            [
                hive_api::sound!("sandbox:stone_step1", "assets/sounds/stone_step1.wav"),
                hive_api::sound!("sandbox:stone_step2", "assets/sounds/stone_step2.wav"),
                hive_api::sound!("sandbox:stone_break", "assets/sounds/stone_break.wav"),
            ],
        )?;
        let dirt = material(
            blocks.dirt,
            [
                hive_api::sound!("sandbox:dirt_step1", "assets/sounds/dirt_step1.wav"),
                hive_api::sound!("sandbox:dirt_step2", "assets/sounds/dirt_step2.wav"),
                hive_api::sound!("sandbox:dirt_break", "assets/sounds/dirt_break.wav"),
            ],
        )?;
        let brick = material(
            blocks.brick,
            [
                hive_api::sound!("sandbox:brick_step1", "assets/sounds/brick_step1.wav"),
                hive_api::sound!("sandbox:brick_step2", "assets/sounds/brick_step2.wav"),
                hive_api::sound!("sandbox:brick_break", "assets/sounds/brick_break.wav"),
            ],
        )?;
        let grass = material(
            blocks.grass,
            [
                hive_api::sound!("sandbox:grass_step1", "assets/sounds/grass_step1.wav"),
                hive_api::sound!("sandbox:grass_step2", "assets/sounds/grass_step2.wav"),
                hive_api::sound!("sandbox:grass_break", "assets/sounds/grass_break.wav"),
            ],
        )?;
        Ok(Self([
            stone,
            dirt,
            brick,
            grass,
            Material {
                block: blocks.scorched,
                ..dirt
            },
            Material {
                block: blocks.sand,
                ..dirt
            },
            Material {
                block: blocks.sandstone,
                ..stone
            },
            Material {
                block: blocks.snow,
                ..dirt
            },
            Material {
                block: blocks.frost,
                ..dirt
            },
            Material {
                block: blocks.wood,
                ..dirt
            },
            Material {
                block: blocks.leaves,
                ..grass
            },
            Material {
                block: blocks.needles,
                ..grass
            },
            Material {
                block: blocks.cactus,
                ..dirt
            },
            // Water sounds as sand does (the M22a plan).
            Material {
                block: blocks.water,
                ..dirt
            },
        ]))
    }

    /// The sounds of `block`; none for air.
    pub(super) fn of(self, block: BlockId) -> Option<Material> {
        self.0.into_iter().find(|material| material.block == block)
    }

    /// The sound of the block `block` being broken at `cell`.
    pub(super) fn broke(self, cell: WorldPos, block: BlockId, world: &mut World) {
        if let Some(material) = self.of(block) {
            play(world, material.broken, centre(cell), 1.0, 1.0);
        }
    }

    /// The sound of the block `block` being placed at `cell`.
    pub(super) fn placed(self, cell: WorldPos, block: BlockId, world: &mut World) {
        if let Some(material) = self.of(block) {
            play(world, material.broken, centre(cell), 1.0, PLACE_PITCH);
        }
    }
}

/// A block that ticks once a second, to hear where it is.
#[derive(Clone, Copy, Debug)]
struct Beacon {
    cell: WorldPos,
    /// Ticks until it sounds again.
    wait: u32,
}

/// The sounds that have a state: the steps and the beacon.
#[derive(Debug)]
pub(super) struct Sounds {
    materials: Materials,
    /// The action of T, which places the beacon and takes it away.
    pub(super) beacon_action: ActionId,
    /// Ticks between two sounds of the beacon: one second.
    period: u32,
    /// Metres walked since the last step, below [`STRIDE`].
    walked: f32,
    /// The highest the feet have been since they left the ground; `None` on it.
    peak: Option<f32>,
    /// Steps played, which picks the file and the pitch of the next: a count,
    /// not a clock, so that the same ticks give the same sounds.
    steps: u32,
    beacon: Option<Beacon>,
}

impl Sounds {
    /// Declares the beacon's button.
    ///
    /// # Errors
    ///
    /// Those of [`Setup::action`].
    pub(super) fn declare(setup: &mut Setup, materials: Materials) -> Result<Self, SetupError> {
        Ok(Self {
            materials,
            beacon_action: setup.action("sandbox:beacon", Button::T)?,
            period: setup.tick_rate().hz(),
            walked: 0.0,
            peak: None,
            steps: 0,
            beacon: None,
        })
    }

    /// Forgets the walk, on a tick the player does not walk.
    pub(super) fn rest(&mut self) {
        self.walked = 0.0;
        self.peak = None;
    }

    /// The steps of one tick of walking, which took the body from `before` to
    /// `after`.
    pub(super) fn walk(&mut self, before: Body, after: Body, world: &mut World) {
        if !after.on_ground {
            let peak = self.peak.unwrap_or(before.position.y);
            self.peak = Some(peak.max(after.position.y));
            return;
        }
        if let Some(peak) = self.peak.take() {
            // Heights, unlike the speed of the last tick, do not depend on the
            // tick rate.
            let fall = peak - after.position.y;
            if fall >= HEARD_FALL {
                let volume = if fall < LOUD_FALL {
                    STEP_VOLUME
                } else {
                    (0.4 + fall / 10.0).min(1.0)
                };
                self.walked = 0.0;
                self.step(after.position, volume, world);
                return;
            }
        }
        self.walked += Vec2::new(after.position.x, after.position.z)
            .distance(Vec2::new(before.position.x, before.position.z));
        if self.walked >= STRIDE {
            // The remainder, not the difference: a tick longer than a stride
            // must not leave steps to be played while standing still.
            self.walked %= STRIDE;
            self.step(after.position, STEP_VOLUME, world);
        }
    }

    /// One step of the block under `feet`.
    fn step(&mut self, feet: Vec3, volume: f32, world: &mut World) {
        let Some(material) = player::ground(feet, world).and_then(|block| self.materials.of(block))
        else {
            return;
        };
        let sound = material.steps[(self.steps % 2) as usize];
        // Eleven pitches from one end of the spread to the other, taken 7
        // apart: odd, so that each file gets all of them.
        let place = (self.steps.wrapping_mul(7) % 11) as f32 / 5.0 - 1.0;
        self.steps = self.steps.wrapping_add(1);
        play(world, sound, feet, volume, 1.0 + PITCH_SPREAD * place);
    }

    /// The beacon's tick. `pressed` is T, and `target` the block the player
    /// looks at, where a new beacon goes; a second press takes it away,
    /// wherever the player looks.
    pub(super) fn beacon(&mut self, pressed: bool, target: Option<WorldPos>, world: &mut World) {
        if pressed {
            self.beacon = match self.beacon {
                Some(_) => None,
                None => target.map(|cell| Beacon { cell, wait: 0 }),
            };
        }
        let Some(mut beacon) = self.beacon else {
            return;
        };
        let loaded = world.is_loaded(beacon.cell);
        let block = world.block(beacon.cell);
        if loaded && block == BlockId::AIR {
            self.beacon = None;
            return;
        }
        if beacon.wait == 0 {
            // Silent while its chunk is away; it keeps its time.
            if loaded && let Some(material) = self.materials.of(block) {
                play(world, material.broken, centre(beacon.cell), 1.0, 1.0);
            }
            beacon.wait = self.period;
        }
        beacon.wait -= 1;
        self.beacon = Some(beacon);
    }
}

/// Declares the sound of a blast.
///
/// # Errors
///
/// Those of [`Setup::sound`].
pub(super) fn declare_blast(setup: &mut Setup) -> Result<SoundId, SetupError> {
    setup.sound(&hive_api::sound!(
        "sandbox:blast",
        "assets/sounds/blast.wav"
    ))
}

/// The blast `sound` of a crater around `cell`, heard from `eye`: from the
/// crater, or from [`BLAST_HEARD`] towards it if that is farther.
pub(super) fn blast(sound: SoundId, eye: Vec3, cell: WorldPos, world: &mut World) {
    let towards = (centre(cell) - eye).clamp_length_max(BLAST_HEARD);
    play(world, sound, eye + towards, 1.0, 1.0);
}

/// The middle of a cell.
fn centre(cell: WorldPos) -> Vec3 {
    I64Vec3::from(cell).as_vec3() + Vec3::splat(0.5)
}

/// Asks the engine for one sound.
fn play(world: &mut World, sound: SoundId, position: Vec3, volume: f32, pitch: f32) {
    let asked = world.play_sound(&SoundPlay {
        sound,
        position,
        volume,
        pitch,
    });
    // The id is one `init` declared, and the game's numbers are finite.
    debug_assert!(asked.is_ok(), "{asked:?}");
}

#[cfg(test)]
mod tests {
    use hive::{Frame, Game, PresentInput, Runner, TickInput, TickRate};

    use super::*;
    use crate::editing::tests::hovering;
    use crate::flight::Pilot;
    use crate::player::tests::{Built, FLOOR, body, flying, game, hold, step, tap, walking};
    use crate::{Sandbox, WorldKind, looking};

    /// The middle of the top face of the shapes' floor block at (4, 0, 16),
    /// which is stone; the one at (3, 0, 16) is dirt.
    const TOP: Vec3 = Vec3::new(4.5, 1.0, 16.5);

    /// What was asked for since the last call, each with its sound's name.
    fn heard<G: Game>(r: &mut Runner<G>) -> Vec<(String, SoundPlay)> {
        let mut plays = Vec::new();
        r.take_sounds(&mut plays);
        plays
            .into_iter()
            .map(|play| {
                let name = r.simulation().sounds()[play.sound.index()].name.clone();
                (name, play)
            })
            .collect()
    }

    fn names<G: Game>(r: &mut Runner<G>) -> Vec<String> {
        heard(r).into_iter().map(|(name, _)| name).collect()
    }

    fn runner(game: Sandbox, hz: u32) -> Runner<Sandbox> {
        let mut r = Runner::new(game, TickRate::new(hz).unwrap()).unwrap();
        r.step();
        r
    }

    /// The shapes world with its camera at `eye`, looking at `at`, after the
    /// tick that fills the chunk.
    fn looking_from(hz: u32, eye: Vec3, at: Vec3) -> Runner<Sandbox> {
        let mut game = Sandbox::new(WorldKind::Shapes);
        (game.position, game.previous_position) = (eye, eye);
        (game.yaw, game.pitch) = looking(eye, at);
        runner(game, hz)
    }

    fn click(r: &mut Runner<Sandbox>, button: Button) {
        r.input_button(button, true, false);
        r.input_button(button, false, false);
        r.step();
    }

    /// The twelve sounds are declared under their names, each with a WAV file.
    /// That every file decodes is checked by `crates/hive/tests/assets.rs`,
    /// which has the decoder.
    #[test]
    fn the_game_declares_two_steps_and_a_break_for_each_block() {
        let r = runner(Sandbox::new(WorldKind::Shapes), 30);
        let sounds = r.simulation().sounds();
        let found: Vec<&str> = sounds.iter().map(|sound| sound.name.as_str()).collect();
        let want: Vec<String> = ["stone", "dirt", "brick", "grass"]
            .iter()
            .flat_map(|block| {
                ["step1", "step2", "break"].map(|kind| format!("sandbox:{block}_{kind}"))
            })
            // After those of the blocks, the blast's.
            .chain(["sandbox:blast".to_owned()])
            .collect();
        assert_eq!(found, want);
        for sound in sounds {
            assert_eq!(&sound.wav[..4], b"RIFF", "{}", sound.name);
        }
    }

    #[test]
    fn twenty_three_metres_of_walking_make_ten_steps_at_any_rate() {
        for hz in [30, 240] {
            let mut r = walking(hz, Vec3::new(102.5, 1.0, 105.5), &[FLOOR]);
            assert_eq!(names(&mut r), [""; 0]);
            hold(&mut r, Button::W, true);
            while body(&r).position.x < 125.5 {
                r.step();
            }
            hold(&mut r, Button::W, false);
            step(&mut r, hz);
            let steps = heard(&mut r);
            assert_eq!(steps.len(), 10, "at {hz} Hz");
            for (index, (name, play)) in steps.iter().enumerate() {
                assert_eq!(*name, format!("sandbox:stone_step{}", index % 2 + 1));
                assert_eq!(play.volume.to_bits(), STEP_VOLUME.to_bits());
                assert!((0.9..=1.1).contains(&play.pitch), "{}", play.pitch);
                // At the feet, on the floor.
                assert_eq!(play.position.y.to_bits(), 1.0_f32.to_bits());
                assert!((102.5..=126.0).contains(&play.position.x));
            }
            assert!(
                steps
                    .windows(2)
                    .all(|two| two[0].1.pitch.to_bits() != two[1].1.pitch.to_bits())
            );
        }
    }

    /// A tick can be longer than a stride: it still plays one step, and leaves
    /// none for later.
    #[test]
    fn a_long_tick_leaves_no_step_for_when_the_player_stands() {
        let mut r = walking(2, Vec3::new(102.5, 1.0, 105.5), &[FLOOR]);
        hold(&mut r, Button::W, true);
        hold(&mut r, Button::LeftShift, true);
        step(&mut r, 4);
        hold(&mut r, Button::W, false);
        // The steps of the walk, taken before any tick of standing.
        assert!(!names(&mut r).is_empty());
        step(&mut r, 8);
        assert_eq!(names(&mut r), [""; 0]);
    }

    /// Walks east for `metres` and waits until the body has stopped, which
    /// takes it less than 0.2 m farther.
    fn walk_east(r: &mut Runner<Built>, metres: f32) {
        let from = body(r).position.x;
        hold(r, Button::W, true);
        while body(r).position.x < from + metres {
            r.step();
        }
        hold(r, Button::W, false);
        step(r, 30);
    }

    #[test]
    fn a_landing_starts_the_distance_again() {
        let mut r = walking(240, Vec3::new(102.5, 1.0, 105.5), &[FLOOR]);
        walk_east(&mut r, 1.8);
        assert_eq!(names(&mut r), [""; 0]);
        tap(&mut r, Button::Space);
        step(&mut r, 240);
        assert_eq!(heard(&mut r).len(), 1, "the landing");
        // With the 1.8 m before the jump this would be more than a stride.
        walk_east(&mut r, 1.0);
        assert_eq!(names(&mut r), [""; 0]);
    }

    #[test]
    fn flying_forgets_the_distance_walked() {
        let mut r = walking(240, Vec3::new(102.5, 1.0, 105.5), &[FLOOR]);
        walk_east(&mut r, 1.8);
        tap(&mut r, Button::G);
        tap(&mut r, Button::G);
        step(&mut r, 30);
        walk_east(&mut r, 1.0);
        assert_eq!(names(&mut r), [""; 0]);
    }

    #[test]
    fn flying_forgets_the_height_of_a_fall() {
        // Falling from 7 m up, the player flies before it lands.
        let mut r = walking(30, Vec3::new(102.5, 8.0, 105.5), &[FLOOR]);
        tap(&mut r, Button::G);
        hold(&mut r, Button::LeftShift, true);
        // Down to about where the eyes of a body on the floor are.
        while game(&r).position.y > 2.8 {
            r.step();
        }
        hold(&mut r, Button::LeftShift, false);
        tap(&mut r, Button::G);
        step(&mut r, 30);
        assert!(body(&r).on_ground);
        assert_eq!(names(&mut r), [""; 0]);
    }

    #[test]
    fn standing_and_flying_make_no_step() {
        let mut r = walking(30, Vec3::new(102.5, 1.0, 105.5), &[FLOOR]);
        step(&mut r, 60);
        assert_eq!(names(&mut r), [""; 0]);

        // The body left behind is not the player walking.
        tap(&mut r, Button::G);
        hold(&mut r, Button::W, true);
        step(&mut r, 60);
        assert_eq!(names(&mut r), [""; 0]);

        let mut r = flying(Vec3::new(103.5, 4.5, 105.5), &[FLOOR]);
        hold(&mut r, Button::W, true);
        step(&mut r, 60);
        assert_eq!(names(&mut r), [""; 0]);
    }

    #[test]
    fn a_jump_on_flat_ground_plays_one_step_on_landing() {
        for hz in [30, 240] {
            let mut r = walking(hz, Vec3::new(102.5, 1.0, 105.5), &[FLOOR]);
            tap(&mut r, Button::Space);
            let mut steps = Vec::new();
            for _ in 0..hz {
                let new = heard(&mut r);
                assert!(new.is_empty() || body(&r).on_ground, "in the air");
                steps.extend(new);
                r.step();
            }
            let [(ref name, play)] = steps[..] else {
                panic!("{} steps at {hz} Hz", steps.len());
            };
            assert_eq!(name, "sandbox:stone_step1");
            assert_eq!(play.volume.to_bits(), STEP_VOLUME.to_bits());
        }
    }

    #[test]
    fn a_fall_is_louder_the_higher_it_is_and_silent_if_small() {
        for hz in [30, 240] {
            for (height, volume) in [(0.4, None), (1.5, Some(0.5)), (5.0, Some(0.9))] {
                let mut r = walking(hz, Vec3::new(102.5, 1.0 + height, 105.5), &[FLOOR]);
                step(&mut r, 2 * hz);
                assert!(body(&r).on_ground);
                let steps = heard(&mut r);
                let volumes: Vec<f32> = steps.iter().map(|(_, play)| play.volume).collect();
                assert_eq!(volumes.len(), usize::from(volume.is_some()), "{height}");
                if let Some(want) = volume {
                    assert!((volumes[0] - want).abs() < 1e-3, "{volumes:?} at {hz} Hz");
                }
            }
        }
    }

    /// Drops the player onto the shapes and gives the name of the step its
    /// landing plays.
    fn landing_on(feet: Vec3) -> Vec<String> {
        let mut r = walking(30, feet + Vec3::new(0.0, 1.5, 0.0), &[]);
        step(&mut r, 30);
        assert_eq!(body(&r).position.y.to_bits(), feet.y.to_bits());
        names(&mut r)
    }

    #[test]
    fn a_step_sounds_like_the_block_under_the_feet_also_at_an_edge() {
        let stone = landing_on(Vec3::new(4.5, 1.0, 16.5));
        assert_eq!(stone, ["sandbox:stone_step1"]);
        let dirt = landing_on(Vec3::new(3.5, 1.0, 16.5));
        assert_eq!(dirt, ["sandbox:dirt_step1"]);
        // The stairs.
        let brick = landing_on(Vec3::new(8.5, 5.0, 7.5));
        assert_eq!(brick, ["sandbox:brick_step1"]);
        // Off the first step: the middle is over the air beside it, the box
        // still rests on its brick.
        let edge = landing_on(Vec3::new(1.8, 2.0, 5.5));
        assert_eq!(edge, ["sandbox:brick_step1"]);
    }

    #[test]
    fn breaking_and_placing_sound_at_the_blocks_centre() {
        let mut r = looking_from(30, Vec3::new(4.5, 4.0, 18.0), TOP);
        click(&mut r, Button::MouseLeft);
        let [(ref name, play)] = heard(&mut r)[..] else {
            panic!("one sound");
        };
        assert_eq!(name, "sandbox:stone_break");
        assert_eq!(play.position, Vec3::new(4.5, 0.5, 16.5));
        assert_eq!((play.volume, play.pitch), (1.0, 1.0));

        // Grass on the dirt beside.
        let mut r = looking_from(30, Vec3::new(3.5, 4.0, 18.0), Vec3::new(3.5, 1.0, 16.5));
        click(&mut r, Button::Digit4);
        click(&mut r, Button::MouseMiddle);
        click(&mut r, Button::Digit4);
        assert_eq!(names(&mut r), [""; 0], "choosing and copying are silent");
        click(&mut r, Button::MouseRight);
        let [(ref name, play)] = heard(&mut r)[..] else {
            panic!("one sound");
        };
        assert_eq!(name, "sandbox:grass_break");
        assert_eq!(play.position, Vec3::new(3.5, 1.5, 16.5));
        assert_eq!((play.volume, play.pitch), (1.0, PLACE_PITCH));
    }

    #[test]
    fn blocks_without_recordings_share_those_of_stone_dirt_and_grass() {
        let game = runner(Sandbox::new(WorldKind::Shapes), 30);
        let blocks = game.simulation().game().blocks.unwrap();
        let materials = game.simulation().game().sounds.as_ref().unwrap().materials;
        let sounds = |block| {
            let material = materials.of(block).unwrap();
            (material.steps, material.broken)
        };
        assert_eq!(sounds(blocks.sandstone), sounds(blocks.stone));
        for block in [
            blocks.sand,
            blocks.snow,
            blocks.frost,
            blocks.wood,
            blocks.cactus,
            blocks.water,
        ] {
            assert_eq!(sounds(block), sounds(blocks.dirt));
        }
        for block in [blocks.leaves, blocks.needles] {
            assert_eq!(sounds(block), sounds(blocks.grass));
        }
    }

    #[test]
    fn a_click_on_nothing_makes_no_sound() {
        let mut r = looking_from(30, Vec3::new(4.5, 4.0, 18.0), Vec3::new(4.5, 9.0, 16.5));
        for button in [Button::MouseLeft, Button::MouseRight, Button::T] {
            click(&mut r, button);
        }
        // Nor is a beacon placed.
        assert_eq!(names(&mut r), [""; 0]);
        assert_eq!(ticks_heard(&mut r, 60), [0; 0]);
    }

    /// Runs `ticks` ticks and gives the numbers, from 0, of those that asked for
    /// a sound.
    fn ticks_heard(r: &mut Runner<Sandbox>, ticks: u32) -> Vec<u32> {
        (0..ticks)
            .filter(|_| {
                r.step();
                !names(r).is_empty()
            })
            .collect()
    }

    #[test]
    fn the_beacon_sounds_once_a_second_until_t_or_its_block_goes() {
        for hz in [30, 240] {
            let mut r = looking_from(hz, Vec3::new(4.5, 4.0, 18.0), TOP);
            click(&mut r, Button::T);
            let [(ref name, play)] = heard(&mut r)[..] else {
                panic!("at once");
            };
            assert_eq!(name, "sandbox:stone_break");
            assert_eq!(play.position, Vec3::new(4.5, 0.5, 16.5));
            assert_eq!((play.volume, play.pitch), (1.0, 1.0));
            // Counted from the tick after the first sound.
            assert_eq!(
                ticks_heard(&mut r, 3 * hz),
                [hz - 1, 2 * hz - 1, 3 * hz - 1]
            );

            click(&mut r, Button::T);
            assert_eq!(names(&mut r), [""; 0]);
            assert_eq!(ticks_heard(&mut r, 2 * hz), [0; 0]);

            click(&mut r, Button::T);
            assert_eq!(names(&mut r), ["sandbox:stone_break"]);
            click(&mut r, Button::MouseLeft);
            assert_eq!(names(&mut r), ["sandbox:stone_break"], "the breaking alone");
            assert_eq!(ticks_heard(&mut r, 2 * hz), [0; 0]);
        }
    }

    /// The sandbox with a beacon at a cell of the test's own, put there on the
    /// first tick: the player only places one within reach, where the terrain
    /// is loaded.
    #[derive(Debug)]
    struct Far {
        game: Sandbox,
        cell: Option<WorldPos>,
    }

    impl Game for Far {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            self.game.init(setup)
        }

        fn tick(&mut self, input: &TickInput, world: &mut World) {
            if let Some(cell) = self.cell.take() {
                self.game.sounds.as_mut().unwrap().beacon = Some(Beacon { cell, wait: 0 });
            }
            self.game.tick(input, world);
        }

        fn present(&self, input: &PresentInput, frame: &mut Frame) {
            self.game.present(input, frame);
        }
    }

    #[test]
    fn a_beacon_whose_chunk_is_not_loaded_is_silent_and_stays() {
        let cell = WorldPos::new(100_000, 0, 0);
        let game = Far {
            game: Sandbox::new(WorldKind::Terrain),
            cell: Some(cell),
        };
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        for _ in 0..90 {
            r.step();
            assert_eq!(names(&mut r), [""; 0]);
        }
        assert!(!r.world().is_loaded(cell));
        let sounds = r.simulation().game().game.sounds.as_ref().unwrap();
        assert!(sounds.beacon.is_some());
    }

    #[test]
    fn a_flight_ignores_t() {
        let eye = Vec3::new(4.5, 4.0, 16.5);
        let mut game = Sandbox::new(WorldKind::Shapes);
        game.pilot = Pilot::new(Some(hovering(eye)));
        let mut r = runner(game, 30);
        click(&mut r, Button::F);
        click(&mut r, Button::T);
        assert_eq!(ticks_heard(&mut r, 60), [0; 0]);
        click(&mut r, Button::F);
        click(&mut r, Button::T);
        assert_eq!(names(&mut r).len(), 1);
    }
}
