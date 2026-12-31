//! The echo follows the material around the player: hard walls ring long and
//! loud, soil is dull. Every tick, six rays go along the axes from the camera;
//! the mean hardness of the blocks they hit drives what the game asks of the
//! engine's echo (ADR 0038). How closed the place is stays the engine's part:
//! in the open there is no echo, whatever is asked here.
//!
//! It shares nothing with the rest of the game but the blocks' ids, so that it
//! can become a mod of its own. Nothing of it is saved: after a restore or a
//! reload it is right again in half a second.

use hive_api::math::Vec3;
use hive_api::{BlockId, Ray, Setting, World};

use super::Blocks;

/// How far each ray goes, in blocks (the M12c plan's value, to be tuned by
/// ear).
const REACH: f32 = 32.0;

/// The six directions of the rays.
const AXES: [Vec3; 6] = [
    Vec3::X,
    Vec3::NEG_X,
    Vec3::Y,
    Vec3::NEG_Y,
    Vec3::Z,
    Vec3::NEG_Z,
];

/// The hardness halfway between stone and dirt: that of a block the game does
/// not know, of a place with no block around, and what a new game starts from.
const NEUTRAL: f32 = 0.5;

/// The most the hardness in force changes in a second: all the way, from 0 to
/// 1, in half a second (the M12c plan's value), so that a step through a door
/// is heard as a change and not as a switch.
const PER_SECOND: f32 = 2.0;

/// What is asked for, as what it is at hardness 0 and what a hardness of 1 adds
/// to that (the M12c plan's values, to be tuned by ear). At [`NEUTRAL`] they
/// are the engine's defaults.
const LEVEL: (f32, f32) = (0.4, 1.2);
const SHORTEST: (f32, f32) = (0.3, 1.0);
const PER_METRE: (f32, f32) = (0.1, 0.4);

/// How hard `block` sounds, from 0 for soil, sand, water, snow and plants to
/// 1 for stone.
pub(super) fn hardness(blocks: Blocks, block: BlockId) -> f32 {
    let hard = [blocks.stone, blocks.brick, blocks.sandstone];
    let soft = [
        blocks.dirt,
        blocks.grass,
        blocks.scorched,
        blocks.sand,
        blocks.snow,
        blocks.frost,
        blocks.wood,
        blocks.leaves,
        blocks.needles,
        blocks.cactus,
        blocks.water,
    ];
    if hard.contains(&block) {
        1.0
    } else if soft.contains(&block) {
        0.0
    } else {
        NEUTRAL
    }
}

/// The mean hardness of the blocks the rays from `eye` hit, or `None` if they
/// hit none.
fn around(blocks: Blocks, eye: Vec3, world: &World) -> Option<f32> {
    let mut sum = 0.0;
    let mut hits = 0_u8;
    for direction in AXES {
        let ray = Ray {
            origin: eye,
            direction,
            reach: REACH,
        };
        if let Some(hit) = world.raycast(&ray) {
            sum += hardness(blocks, world.block(hit.block));
            hits += 1;
        }
    }
    (hits > 0).then(|| sum / f32::from(hits))
}

/// The hardness in force, which follows that of the place.
#[derive(Debug)]
pub(super) struct Echo {
    hardness: f32,
}

impl Echo {
    pub(super) fn new() -> Self {
        Self { hardness: NEUTRAL }
    }

    /// Listens around `eye` and asks for the echo of this tick, of `dt`
    /// seconds: a request lasts one tick, so it is made on every one.
    pub(super) fn tick(&mut self, blocks: Blocks, eye: Vec3, dt: f32, world: &mut World) {
        let found = around(blocks, eye, world).unwrap_or(NEUTRAL);
        let most = PER_SECOND * dt;
        self.hardness += (found - self.hardness).clamp(-most, most);
        let at = |(base, added): (f32, f32)| base + added * self.hardness;
        // Finite numbers, so the batch cannot be refused.
        let asked = world.set_settings(&[
            (Setting::EchoLevel, at(LEVEL)),
            (Setting::EchoShortest, at(SHORTEST)),
            (Setting::EchoPerMetre, at(PER_METRE)),
        ]);
        debug_assert!(asked.is_ok(), "{asked:?}");
    }
}

#[cfg(test)]
mod tests {
    use hive::{Button, Runner, TickRate};

    use super::*;
    use crate::tests::runner;
    use crate::{Mode, Opening, Sandbox, WorldKind, create, options, rooms};

    /// The level, the shortest and the per metre asked for in the latest tick.
    fn echo(r: &Runner<Sandbox>) -> [f32; 3] {
        [
            Setting::EchoLevel,
            Setting::EchoShortest,
            Setting::EchoPerMetre,
        ]
        .map(|setting| r.world().setting(setting))
    }

    fn assert_echo(r: &Runner<Sandbox>, want: [f32; 3]) {
        let got = echo(r);
        assert!(
            got.iter().zip(want).all(|(a, b)| (a - b).abs() <= 0.01),
            "{got:?} is not {want:?}"
        );
    }

    fn game(world: WorldKind, opening: Opening) -> Runner<Sandbox> {
        Runner::new(create(&options(world, opening)), TickRate::DEFAULT).unwrap()
    }

    fn steps(r: &mut Runner<Sandbox>, ticks: u32) {
        for _ in 0..ticks {
            r.step();
        }
    }

    const BRICK: [f32; 3] = [1.6, 1.3, 0.5];
    const DIRT: [f32; 3] = [0.4, 0.3, 0.1];
    const DEFAULTS: [f32; 3] = [1.0, 0.8, 0.3];

