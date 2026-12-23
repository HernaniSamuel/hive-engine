//! `move_box` against worlds written by hand, and random moves in random
//! worlds checked against a search of every block.

// Clippy exempts `unwrap` only inside `#[test]` functions; a helper of one may
// stop at the first error too.
#![allow(clippy::unwrap_used)]
// The positions compared with `==` are exact: whole and half blocks, or a
// value the move must reproduce bit for bit.
#![allow(clippy::float_cmp)]

use glam::Vec3;
use hive_physics::{BoxMove, MoveStart, Moved, move_box};
use hive_world::{BlockProperties, ChunkPos, RegistryBuilder, World, WorldPos};

/// A player's box.
const PLAYER: Vec3 = Vec3::new(0.6, 1.8, 0.6);

/// A world with stone in every block from the first to the second corner of
/// each pair, both included.
fn world_with(cuboids: &[([i64; 3], [i64; 3])]) -> World {
    let mut builder = RegistryBuilder::new();
    let properties = BlockProperties {
        color: [0.5; 3],
        opaque: true,
        textures: None,
    };
    let stone = builder.register("game:stone", properties).unwrap();
    let mut world = World::new(builder.build());
    let mut edits = Vec::new();
    for &(from, to) in cuboids {
        for x in from[0]..=to[0] {
            for y in from[1]..=to[1] {
                for z in from[2]..=to[2] {
                    edits.push((WorldPos::new(x, y, z), stone));
                }
            }
        }
    }
    world.set_blocks(&edits).unwrap();
    world
}

fn request(position: [f32; 3], size: Vec3, motion: [f32; 3]) -> BoxMove {
    BoxMove {
        position: Vec3::from_array(position),
        size,
        motion: Vec3::from_array(motion),
    }
}

/// A move with every chunk loaded, and its contacts.
fn go(world: &World, request: &BoxMove) -> (Moved, Vec<WorldPos>) {
    let mut contacts = Vec::new();
    let moved = move_box(world, |_| true, request, &mut contacts);
    (moved, contacts)
}

fn stopped(moved: &Moved) -> [bool; 3] {
    [moved.stopped_x, moved.stopped_y, moved.stopped_z]
}

/// The blocks, sorted, to compare a list of contacts.
fn sorted(blocks: &[WorldPos]) -> Vec<[i64; 3]> {
    let mut blocks: Vec<_> = blocks.iter().map(|b| [b.x, b.y, b.z]).collect();
    blocks.sort_unstable();
    blocks
}

#[test]
fn a_fall_onto_a_floor_lands_exactly_on_it() {
    for top in [0, 1, -7, 32, -32, 100_000] {
        let world = world_with(&[([-2, top - 1, -2], [2, top - 1, 2])]);
        let y = top as f32;
        let (moved, contacts) = go(
            &world,
            &request([0.5, y + 2.3, 0.5], PLAYER, [0.0, -5.0, 0.0]),
        );
        assert_eq!(moved.start, MoveStart::Free);
        assert_eq!(moved.position, Vec3::new(0.5, y, 0.5), "top {top}");
        assert_eq!(stopped(&moved), [false, true, false]);
        assert!(moved.on_ground);
        assert_eq!(sorted(&contacts), [[0, top - 1, 0]]);
        // Standing: gravity pushes into the floor and nothing moves.
        let still = request([0.5, y, 0.5], PLAYER, [0.0, -0.01, 0.0]);
        let (again, _) = go(&world, &still);
        assert_eq!(again.position, moved.position);
        assert!(again.stopped_y && again.on_ground);
        // No motion at all is on the ground too; upwards is not.
        let (rest, _) = go(&world, &request([0.5, y, 0.5], PLAYER, [0.0; 3]));
        assert!(rest.on_ground && !rest.stopped_y);
        let (up, _) = go(&world, &request([0.5, y, 0.5], PLAYER, [0.0, 0.1, 0.0]));
        assert!(!up.on_ground);
    }
}

