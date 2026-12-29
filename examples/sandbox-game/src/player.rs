//! The player's body: how it walks, jumps and falls, where it lands at the
//! start and where it goes when flying turns into walking.
//!
//! The engine moves boxes and the game decides the motion (ADR 0026):
//! [`walk`] is a function of the body, the input, the world and the length of
//! the tick (ADR 0004), and keeps no state of its own. Which of flying,
//! landing and walking is in force, and the camera, are `lib.rs`'s.

use std::ops::RangeInclusive;

use hive_api::math::{Vec2, Vec3};
use hive_api::{BlockId, BoxMove, MoveStart, Ray, World, WorldPos};

/// The body's box, in blocks, which are metres: narrower than a block, and
/// under two blocks high, so that it walks a tunnel of 1×2 (the M9 plan's
/// size).
const SIZE: Vec3 = Vec3::new(0.6, 1.8, 0.6);

/// The eyes, above the feet (the M9 plan's value).
const EYE_HEIGHT: f32 = 1.62;

/// Range and default of `sandbox:walk_speed`, in metres per second,
/// `sandbox:jump_height`, in metres, and `sandbox:gravity`, in m/s², all the
/// M9 plan's. The gravity is stronger than real so that jumps feel short.
pub(super) const WALK_SPEED: (f32, f32, f32) = (1.0, 20.0, 4.5);
pub(super) const JUMP_HEIGHT: (f32, f32, f32) = (0.0, 10.0, 1.25);
pub(super) const GRAVITY: (f32, f32, f32) = (1.0, 100.0, 32.0);

/// How much faster than walking running is (the M9 plan's value).
const RUN_FACTOR: f32 = 1.5;

/// How fast the horizontal velocity changes, in m/s², on the ground and in the
/// air (the M9 plan's values).
const GROUND_ACCELERATION: f32 = 60.0;
const AIR_ACCELERATION: f32 = 15.0;

/// The fastest a body falls, in m/s (the M9 plan's value).
const MAX_FALL: f32 = 60.0;

/// How far down a landing looks for the ground: the longest reach a ray has.
const LANDING_REACH: f32 = 1024.0;

/// How far the middle of a body placed in a cell stays from the cell's sides:
/// half the body and a margin of 0.001, so that it is within one column (the
/// M9 plan's 0.301 to 0.699).
const FIT_MARGIN: f32 = 0.301;

/// The state of the player's body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Body {
    /// The middle of its base: the feet.
    pub(super) position: Vec3,
    /// In metres per second.
    pub(super) velocity: Vec3,
    /// Whether the last move left it standing on a block.
    pub(super) on_ground: bool,
}

impl Body {
    /// A body at rest with its feet at `position`.
    pub(super) fn at(position: Vec3) -> Self {
        Self {
            position,
            velocity: Vec3::ZERO,
            on_ground: false,
        }
    }

    /// Where its eyes are.
    pub(super) fn eyes(self) -> Vec3 {
        self.position + Vec3::new(0.0, EYE_HEIGHT, 0.0)
    }
}

/// What the player asks of a body for one tick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Stride {
    /// Where to walk, as world x and z, of length at most 1.
    pub(super) direction: Vec2,
    pub(super) run: bool,
    /// Jump, if the body stands on a block.
    pub(super) jump: bool,
}

/// How a body moves: the sliders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Gait {
    /// In metres per second.
    pub(super) walk_speed: f32,
    /// How high a jump goes, in metres.
    pub(super) jump_height: f32,
    /// In m/s².
    pub(super) gravity: f32,
}

impl Default for Gait {
    fn default() -> Self {
        Self {
            walk_speed: WALK_SPEED.2,
            jump_height: JUMP_HEIGHT.2,
            gravity: GRAVITY.2,
        }
    }
}