    /// The plan's first "Done when", at 30 Hz. The player flies from the middle
    /// of one room to that of the other in 3 ticks, far faster than the echo
    /// follows.
    #[test]
    fn the_echo_of_each_room_and_the_way_between_them() {
        let mut r = game(WorldKind::Rooms, Opening::View);
        // 35 m/s, four times that with E, for 3 ticks: the 14 m between the
        // middles.
        let speed = r.simulation().game().params.unwrap().speed;
        r.input_param(speed, 35.0);
        // One second.
        steps(&mut r, 30);
        assert_echo(&r, BRICK);
        for (button, end, from, to) in [
            (Button::W, 19.5, BRICK, DIRT),
            (Button::S, 5.5, DIRT, BRICK),
        ] {
            r.input_button(button, true, false);
            r.input_button(Button::E, true, false);
            let mut levels = vec![echo(&r)[0]];
            for tick in 0..30 {
                if tick == 3 {
                    r.input_button(button, false, false);
                    r.input_button(Button::E, false, false);
                }
                r.step();
                levels.push(echo(&r)[0]);
            }
            let x = r.simulation().game().position.x;
            assert!((x - end).abs() < 1e-3, "arrived at {x}");
            for pair in levels.windows(2) {
                assert!((pair[1] - pair[0]).abs() <= 0.1, "{levels:?}");
            }
            // All the way in half a second, 15 ticks, from the first change.
            let moved = levels.iter().position(|l| (l - from[0]).abs() > 0.01);
            let there = levels.iter().position(|l| (l - to[0]).abs() <= 0.01);
            assert_eq!(there.unwrap() - moved.unwrap() + 1, 15, "{levels:?}");
            assert_echo(&r, to);
        }
    }

    /// The mean is of the rays that hit: with the others counted as soft, one
    /// floor under an open sky would hardly sound.
    #[test]
    fn a_floor_alone_sounds_as_what_it_is() {
        let mut r = game(WorldKind::Rooms, Opening::View);
        // Up through the ceiling of the brick room, to over its roof.
        r.input_button(Button::Space, true, false);
        steps(&mut r, 18);
        r.input_button(Button::Space, false, false);
        // Far longer than the echo takes to follow.
        steps(&mut r, 30);
        let eye = r.simulation().game().position;
        assert!(eye.y > 8.0, "{eye}");
        for direction in AXES {
            let ray = Ray {
                origin: eye,
                direction,
                reach: REACH,
            };
            let hit = r.world().raycast(&ray);
            assert_eq!(hit.is_some(), direction == Vec3::NEG_Y, "{direction}");
        }
        assert_echo(&r, BRICK);
    }

    #[test]
    fn with_no_block_around_the_engines_defaults_are_asked() {
        // The shapes' start view is outside their one chunk: no ray hits.
        let mut r = runner(30);
        r.step();
        assert_echo(&r, DEFAULTS);
        steps(&mut r, 30);
        assert_echo(&r, DEFAULTS);
    }

    #[test]
    fn a_block_the_game_does_not_know_counts_half() {
        let blocks = runner(30).simulation().game().blocks.unwrap();
        // What the engine adds for a block of a save that the game no longer
        // declares, drawn magenta: an id after the game's.
        let magenta = BlockId::new(15);
        for (block, want) in [
            (blocks.stone, 1.0),
            (blocks.brick, 1.0),
            (blocks.dirt, 0.0),
            (blocks.grass, 0.0),
            (blocks.scorched, 0.0),
            (blocks.sand, 0.0),
            (blocks.sandstone, 1.0),
            (blocks.snow, 0.0),
            (blocks.frost, 0.0),
            (blocks.wood, 0.0),
            (blocks.leaves, 0.0),
            (blocks.needles, 0.0),
            (blocks.cactus, 0.0),
            (blocks.water, 0.0),
            (magenta, 0.5),
        ] {
            assert_eq!(hardness(blocks, block).to_bits(), f32::to_bits(want));
        }
    }

    /// A request lasts one tick, so a mode that left the echo out would show
    /// the default at once.
    #[test]
    fn the_echo_is_asked_for_walking_flying_and_playing_a_flight() {
        let mut walking = game(WorldKind::Rooms, Opening::Window);
        steps(&mut walking, 30);
        assert_eq!(walking.simulation().game().mode, Mode::Walking);
        assert_eq!(
            walking.simulation().game().position.x.to_bits(),
            rooms::FEET.x.to_bits()
        );
        assert_echo(&walking, BRICK);

        let mut flying = game(WorldKind::Rooms, Opening::View);
        steps(&mut flying, 30);
        assert_eq!(flying.simulation().game().mode, Mode::Flying);
        assert_echo(&flying, BRICK);

        // Over the grass of the terrain, and then F.
        let mut r = game(WorldKind::Terrain, Opening::Window);
        for _ in 0..90 {
            r.step();
            r.finish_loading();
        }
        assert_eq!(r.simulation().game().mode, Mode::Walking);
        let mut level = echo(&r)[0];
        assert!(level < 0.5, "{level}");
        r.input_button(Button::F, true, false);
        r.input_button(Button::F, false, false);
        for tick in 0..60 {
            r.step();
            r.finish_loading();
            assert!(r.simulation().game().pilot.flying());
            let next = echo(&r)[0];
            assert!(
                (next - level).abs() <= 0.1,
                "tick {tick}: {level} to {next}"
            );
            level = next;
        }
    }
}