#[test]
fn walls_on_both_sides_of_x_and_z_stop_a_box_against_them() {
    // Planes at, before and after chunk borders, at both signs.
    for plane in [-33, -32, -31, -1, 0, 1, 10, 31, 32, 33, 100_000] {
        for axis in [0, 2] {
            for side in [-1i64, 1] {
                let layer = if side > 0 { plane } else { plane - 1 };
                let (mut low, mut high) = ([-3i64, 0, -3], [3, 1, 3]);
                low[axis] = layer;
                high[axis] = layer;
                for other in [0, 2] {
                    if other != axis {
                        (low[other], high[other]) = (-3, 3);
                    }
                }
                let world = world_with(&[(low, high)]);
                let mut position = [0.5, 0.0, 0.5];
                position[axis] = plane as f32 - side as f32 * 1.5;
                let mut motion = [0.0; 3];
                motion[axis] = side as f32 * 4.0;
                let (moved, contacts) = go(&world, &request(position, PLAYER, motion));

                let label = format!("plane {plane}, axis {axis}, side {side}");
                assert_eq!(moved.start, MoveStart::Free, "{label}");
                let mut expected = [false; 3];
                expected[axis] = true;
                assert_eq!(stopped(&moved), expected, "{label}");
                // The nearest `f32` that is not inside: the next one is.
                let end = moved.position[axis];
                let edge = |p: f32| f64::from(p) + side as f64 * f64::from(PLAYER[axis]) / 2.0;
                let next = if side > 0 {
                    end.next_up()
                } else {
                    end.next_down()
                };
                let past = |p| (edge(p) - plane as f64) * side as f64;
                assert!(past(end) <= 0.0 && past(next) > 0.0, "{label}: {end}");
                // Two blocks high: the player's 1.8.
                assert_eq!(contacts.len(), 2, "{label}");
                let along = |b: &WorldPos| if axis == 0 { b.x } else { b.z };
                assert!(contacts.iter().all(|b| along(b) == layer), "{label}");
                // Pushing again does not move it.
                let again = request(moved.position.to_array(), PLAYER, motion);
                assert_eq!(go(&world, &again).0.position, moved.position, "{label}");
            }
        }
    }
}

#[test]
fn a_box_slides_along_a_wall() {
    let world = world_with(&[([2, 0, -8], [2, 3, 8]), ([-8, -1, -8], [8, -1, 8])]);
    let (moved, _) = go(&world, &request([1.0, 0.0, 0.5], PLAYER, [2.0, -0.1, 3.0]));
    assert_eq!(stopped(&moved), [true, true, false]);
    assert!((moved.position.x - 1.7).abs() < 1e-6);
    assert_eq!(moved.position.z, 3.5);
    assert!(moved.on_ground);
}

#[test]
fn a_ceiling_stops_a_jump() {
    let world = world_with(&[([-2, 4, -2], [2, 4, 2])]);
    let (moved, contacts) = go(&world, &request([0.5, 1.0, 0.5], PLAYER, [0.0, 5.0, 0.0]));
    assert_eq!(stopped(&moved), [false, true, false]);
    assert!(!moved.on_ground);
    let head = f64::from(moved.position.y) + f64::from(PLAYER.y);
    assert!((0.0..1e-6).contains(&(4.0 - head)), "head at {head}");
    assert_eq!(sorted(&contacts), [[0, 4, 0]]);
}

#[test]
fn a_box_goes_through_a_gap_exactly_as_wide_or_as_high() {
    // A shaft one block wide on x.
    let world = world_with(&[([0, 0, 0], [0, 0, 0]), ([2, 0, 0], [2, 0, 0])]);
    let fits = request([1.5, 3.0, 0.5], Vec3::new(1.0, 1.0, 0.5), [0.0, -3.0, 0.0]);
    let (moved, contacts) = go(&world, &fits);
    assert_eq!(moved.position, Vec3::new(1.5, 0.0, 0.5));
    assert_eq!(stopped(&moved), [false; 3]);
    assert!(contacts.is_empty());
    let wide = BoxMove {
        size: Vec3::new(1.0f32.next_up(), 1.0, 0.5),
        ..fits
    };
    let (moved, contacts) = go(&world, &wide);
    assert_eq!(moved.position.y, 1.0);
    assert!(moved.stopped_y);
    assert_eq!(sorted(&contacts), [[0, 0, 0], [2, 0, 0]]);

    // A tunnel two blocks high along x, its floor at y = 0.
    let world = world_with(&[([0, -1, -2], [8, -1, 2]), ([2, 2, -2], [8, 2, 2])]);
    let enter = |height| {
        request(
            [0.5, 0.0, 0.5],
            Vec3::new(0.6, height, 0.6),
            [5.0, -0.1, 0.0],
        )
    };
    let (moved, _) = go(&world, &enter(2.0));
    assert_eq!(moved.position, Vec3::new(5.5, 0.0, 0.5));
    let (moved, contacts) = go(&world, &enter(2.0f32.next_up()));
    assert!(moved.stopped_x);
    assert!(moved.position.x < 2.0);
    assert!(contacts.contains(&WorldPos::new(2, 2, 0)));
}