/// `body` one tick of `dt` seconds later.
///
/// A body in a chunk that is not loaded stays where it is, at rest. One inside
/// a block, which happens when the terrain changes over it, goes up to the
/// next whole height, a tick at a time until it is free.
pub(super) fn walk(body: Body, stride: Stride, gait: Gait, dt: f32, world: &mut World) -> Body {
    let speed = if stride.run {
        gait.walk_speed * RUN_FACTOR
    } else {
        gait.walk_speed
    };
    let acceleration = if body.on_ground {
        GROUND_ACCELERATION
    } else {
        AIR_ACCELERATION
    };
    let horizontal = Vec2::new(body.velocity.x, body.velocity.z)
        .move_towards(stride.direction * speed, acceleration * dt);
    let mut vertical = body.velocity.y;
    if stride.jump && body.on_ground {
        // The speed whose parabola tops out `jump_height` up.
        vertical = (2.0 * gait.gravity * gait.jump_height).sqrt();
    }
    // The exact parabola over the tick, so that the height of a jump does not
    // depend on the tick rate, only on how close a tick comes to its top.
    let rise = (vertical * dt - gait.gravity * dt * dt / 2.0).max(-MAX_FALL * dt);
    let vertical = (vertical - gait.gravity * dt).max(-MAX_FALL);

    let moved = world.move_box(&BoxMove {
        position: body.position,
        size: SIZE,
        motion: Vec3::new(horizontal.x * dt, rise, horizontal.y * dt),
    });
    let kept = |stopped: bool, speed: f32| if stopped { 0.0 } else { speed };
    match moved.start {
        MoveStart::Free => Body {
            position: moved.position,
            velocity: Vec3::new(
                kept(moved.stopped_x, horizontal.x),
                kept(moved.stopped_y, vertical),
                kept(moved.stopped_z, horizontal.y),
            ),
            on_ground: moved.on_ground,
        },
        MoveStart::NotLoaded => Body::at(body.position),
        MoveStart::InsideBlock => {
            let mut up = body.position;
            up.y = up.y.floor() + 1.0;
            Body::at(up)
        }
        MoveStart::Invalid => {
            // The sliders are clamped and the direction is at most 1 long.
            debug_assert!(false, "invalid move of {body:?}");
            body
        }
    }
}

/// The body put on the ground under a camera at `camera`, or `None` while the
/// world under it is not all loaded, or if there is no block within
/// [`LANDING_REACH`].
///
/// It stands on the highest block under its four corners, which between them
/// cover every column the body is over.
pub(super) fn land(camera: Vec3, world: &World) -> Option<Body> {
    let mut top = i64::MIN;
    for (x, z) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
        let hit = world.raycast(&Ray {
            origin: camera + Vec3::new(x * SIZE.x / 2.0, 0.0, z * SIZE.z / 2.0),
            direction: Vec3::NEG_Y,
            reach: LANDING_REACH,
        })?;
        top = top.max(hit.block.y);
    }
    // Heights of the terrain are far within what `f32` holds exactly.
    Some(Body::at(Vec3::new(camera.x, (top + 1) as f32, camera.z)))
}

/// A body whose eyes are at `camera`, or as near as it fits: within the
/// camera's column, at the first height that is all air among the camera's, the
/// floor of the cell below the camera's and the floor of the camera's cell. If
/// none is, it takes the first, and [`walk`] lifts it out.
pub(super) fn fit(camera: Vec3, world: &World) -> Body {
    let cell = camera.floor();
    let x = camera
        .x
        .clamp(cell.x + FIT_MARGIN, cell.x + 1.0 - FIT_MARGIN);
    let z = camera
        .z
        .clamp(cell.z + FIT_MARGIN, cell.z + 1.0 - FIT_MARGIN);
    let at_eyes = camera.y - EYE_HEIGHT;
    let height = [at_eyes, cell.y - 1.0, cell.y]
        .into_iter()
        .find(|&y| is_clear(Vec3::new(x, y, z), world))
        .unwrap_or(at_eyes);
    Body::at(Vec3::new(x, height, z))
}

/// The blocks that the body with its feet at `position` overlaps, per axis.
/// The edges are computed in `f64`, as the engine does (ADR 0026), so touching
/// a block is not overlapping it.
pub(super) fn cells(position: Vec3) -> [RangeInclusive<i64>; 3] {
    let p = position.as_dvec3();
    let s = SIZE.as_dvec3();
    let span = |min: f64, max: f64| (min.floor() as i64)..=(max.ceil() as i64 - 1);
    [
        span(p.x - s.x / 2.0, p.x + s.x / 2.0),
        span(p.y, p.y + s.y),
        span(p.z - s.z / 2.0, p.z + s.z / 2.0),
    ]
}

/// The block that a body standing with its feet at `position` is on: the one
/// under its middle, or else, at an edge, the first that is not air under its
/// box, by x and then z. `None` if there is only air.
pub(super) fn ground(position: Vec3, world: &World) -> Option<BlockId> {
    // A hundredth down: the feet of a body on a block are on the boundary
    // between two cells.
    let y = (position.y - 0.01).floor() as i64;
    let middle = (position.x.floor() as i64, position.z.floor() as i64);
    let [xs, _, zs] = cells(position);
    let around = xs.flat_map(|x| zs.clone().map(move |z| (x, z)));
    std::iter::once(middle)
        .chain(around)
        .map(|(x, z)| world.block(WorldPos::new(x, y, z)))
        .find(|&block| block != BlockId::AIR)
}

/// Whether the body with its feet at `position` overlaps the cell `block`.
pub(super) fn overlaps(position: Vec3, block: WorldPos) -> bool {
    let [x, y, z] = cells(position);
    x.contains(&block.x) && y.contains(&block.y) && z.contains(&block.z)
}

/// Whether every block the body with its feet at `position` overlaps is air.
fn is_clear(position: Vec3, world: &World) -> bool {
    let [xs, ys, zs] = cells(position);
    xs.into_iter().all(|x| {
        ys.clone().all(|y| {
            zs.clone()
                .all(|z| world.block(WorldPos::new(x, y, z)) == BlockId::AIR)
        })
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::f32::consts::{FRAC_PI_2, TAU};

    use hive::{Button, Frame, Game, PresentInput, Runner, Setup, SetupError, TickInput, TickRate};

    use super::*;
    use crate::editing::tests::hovering;
    use crate::flight::Pilot;
    use crate::terrain::START;
    use crate::terrain::tests::id_of;
    use crate::{MAX_PITCH, Mode, Sandbox, WorldKind};

    const HZ: u32 = 30;

    /// The yaw of a camera that looks towards +X.
    const EAST: f32 = -FRAC_PI_2;

    /// A box of blocks, as inclusive ranges of x, y and z, made stone or air.
    pub(crate) type Fill = ([RangeInclusive<i64>; 3], bool);

    /// A floor under the tests' own blocks, far from the shapes: its top is at
    /// y = 1.
    pub(crate) const FLOOR: Fill = ([100..=140, 0..=0, 100..=110], true);

    /// The sandbox's game in the shapes world, with blocks of a test's own.
    #[derive(Debug)]
    pub(crate) struct Built {
        game: Sandbox,
        /// Written before the game's tick of this number, the first being 1.
        fills: Vec<(u32, Fill)>,
        ticks: u32,
        /// Whether each tick also checks that `walk` gives the same body twice.
        twice: bool,
    }

    impl Game for Built {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            self.game.init(setup)
        }

        fn tick(&mut self, input: &TickInput, world: &mut World) {
            self.ticks += 1;
            let stone = self.game.blocks.unwrap().stone;
            for (at, ([xs, ys, zs], solid)) in &self.fills {
                if *at != self.ticks {
                    continue;
                }
                let block = if *solid { stone } else { BlockId::AIR };
                for x in xs.clone() {
                    for y in ys.clone() {
                        for z in zs.clone() {
                            world.set_block(WorldPos::new(x, y, z), block).unwrap();
                        }
                    }
                }
            }
            self.game.tick(input, world);
            if self.twice {
                let body = self.game.body.unwrap();
                let stride = Stride {
                    direction: Vec2::new(0.6, 0.8),
                    run: true,
                    jump: true,
                };
                let dt = 1.0 / HZ as f32;
                let first = walk(body, stride, self.game.gait, dt, world);
                let second = walk(body, stride, self.game.gait, dt, world);
                assert_eq!(first, second);
                assert_ne!(first.position, body.position);
            }
        }

        fn present(&self, input: &PresentInput, frame: &mut Frame) {
            self.game.present(input, frame);
        }
    }

    fn built(game: Sandbox, hz: u32, fills: &[Fill]) -> Runner<Built> {
        let game = Built {
            game,
            fills: fills.iter().map(|fill| (1, fill.clone())).collect(),
            ticks: 0,
            twice: false,
        };
        Runner::new(game, TickRate::new(hz).unwrap()).unwrap()
    }

    /// The player walking on `fills`, its feet at `feet`, looking east.
    pub(crate) fn walking(hz: u32, feet: Vec3, fills: &[Fill]) -> Runner<Built> {
        let mut game = Sandbox::new(WorldKind::Shapes);
        let body = Body::at(feet);
        (game.mode, game.body) = (Mode::Walking, Some(body));
        (game.position, game.previous_position) = (body.eyes(), body.eyes());
        (game.yaw, game.pitch) = (EAST, 0.0);
        let mut r = built(game, hz, fills);
        // Comes to stand.
        r.step();
        r.step();
        r
    }

    /// The player flying at `camera`, with no body, looking east.
    pub(crate) fn flying(camera: Vec3, fills: &[Fill]) -> Runner<Built> {
        let mut game = Sandbox::new(WorldKind::Shapes);
        (game.position, game.previous_position) = (camera, camera);
        (game.yaw, game.pitch) = (EAST, 0.0);
        let mut r = built(game, HZ, fills);
        r.step();
        r
    }

    pub(crate) fn game(r: &Runner<Built>) -> &Sandbox {
        &r.simulation().game().game
    }

    pub(crate) fn body(r: &Runner<Built>) -> Body {
        game(r).body.unwrap()
    }

    pub(crate) fn hold(r: &mut Runner<Built>, button: Button, down: bool) {
        r.input_button(button, down, false);
    }

    /// Presses and releases `button` within one tick, and runs it.
    pub(crate) fn tap(r: &mut Runner<Built>, button: Button) {
        hold(r, button, true);
        hold(r, button, false);
        r.step();
    }

    pub(crate) fn step(r: &mut Runner<Built>, ticks: u32) {
        for _ in 0..ticks {
            r.step();
        }
    }

    /// How high the body gets above the floor's top in the second after a jump.
    fn jump(r: &mut Runner<Built>, hz: u32) -> f32 {
        tap(r, Button::Space);
        let mut top = body(r).position.y;
        for _ in 0..hz * 2 {
            r.step();
            top = top.max(body(r).position.y);
        }
        top - 1.0
    }

    #[test]
    fn walk_gives_the_same_body_for_the_same_arguments() {
        let mut game = Sandbox::new(WorldKind::Shapes);
        (game.mode, game.body) = (Mode::Walking, Some(Body::at(Vec3::new(102.5, 1.0, 105.5))));
        let built = Built {
            game,
            fills: vec![(1, FLOOR)],
            ticks: 0,
            twice: true,
        };
        let mut r = Runner::new(built, TickRate::DEFAULT).unwrap();
        step(&mut r, 5);
    }

    #[test]
    fn a_jump_reaches_its_height_at_any_tick_rate() {
        for hz in [30, 240] {
            let mut r = walking(hz, Vec3::new(102.5, 1.0, 105.5), &[FLOOR]);
            assert!(body(&r).on_ground);
            let height = jump(&mut r, hz);
            assert!((height - 1.25).abs() < 0.02, "{height} at {hz} Hz");
            assert_eq!(body(&r).position.y.to_bits(), 1.0_f32.to_bits());
            assert!(body(&r).on_ground);
        }
    }

    /// Holding Space jumps again, which gets over one block and not over two.
    #[test]
    fn a_jump_clears_one_block_and_not_two() {
        for (height, over) in [(1, true), (2, false)] {
            let wall = ([105..=105, 1..=height, 100..=110], true);
            let mut r = walking(HZ, Vec3::new(102.5, 1.0, 105.5), &[FLOOR, wall]);
            hold(&mut r, Button::W, true);
            hold(&mut r, Button::Space, true);
            step(&mut r, 2 * HZ);
            let x = body(&r).position.x;
            assert_eq!(x > 106.0, over, "{x} with a wall of {height}");
            if !over {
                assert!(x <= 104.71, "{x}");
            }
        }
    }

    #[test]
    fn walking_and_running_speeds_are_reached_and_kept() {
        let mut r = walking(HZ, Vec3::new(102.5, 1.0, 105.5), &[FLOOR]);
        hold(&mut r, Button::W, true);
        for speed in [4.5, 6.75] {
            step(&mut r, 5);
            let from = body(&r).position;
            step(&mut r, HZ);
            let to = body(&r).position;
            assert!((to.x - from.x - speed).abs() < 1e-3, "{}", to.x - from.x);
            assert!((body(&r).velocity.x - speed).abs() < 1e-5);
            assert_eq!(to.y.to_bits(), 1.0_f32.to_bits());
            assert!((to.z - from.z).abs() < 1e-4);
            hold(&mut r, Button::LeftShift, true);
        }
        // The camera is at the eyes.
        assert_eq!(game(&r).position, body(&r).eyes());
        hold(&mut r, Button::W, false);
        step(&mut r, 5);
        assert_eq!(body(&r).velocity, Vec3::ZERO);
    }

    /// The direction is the yaw's alone, and a diagonal is no faster.
    #[test]
    fn a_diagonal_walk_is_no_faster_whatever_the_pitch() {
        for pitch in [-MAX_PITCH, MAX_PITCH] {
            let mut game = Sandbox::new(WorldKind::Shapes);
            (game.mode, game.body) = (Mode::Walking, Some(Body::at(Vec3::new(102.5, 1.0, 105.5))));
            (game.yaw, game.pitch) = (EAST, pitch);
            let mut r = built(game, HZ, &[FLOOR]);
            step(&mut r, 2);
            hold(&mut r, Button::W, true);
            hold(&mut r, Button::D, true);
            step(&mut r, 10);
            let Vec3 { x, z, .. } = body(&r).velocity;
            assert!((x.hypot(z) - 4.5).abs() < 1e-5, "{x}, {z} at {pitch}");
            assert!((x.abs() - z.abs()).abs() < 1e-5, "{x}, {z} at {pitch}");
        }
    }

    #[test]
    fn a_body_speeds_up_more_slowly_in_the_air() {
        let mut r = walking(HZ, Vec3::new(102.5, 1.0, 105.5), &[FLOOR]);
        tap(&mut r, Button::Space);
        hold(&mut r, Button::W, true);
        for tick in 1..=4 {
            r.step();
            // 15 m/s² for a thirtieth of a second.
            let speed = body(&r).velocity.x;
            assert!((speed - 0.5 * tick as f32).abs() < 1e-5, "{speed}");
        }
    }

    #[test]
    fn a_tap_in_the_air_is_not_remembered() {
        let mut r = walking(HZ, Vec3::new(102.5, 1.0, 105.5), &[FLOOR]);
        tap(&mut r, Button::Space);
        step(&mut r, 8);
        tap(&mut r, Button::Space);
        step(&mut r, HZ);
        assert_eq!(body(&r).position.y.to_bits(), 1.0_f32.to_bits());
    }

    #[test]
    fn the_sliders_change_how_the_body_moves() {
        let mut r = walking(HZ, Vec3::new(102.5, 1.0, 105.5), &[FLOOR]);
        let params = game(&r).params.unwrap();
        r.input_param(params.walk_speed, 10.0);
        r.input_param(params.jump_height, 3.0);
        r.input_param(params.gravity, 10.0);
        r.step();
        let height = jump(&mut r, 2 * HZ);
        assert!((height - 3.0).abs() < 0.02, "{height}");
        hold(&mut r, Button::W, true);
        step(&mut r, 10);
        assert!((body(&r).velocity.x - 10.0).abs() < 1e-5);
    }

    #[test]
    fn g_puts_the_body_at_the_camera_in_the_open() {
        let camera = Vec3::new(110.5, 10.0, 105.5);
        let mut r = flying(camera, &[FLOOR]);
        tap(&mut r, Button::G);
        assert_eq!(game(&r).mode, Mode::Walking);
        let at = body(&r).position;
        assert_eq!((at.x, at.z), (camera.x, camera.z));
        // 1.62 below, and a tick of falling.
        assert!((at.y - (10.0 - 1.62 - 32.0 / 1800.0)).abs() < 1e-4, "{at}");
        // By the usual interpolation, from where the camera was.
        assert_eq!(game(&r).previous_position, camera);
        assert_eq!(game(&r).position, body(&r).eyes());
    }

    #[test]
    fn g_beside_a_wall_keeps_the_body_within_the_cameras_column() {
        let wall = ([111..=111, 1..=5, 100..=110], true);
        let mut r = flying(Vec3::new(110.9, 2.62, 105.05), &[FLOOR, wall]);
        tap(&mut r, Button::G);
        let at = body(&r).position;
        assert!((at.x - 110.699).abs() < 1e-4, "{at}");
        assert!((at.z - 105.301).abs() < 1e-4, "{at}");
        assert!((at.y - 1.0).abs() < 1e-4, "{at}");
    }

    #[test]
    fn g_in_a_tunnel_two_high_stands_on_its_floor() {
        let rock = ([100..=106, 1..=6, 100..=104], true);
        let tunnel = ([100..=106, 2..=3, 102..=102], false);
        // In the lower cell, in the upper one, and close to the ceiling.
        for y in [2.5, 3.5, 3.9] {
            let camera = Vec3::new(103.5, y, 102.5);
            let mut r = flying(camera, &[rock.clone(), tunnel.clone()]);
            tap(&mut r, Button::G);
            assert_eq!(body(&r).position, Vec3::new(103.5, 2.0, 102.5), "{y}");
            assert!(body(&r).on_ground, "{y}");
        }
    }

    #[test]
    fn g_inside_rock_lifts_the_body_out() {
        let rock = ([100..=106, 1..=7, 100..=104], true);
        let mut r = flying(Vec3::new(103.5, 4.5, 102.5), &[rock]);
        tap(&mut r, Button::G);
        // From 2.88, a whole height a tick.
        assert_eq!(body(&r).position.y.to_bits(), 3.0_f32.to_bits());
        step(&mut r, 10);
        assert_eq!(body(&r).position, Vec3::new(103.5, 8.0, 102.5));
        assert!(body(&r).on_ground);
    }

    #[test]
    fn g_leaves_the_body_behind_and_brings_it_back() {
        let mut r = walking(HZ, Vec3::new(102.5, 1.0, 105.5), &[FLOOR]);
        let eyes = body(&r).eyes();
        tap(&mut r, Button::G);
        assert_eq!(game(&r).mode, Mode::Flying);
        assert_eq!(game(&r).position, eyes, "the camera stays");
        hold(&mut r, Button::W, true);
        step(&mut r, HZ);
        hold(&mut r, Button::W, false);
        assert!(game(&r).position.x > 110.0);
        assert_eq!(body(&r).position, Vec3::new(102.5, 1.0, 105.5));
        tap(&mut r, Button::G);
        assert_eq!(game(&r).mode, Mode::Walking);
        assert_eq!(body(&r).position.x.to_bits(), game(&r).position.x.to_bits());
    }

    #[test]
    fn a_body_left_behind_falls_when_its_ground_is_broken() {
        let block = ([110..=110, 5..=5, 105..=105], true);
        let mut r = walking(HZ, Vec3::new(110.5, 6.0, 105.5), &[FLOOR, block]);
        tap(&mut r, Button::G);
        // Looking straight down, through the body, at the block under it.
        r.input_look(Vec2::new(0.0, 10_000.0));
        r.step();
        assert!((game(&r).pitch + MAX_PITCH).abs() < 1e-6);
        let camera = game(&r).position;
        tap(&mut r, Button::MouseLeft);
        step(&mut r, HZ);
        assert_eq!(body(&r).position, Vec3::new(110.5, 1.0, 105.5));
        assert_eq!(game(&r).position, camera);
    }

    #[test]
    fn blocks_raised_over_the_body_lift_it_out() {
        let mut game = Sandbox::new(WorldKind::Shapes);
        (game.mode, game.body) = (Mode::Walking, Some(Body::at(Vec3::new(102.5, 1.0, 105.5))));
        // A hill over the body, before the game's third tick.
        let hill = ([100..=104, 1..=3, 104..=106], true);
        let game = Built {
            game,
            fills: vec![(1, FLOOR), (3, hill)],
            ticks: 0,
            twice: false,
        };
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        step(&mut r, 2);
        let heights: Vec<f32> = (0..5)
            .map(|_| {
                r.step();
                body(&r).position.y
            })
            .collect();
        assert_eq!(heights, [2.0, 3.0, 4.0, 4.0, 4.0]);
        assert!(body(&r).on_ground);
    }

    #[test]
    fn landing_waits_for_the_ground_and_puts_the_body_on_it() {
        let game = Sandbox::new(WorldKind::Terrain).landing();
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        r.input_param(id_of(&r, "sandbox:view_distance"), 4.0);
        r.input_button(Button::W, true, false);
        r.step();
        let game = r.simulation().game();
        assert_eq!((game.mode, game.body), (Mode::Landing, None));
        assert_eq!(game.position, START.position);
        r.input_button(Button::W, false, false);
        r.finish_loading();
        r.step();

        let game = r.simulation().game();
        assert_eq!(game.mode, Mode::Walking);
        let body = game.body.unwrap();
        assert_eq!(
            (body.position.x, body.position.z),
            (START.position.x, START.position.z)
        );
        // The highest block of the four columns the body is over.
        let top = [(-1, 199), (-1, 200), (0, 199), (0, 200)]
            .into_iter()
            .map(|(x, z)| {
                (0..128)
                    .rev()
                    .find(|&y| r.world().block(WorldPos::new(x, y, z)) != BlockId::AIR)
                    .unwrap()
            })
            .max()
            .unwrap();
        assert_eq!(body.position.y.to_bits(), ((top + 1) as f32).to_bits());
        // A cut to the eyes, level.
        assert_eq!(game.position, body.eyes());
        assert_eq!(game.previous_position, body.eyes());
        assert_eq!(game.pitch.to_bits(), 0.0_f32.to_bits());
        r.step();
        assert!(r.simulation().game().body.unwrap().on_ground);
    }

    #[test]
    fn the_mouse_turns_the_view_while_landing() {
        let game = Sandbox::new(WorldKind::Terrain).landing();
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        let start = Sandbox::new(WorldKind::Terrain);
        r.input_look(Vec2::new(100.0, 50.0));
        r.step();
        let game = r.simulation().game();
        assert_eq!(game.mode, Mode::Landing);
        // To the right and down, both of which are smaller angles.
        let turned = (start.yaw - game.yaw).rem_euclid(TAU);
        assert!((turned - 100.0 * game.sensitivity).abs() < 1e-5);
        let lowered = start.pitch - game.pitch;
        assert!((lowered - 50.0 * game.sensitivity).abs() < 1e-5);
    }

    /// A body left in terrain that unloads stays where it is, at rest.
    #[test]
    fn a_body_left_far_behind_is_held() {
        let game = Sandbox::new(WorldKind::Terrain).landing();
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        r.input_param(id_of(&r, "sandbox:view_distance"), 4.0);
        r.step();
        r.finish_loading();
        r.step();
        r.step();
        for button in [Button::G, Button::W, Button::E] {
            r.input_button(button, true, false);
        }
        let speed = r.simulation().game().params.unwrap().speed;
        r.input_param(speed, 50.0);
        // 200 m/s for 3 s, well beyond the 6 chunks that are kept.
        for _ in 0..90 {
            r.step();
        }
        r.finish_loading();
        let held = r.simulation().game().body.unwrap();
        assert!(
            !r.world()
                .is_loaded(WorldPos::from(held.position.floor().as_i64vec3()))
        );
        r.step();
        assert_eq!(r.simulation().game().body, Some(Body::at(held.position)));
    }

    #[test]
    fn g_while_landing_flies() {
        let game = Sandbox::new(WorldKind::Terrain).landing();
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        r.input_button(Button::G, true, false);
        r.step();
        let game = r.simulation().game();
        assert_eq!((game.mode, game.body), (Mode::Flying, None));
    }

    #[test]
    fn a_flight_played_while_walking_ends_flying() {
        let mut r = walking(HZ, Vec3::new(102.5, 1.0, 105.5), &[FLOOR]);
        // The shapes have no flight: F changes nothing.
        tap(&mut r, Button::F);
        assert_eq!(game(&r).mode, Mode::Walking);

        let mut sandbox = Sandbox::new(WorldKind::Shapes);
        (sandbox.mode, sandbox.body) = (Mode::Walking, Some(body(&r)));
        sandbox.pilot = Pilot::new(Some(hovering(Vec3::new(110.5, 8.0, 105.5))));
        let mut r = built(sandbox, HZ, &[FLOOR]);
        r.step();
        // The flight starts in the middle of a jump, which it does not freeze.
        tap(&mut r, Button::Space);
        tap(&mut r, Button::F);
        assert_eq!(game(&r).mode, Mode::Flying);
        assert!(body(&r).position.y > 1.0 && !body(&r).on_ground);
        step(&mut r, HZ);
        assert!(game(&r).pilot.flying());
        assert!(body(&r).on_ground, "landed during the flight");
        // G is ignored while it plays.
        tap(&mut r, Button::G);
        assert_eq!(game(&r).mode, Mode::Flying);
        tap(&mut r, Button::F);
        assert_eq!(game(&r).mode, Mode::Flying);
        assert_eq!(body(&r).position, Vec3::new(102.5, 1.0, 105.5));
    }

    /// The M9 plan's minute: walking, running and jumping over the default
    /// terrain, with everything loaded after every tick, so that it is the same
    /// on every machine.
    #[test]
    fn a_minute_of_walking_over_the_terrain_stays_free() {
        let game = Sandbox::new(WorldKind::Terrain).landing();
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        r.input_param(id_of(&r, "sandbox:view_distance"), 4.0);
        for _ in 0..2 {
            r.step();
            r.finish_loading();
        }
        assert_eq!(r.simulation().game().mode, Mode::Walking);
        let sensitivity = r.simulation().game().sensitivity;

        let body_of = |r: &Runner<Sandbox>| r.simulation().game().body.unwrap();
        let (mut path, mut higher, mut take_off) = (0.0, 0, None);
        let mut turn = 0.0;
        r.input_button(Button::W, true, false);
        for tick in 0..60 * HZ {
            // Spells of 3 s of jumping and of 5 s of running, out of step.
            r.input_button(Button::Space, tick / 90 % 2 == 1, false);
            r.input_button(Button::LeftShift, tick / 150 % 3 == 1, false);
            r.input_look(Vec2::new(turn / sensitivity, 0.0));
            let before = body_of(&r);
            r.step();
            r.finish_loading();
            let after = body_of(&r);

            for x in cells(after.position)[0].clone() {
                for y in cells(after.position)[1].clone() {
                    for z in cells(after.position)[2].clone() {
                        let pos = WorldPos::new(x, y, z);
                        assert!(r.world().is_loaded(pos), "held at tick {tick}");
                        assert_eq!(r.world().block(pos), BlockId::AIR, "tick {tick}");
                    }
                }
            }
            let step = Vec2::new(after.position.x, after.position.z)
                .distance(Vec2::new(before.position.x, before.position.z));
            path += step;
            // Away from a cliff it walked into, and a gentle curve every 10 s.
            turn = if step < 0.02 {
                0.7
            } else if tick % 300 == 299 {
                1.7
            } else {
                0.0
            };
            if before.on_ground && !after.on_ground && after.velocity.y > 0.0 {
                take_off = Some(before.position.y);
            } else if after.on_ground
                && let Some(from) = take_off.take()
            {
                higher += u32::from(after.position.y > from);
            }
        }
        assert!(path >= 150.0, "{path} m");
        assert!(higher >= 10, "{higher} jumps ended higher");
    }
}