#[test]
fn a_floor_one_block_thick_stops_the_longest_fall() {
    let world = world_with(&[([-1, -1, -1], [1, -1, 1])]);
    for motion in [-1024.0, -1e30] {
        let (moved, _) = go(
            &world,
            &request([0.5, 1000.0, 0.5], PLAYER, [0.0, motion, 0.0]),
        );
        assert_eq!(moved.position, Vec3::new(0.5, 0.0, 0.5));
        assert!(moved.on_ground);
    }
}

#[test]
fn a_motion_is_cut_to_1024_on_each_axis() {
    let world = world_with(&[]);
    let (moved, _) = go(
        &world,
        &request([0.5, 0.0, 0.5], PLAYER, [5000.0, -5000.0, f32::MAX]),
    );
    assert_eq!(moved.position, Vec3::new(1024.5, -1024.0, 1024.5));
    assert_eq!(stopped(&moved), [false; 3]);
}

#[test]
fn the_edge_of_a_floor_stops_a_box_whose_middle_is_past_it() {
    // The floor ends at x = 4.
    let world = world_with(&[([0, -1, 0], [3, -1, 0])]);
    let fall = |x| request([x, 1.0, 0.5], PLAYER, [0.0, -2.0, 0.0]);
    let (moved, _) = go(&world, &fall(4.2));
    assert_eq!(moved.position.y, 0.0);
    assert!(moved.on_ground);
    let (moved, _) = go(&world, &fall(4.35));
    assert_eq!(moved.position.y, -1.0);
    assert!(!moved.on_ground && !moved.stopped_y);
}

#[test]
fn walking_off_a_floor_leaves_the_ground() {
    let world = world_with(&[([0, -1, 0], [3, -1, 0])]);
    let step = |x| request([x, 0.0, 0.5], PLAYER, [0.2, 0.0, 0.0]);
    assert!(go(&world, &step(4.0)).0.on_ground);
    assert!(!go(&world, &step(4.2)).0.on_ground);
}

#[test]
fn a_chunk_not_loaded_stops_a_box_and_holds_one_that_starts_in_it() {
    let world = world_with(&[([0, -1, 0], [40, -1, 0])]);
    let missing = ChunkPos::new(1, 0, 0).unwrap();
    let loaded = |pos| pos != missing;
    let mut contacts = Vec::new();
    let towards = request([30.0, 0.0, 0.5], PLAYER, [5.0, 0.0, 0.0]);
    let moved = move_box(&world, loaded, &towards, &mut contacts);
    assert!(moved.stopped_x);
    assert!((0.0..1e-5).contains(&(31.7 - moved.position.x)));
    assert!(contacts.is_empty(), "no block stopped it");

    // It is not ground: a floorless box stopped on top of it.
    let below = ChunkPos::new(0, -1, 0).unwrap();
    let air = world_with(&[]);
    let down = request([0.5, 1.0, 0.5], PLAYER, [0.0, -3.0, 0.0]);
    let moved = move_box(&air, |pos| pos != below, &down, &mut contacts);
    assert_eq!(moved.position.y, 0.0);
    assert!(moved.stopped_y && !moved.on_ground);

    // Straddling the border, also into a block: held as not loaded.
    for x in [31.9, 33.0] {
        let start = request([x, -0.5, 0.5], PLAYER, [-5.0, 1.0, 0.0]);
        let moved = move_box(&world, loaded, &start, &mut contacts);
        assert_eq!(moved.start, MoveStart::NotLoaded);
        assert_eq!(moved.position, start.position);
        assert_eq!(stopped(&moved), [false; 3]);
        assert!(!moved.on_ground && contacts.is_empty());
    }
}

/// The layer that stops the box is half in a chunk not loaded and half in a
/// loaded one, whichever of the two is read first.
#[test]
fn blocks_beside_a_chunk_not_loaded_are_still_contacts() {
    for (missing_z, block_z) in [(1, 31), (0, 32)] {
        let world = world_with(&[([32, 0, block_z], [32, 0, block_z])]);
        let missing = ChunkPos::new(1, 0, missing_z).unwrap();
        let mut contacts = Vec::new();
        let across = request([30.0, 0.0, 32.0], PLAYER, [5.0, 0.0, 0.0]);
        let moved = move_box(&world, |pos| pos != missing, &across, &mut contacts);
        assert_eq!(moved.start, MoveStart::Free);
        assert_eq!(stopped(&moved), [true, false, false]);
        assert_eq!(contacts, [WorldPos::new(32, 0, block_z)]);
    }
}

#[test]
fn a_box_inside_a_block_does_not_move() {
    let world = world_with(&[([0, 0, 0], [0, 0, 0])]);
    let start = request([1.2, 0.0, 0.5], PLAYER, [1.0, -1.0, 1.0]);
    let (moved, contacts) = go(&world, &start);
    assert_eq!(moved.start, MoveStart::InsideBlock);
    assert_eq!(moved.position, start.position);
    assert_eq!(stopped(&moved), [false; 3]);
    assert!(!moved.on_ground && contacts.is_empty());
    // Touching the block is not being inside it.
    let beside = request([1.5, 0.0, 0.5], Vec3::ONE, [0.0; 3]);
    assert_eq!(go(&world, &beside).0.start, MoveStart::Free);
}

#[test]
fn a_box_that_is_not_one_is_invalid() {
    // A block where the box is: an invalid one is not looked for.
    let world = world_with(&[([0, 0, 0], [0, 0, 0])]);
    let good = request([0.5, 0.0, 0.5], PLAYER, [0.0, -1.0, 0.0]);
    assert_eq!(go(&world, &good).0.start, MoveStart::InsideBlock);
    let mut bad = Vec::new();
    for axis in 0..3 {
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut position = good;
            position.position[axis] = value;
            let mut size = good;
            size.size[axis] = value;
            let mut motion = good;
            motion.motion[axis] = value;
            bad.extend([position, size, motion]);
        }
        let limit = 2f32.powi(45);
        for value in [limit.next_up(), -limit.next_up()] {
            let mut position = good;
            position.position[axis] = value;
            bad.push(position);
        }
        for value in [0.0, -1.0, 0.0625f32.next_down(), 16f32.next_up()] {
            let mut size = good;
            size.size[axis] = value;
            bad.push(size);
        }
    }
    for request in bad {
        let (moved, contacts) = go(&world, &request);
        assert_eq!(moved.start, MoveStart::Invalid, "{request:?}");
        // Bit for bit, NaN included.
        assert_eq!(
            moved.position.to_array().map(f32::to_bits),
            request.position.to_array().map(f32::to_bits)
        );
        assert_eq!(stopped(&moved), [false; 3]);
        assert!(!moved.on_ground && contacts.is_empty());
    }
    // The limits themselves are boxes.
    let air = world_with(&[]);
    for size in [0.0625, 16.0] {
        let request = request([0.0; 3], Vec3::splat(size), [0.0; 3]);
        assert_eq!(go(&air, &request).0.start, MoveStart::Free);
    }
}

#[test]
fn the_smallest_box_at_the_farthest_positions_is_told_apart_from_rock_and_air() {
    let far = 2f32.powi(45);
    let size = Vec3::splat(0.0625);
    for signs in 0..8 {
        let position = [0, 1, 2].map(|axis| if signs >> axis & 1 == 0 { far } else { -far });
        let block = position.map(|p| p as i64);
        let rock = world_with(&[(block.map(|b| b - 2), block.map(|b| b + 2))]);
        let request = request(position, size, [1024.0, -1024.0, 1024.0]);
        assert_eq!(go(&rock, &request).0.start, MoveStart::InsideBlock);
        let (moved, _) = go(&world_with(&[]), &request);
        assert_eq!(moved.start, MoveStart::Free);
        // `f32` steps by far more than any motion here.
        assert_eq!(moved.position, request.position);
    }
}

#[test]
fn where_f32_steps_by_128_rock_still_stops_a_box() {
    let start = 2f32.powi(30);
    let block = 1i64 << 30;
    // A wall 256 blocks on, across a player's box at the origin of y and z.
    let world = world_with(&[([block + 256, 0, 0], [block + 256, 1, 0])]);
    let request = request([start, 0.0, 0.5], PLAYER, [512.0, 0.0, 0.0]);
    let (moved, contacts) = go(&world, &request);
    assert!(moved.stopped_x);
    assert_eq!(moved.position.x, start + 128.0);
    assert_eq!(contacts.len(), 2);
}

#[test]
fn contacts_are_the_blocks_that_stopped_the_box_appended_to_the_list() {
    let world = world_with(&[
        // A floor, a wall on +x two blocks wide in z, and one on +z.
        ([0, -1, 0], [3, -1, 3]),
        ([2, 0, 0], [2, 3, 1]),
        ([0, 0, 3], [1, 0, 3]),
        // Behind the wall: never reached.
        ([3, 0, 0], [3, 3, 1]),
    ]);
    let kept = WorldPos::new(9, 9, 9);
    let mut contacts = vec![kept];
    let request = request([1.0, 0.0, 1.0], PLAYER, [3.0, -1.0, 3.0]);
    move_box(&world, |_| true, &request, &mut contacts);
    assert_eq!(contacts[0], kept);
    let mut expected = Vec::new();
    // Under the start of the box, x and z from 0.7 to 1.3.
    for x in 0..2 {
        for z in 0..2 {
            expected.push([x, -1, z]);
        }
    }
    // The wall on x, as wide as the box is in z.
    for y in 0..2 {
        for z in 0..2 {
            expected.push([2, y, z]);
        }
    }
    // The wall on z, from where x left the box, 1.4 to 2.0.
    expected.push([1, 0, 3]);
    expected.sort_unstable();
    assert_eq!(sorted(&contacts[1..]), expected);
}

/// Xorshift with a fixed seed (no `rand`): every run tries the same worlds and
/// moves.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number in `low..high`.
    fn between(&mut self, low: f32, high: f32) -> f32 {
        // The top 24 bits, the best mixed, as a fraction an `f32` holds.
        let fraction = (self.next() >> 40) as f32 / (1u32 << 24) as f32;
        low + fraction * (high - low)
    }

    fn one_in(&mut self, n: u64) -> bool {
        (self.next() >> 32).is_multiple_of(n)
    }
}

/// The low and high corners of a box, computed here apart from the code.
type Corners = ([f64; 3], [f64; 3]);

fn corners(position: Vec3, size: Vec3) -> Corners {
    let p = position.to_array().map(f64::from);
    let s = size.to_array().map(f64::from);
    (
        [p[0] - s[0] * 0.5, p[1], p[2] - s[2] * 0.5],
        [p[0] + s[0] * 0.5, p[1] + s[1], p[2] + s[2] * 0.5],
    )
}

/// Whether the inside of the box reaches the cube of side `side` at `low`.
fn overlaps((min, max): Corners, low: [i64; 3], side: i64) -> bool {
    (0..3).all(|a| min[a] < (low[a] + side) as f64 && max[a] > low[a] as f64)
}

/// The solid space of a random world.
struct Solid {
    blocks: Vec<[i64; 3]>,
    missing: Option<ChunkPos>,
}

impl Solid {
    fn meets(&self, corners: Corners) -> bool {
        self.blocks.iter().any(|&b| overlaps(corners, b, 1))
            || self.missing.is_some_and(|c| {
                let o = c.origin();
                overlaps(corners, [o.x, o.y, o.z], 32)
            })
    }
}

/// Checks one move of a free box: it ends free, goes no farther than asked and
/// less only where stopped, and passes through nothing on the way.
fn check(solid: &Solid, request: &BoxMove, moved: &Moved) {
    let label = || format!("{request:?} gave {moved:?}");
    assert_eq!(moved.start, MoveStart::Free, "{}", label());
    assert!(
        !solid.meets(corners(moved.position, request.size)),
        "{}",
        label()
    );
    let mut at = request.position;
    let stopped = stopped(moved);
    for axis in [1, 0, 2] {
        let (from, end) = (request.position[axis], moved.position[axis]);
        // What was asked, as an `f32` position holds it.
        let asked = (f64::from(from) + f64::from(request.motion[axis])) as f32;
        assert!(
            (from.min(asked)..=from.max(asked)).contains(&end),
            "{}",
            label()
        );
        assert!(stopped[axis] || end == asked, "{}", label());
        // Everything between the two ends of this axis's path is free.
        let (before_low, before_high) = corners(at, request.size);
        at[axis] = end;
        let (after_low, after_high) = corners(at, request.size);
        let swept = (
            [0, 1, 2].map(|a| before_low[a].min(after_low[a])),
            [0, 1, 2].map(|a| before_high[a].max(after_high[a])),
        );
        assert!(!solid.meets(swept), "axis {axis}: {}", label());
    }
}

#[test]
fn random_moves_never_leave_a_free_box_in_a_block() {
    // Blocks from −HALF to HALF around a corner of eight chunks, which the
    // multiples of 32 below are.
    const HALF: i64 = 8;
    const MOVES: usize = 20_000;
    // Arbitrary and not zero, as xorshift needs.
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut counts = [0; 3];
    // At the origin, 10^5 and 10^7, on both sides: 100 000 moves in all.
    for centre in [0, 100_000, -100_000, 10_000_000, -10_000_000i64] {
        let mut blocks = Vec::new();
        let mut cuboids = Vec::new();
        for x in centre - HALF..centre + HALF {
            for y in centre - HALF..centre + HALF {
                for z in centre - HALF..centre + HALF {
                    if random.one_in(12) {
                        blocks.push([x, y, z]);
                        cuboids.push(([x, y, z], [x, y, z]));
                    }
                }
            }
        }
        let world = world_with(&cuboids);
        let chunk = (centre + HALF / 2) >> 5;
        let solid = Solid {
            blocks,
            // One of the eight chunks is not loaded.
            missing: ChunkPos::new(chunk, chunk, chunk),
        };
        let loaded = |pos| Some(pos) != solid.missing;

        // A new box, free, somewhere in the blocks.
        let spawn = |random: &mut Random| loop {
            let half = HALF as f32;
            let position = [0; 3].map(|_| centre as f32 + random.between(-half, half));
            // Some on whole blocks, touching what is beside them.
            let position =
                Vec3::from_array(position.map(|p| if random.one_in(4) { p.floor() } else { p }));
            let size = if random.one_in(2) {
                PLAYER
            } else {
                Vec3::from_array([0; 3].map(|_| random.between(0.0625, 3.0)))
            };
            if !solid.meets(corners(position, size)) {
                return (position, size);
            }
        };

        let (mut position, mut size) = spawn(&mut random);
        let mut contacts = Vec::new();
        for i in 0..MOVES {
            // Mostly a step, sometimes far enough to skip blocks.
            let reach = if random.one_in(8) { 40.0 } else { 3.0 };
            let motion = [0; 3].map(|_| {
                if random.one_in(6) {
                    0.0
                } else {
                    random.between(-reach, reach)
                }
            });
            let request = request(position.to_array(), size, motion);
            contacts.clear();
            let moved = move_box(&world, loaded, &request, &mut contacts);
            check(&solid, &request, &moved);
            for (count, stopped) in counts.iter_mut().zip(stopped(&moved)) {
                *count += usize::from(stopped);
            }
            position = moved.position;
            // The same box goes on, until it wanders off or for a while.
            let away = position
                .to_array()
                .iter()
                .any(|&p| (p - centre as f32).abs() > HALF as f32 + 2.0);
            if away || i % 32 == 31 {
                (position, size) = spawn(&mut random);
            }
        }
    }
    // Every axis is stopped often.
    assert!(counts.iter().all(|&c| c > 5000), "{counts:?}");
}
