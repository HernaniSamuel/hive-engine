//! `raycast` against worlds written by hand, and against a brute-force search
//! over random worlds and rays.

// Clippy exempts `unwrap` only inside `#[test]` functions; a helper of one may
// stop at the first error too.
#![allow(clippy::unwrap_used)]
// The distances compared with `==` are exact: rays along an axis, from half
// and whole blocks.
#![allow(clippy::float_cmp)]

use std::cell::RefCell;

use glam::Vec3;
use hive_physics::{Ray, RayHit, raycast};
use hive_world::{
    BlockId, BlockProperties, CHUNK_SIZE, ChunkPos, RegistryBuilder, World, WorldPos,
};

/// An empty world and its one block.
fn world() -> (World, BlockId) {
    let mut builder = RegistryBuilder::new();
    let properties = BlockProperties {
        color: [0.5; 3],
        opaque: true,
        textures: None,
    };
    let stone = builder.register("game:stone", properties).unwrap();
    (World::new(builder.build()), stone)
}

/// A world with stone at each of `blocks`.
fn world_with(blocks: &[[i32; 3]]) -> World {
    let (mut world, stone) = world();
    for &[x, y, z] in blocks {
        world.set_block(WorldPos::new(x, y, z), stone).unwrap();
    }
    world
}

fn at(x: i32, y: i32, z: i32) -> WorldPos {
    WorldPos::new(x, y, z)
}

fn ray(origin: [f32; 3], direction: [f32; 3], reach: f32) -> Ray {
    Ray {
        origin: Vec3::from_array(origin),
        direction: Vec3::from_array(direction),
        reach,
    }
}

/// A ray cast with every chunk loaded.
fn cast(world: &World, ray: &Ray) -> Option<RayHit> {
    raycast(world, |_| true, ray)
}

fn hit(block: WorldPos, before: Option<WorldPos>, distance: f32) -> RayHit {
    RayHit {
        block,
        before,
        distance,
    }
}

#[test]
fn each_face_of_a_block_is_hit_with_the_block_in_front_of_it() {
    let world = world_with(&[[4, 5, 6]]);
    // From 3 blocks off the middle of each face, towards the block.
    for axis in 0..3 {
        for side in [-1, 1] {
            let mut origin = [4.5, 5.5, 6.5];
            origin[axis] += 3.0 * side as f32;
            let mut direction = [0.0; 3];
            direction[axis] = -side as f32;
            let mut before = [4, 5, 6];
            before[axis] += side;
            let [x, y, z] = before;
            assert_eq!(
                cast(&world, &ray(origin, direction, 8.0)),
                Some(hit(at(4, 5, 6), Some(at(x, y, z)), 2.5)),
                "axis {axis}, side {side}"
            );
        }
    }
}

#[test]
fn only_the_direction_of_the_direction_matters() {
    let world = world_with(&[[0, 0, -5]]);
    for length in [1e-40, 0.25, 1.0, 1e30] {
        assert_eq!(
            cast(&world, &ray([0.5, 0.5, 0.5], [0.0, 0.0, -length], 8.0)),
            Some(hit(at(0, 0, -5), Some(at(0, 0, -4)), 4.5)),
            "length {length}"
        );
    }
}

#[test]
fn a_ray_crosses_chunk_borders_into_negative_positions() {
    for x in [-1, -32, -33, -40] {
        let world = world_with(&[[x, -1, -1]]);
        assert_eq!(
            cast(&world, &ray([0.5, -0.5, -0.5], [-1.0, 0.0, 0.0], 64.0)),
            Some(hit(at(x, -1, -1), Some(at(x + 1, -1, -1)), -x as f32 - 0.5)),
            "block at x {x}"
        );
    }
    // The block is in one chunk and the one before it in the next.
    let world = world_with(&[[CHUNK_SIZE, 0, 0]]);
    assert_eq!(
        cast(&world, &ray([29.5, 0.5, 0.5], [1.0, 0.0, 0.0], 8.0)),
        Some(hit(at(32, 0, 0), Some(at(31, 0, 0)), 2.5))
    );
}

#[test]
fn a_ray_that_starts_inside_a_block_hits_it_at_once() {
    let world = world_with(&[[-3, 0, 0], [-2, 0, 0]]);
    let inside = ray([-2.5, 0.5, 0.5], [1.0, 0.0, 0.0], 0.0);
    assert_eq!(cast(&world, &inside), Some(hit(at(-3, 0, 0), None, 0.0)));
    // The plane between two blocks belongs to the positive side: going down
    // from the top of a block, that is a step into it at distance 0.
    let world = world_with(&[[0, 0, 0]]);
    let on_top = ray([0.5, 1.0, 0.5], [0.0, -1.0, 0.0], 0.0);
    assert_eq!(
        cast(&world, &on_top),
        Some(hit(at(0, 0, 0), Some(at(0, 1, 0)), 0.0))
    );
}

#[test]
fn a_crossing_of_an_edge_or_a_corner_steps_x_then_y_then_z() {
    let origin = [0.5, 0.5, 0.5];
    let world = world_with(&[[1, 0, 0], [0, 1, 0]]);
    let edge = cast(&world, &ray(origin, [1.0, 1.0, 0.0], 8.0)).unwrap();
    assert_eq!((edge.block, edge.before), (at(1, 0, 0), Some(at(0, 0, 0))));
    let world = world_with(&[[0, 1, 0], [0, 0, 1]]);
    let edge = cast(&world, &ray(origin, [0.0, 1.0, 1.0], 8.0)).unwrap();
    assert_eq!(edge.block, at(0, 1, 0));
    let world = world_with(&[[1, 1, 1]]);
    let corner = cast(&world, &ray(origin, [1.0, 1.0, 1.0], 8.0)).unwrap();
    assert_eq!(
        (corner.block, corner.before),
        (at(1, 1, 1), Some(at(1, 1, 0)))
    );
}

#[test]
fn a_block_at_exactly_the_reach_counts() {
    let world = world_with(&[[0, 0, 8]]);
    let short = |reach| ray([0.5, 0.5, 0.0], [0.0, 0.0, 1.0], reach);
    assert_eq!(
        cast(&world, &short(8.0)),
        Some(hit(at(0, 0, 8), Some(at(0, 0, 7)), 8.0))
    );
    assert_eq!(cast(&world, &short(8.0f32.next_down())), None);
    assert_eq!(cast(&world, &short(0.0)), None);
}

#[test]
fn the_reach_is_capped_at_1024_blocks() {
    let origin = [0.5, 0.5, 0.0];
    let along_z = [0.0, 0.0, 1.0];
    for reach in [2000.0, f32::INFINITY] {
        let world = world_with(&[[0, 0, 1024]]);
        let found = cast(&world, &ray(origin, along_z, reach)).unwrap();
        assert_eq!(found.distance, 1024.0, "reach {reach}");
        let world = world_with(&[[0, 0, 1025]]);
        assert_eq!(cast(&world, &ray(origin, along_z, reach)), None);
    }
}

#[test]
fn a_ray_that_names_none_hits_nothing() {
    // The origin is inside the block, so any ray that is walked hits.
    let world = world_with(&[[0, 0, 0]]);
    let good = ray([0.5, 0.5, 0.5], [1.0, 0.0, 0.0], 8.0);
    assert!(cast(&world, &good).is_some());
    let mut refused = vec![
        Ray {
            direction: Vec3::ZERO,
            ..good
        },
        Ray {
            direction: -Vec3::ZERO,
            ..good
        },
    ];
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for axis in 0..3 {
            let mut direction = good;
            direction.direction[axis] = bad;
            let mut origin = good;
            origin.origin[axis] = bad;
            refused.extend([direction, origin]);
        }
    }
    for outside in [3e9, -3e9, 2_147_483_648.0] {
        for axis in 0..3 {
            let mut origin = good;
            origin.origin[axis] = outside;
            refused.push(origin);
        }
    }
    for reach in [f32::NAN, -1.0, f32::NEG_INFINITY] {
        refused.push(Ray { reach, ..good });
    }
    for ray in refused {
        assert_eq!(cast(&world, &ray), None, "{ray:?}");
    }
}

#[test]
fn a_ray_ends_at_the_edge_of_the_world() {
    // The last `f32` below 2³¹ is 127 blocks from the last block.
    let near_top = 2_147_483_520.0;
    let (empty, _) = world();
    let edge = world_with(&[[i32::MAX, 0, 0]]);
    let up = ray([near_top, 0.5, 0.5], [1.0, 0.0, 0.0], 1024.0);
    assert_eq!(
        cast(&edge, &up),
        Some(hit(at(i32::MAX, 0, 0), Some(at(i32::MAX - 1, 0, 0)), 127.0))
    );
    assert_eq!(cast(&empty, &up), None);
    // −2³¹ is the first block's own plane: one step down leaves the world.
    let down = ray([-2_147_483_648.0, 0.5, 0.5], [-1.0, 0.0, 0.0], 1024.0);
    assert_eq!(cast(&empty, &down), None);
}

#[test]
fn a_ray_ends_at_the_first_chunk_not_loaded() {
    let world = world_with(&[[70, 0, 0]]);
    let along = ray([0.5, 0.5, 0.5], [1.0, 0.0, 0.0], 100.0);
    let missing = ChunkPos::new(1, 0, 0).unwrap();
    let asked = RefCell::new(Vec::new());
    let loaded = |pos| {
        asked.borrow_mut().push(pos);
        pos != missing
    };
    assert_eq!(raycast(&world, loaded, &along), None);
    // Asked once for each chunk entered, and nothing past the missing one.
    assert_eq!(asked.take(), [ChunkPos::new(0, 0, 0).unwrap(), missing]);
    assert!(cast(&world, &along).is_some());
    // The chunk the ray starts in counts too, even with a block there.
    let world = world_with(&[[0, 0, 0]]);
    assert_eq!(raycast(&world, |_| false, &along), None);
}

/// Xorshift with a fixed seed (no `rand`): every run tries the same worlds and
/// rays.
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
}

/// Where `ray` enters the block at `block`, by the slab method, or `None` if it
/// does not: the distance, 0 from inside.
fn slab(ray: &Ray, block: [i32; 3]) -> Option<f64> {
    let origin = ray.origin.to_array().map(f64::from);
    let direction = ray.direction.to_array().map(f64::from);
    let length = direction.iter().map(|d| d * d).sum::<f64>().sqrt();
    let (mut enter, mut exit) = (0.0f64, f64::INFINITY);
    for axis in 0..3 {
        let low = f64::from(block[axis]);
        let d = direction[axis] / length;
        if d == 0.0 {
            if origin[axis] < low || origin[axis] >= low + 1.0 {
                return None;
            }
            continue;
        }
        let (a, b) = ((low - origin[axis]) / d, (low + 1.0 - origin[axis]) / d);
        enter = enter.max(a.min(b));
        exit = exit.min(a.max(b));
    }
    (enter < exit).then_some(enter)
}

#[test]
fn random_rays_agree_with_a_search_of_every_block() {
    // Blocks from −HALF to HALF, around a corner of eight chunks.
    const HALF: i32 = 8;
    // Arbitrary and not zero, as xorshift needs.
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let (mut hits, mut misses) = (0, 0);
    // Sparse to dense, one world each.
    for one_in in [200, 40, 8, 3] {
        let (mut world, stone) = world();
        let mut blocks = Vec::new();
        let mut edits = Vec::new();
        for x in -HALF..HALF {
            for y in -HALF..HALF {
                for z in -HALF..HALF {
                    if random.next() >> 32 & 0xFFFF_FFFF < (1 << 32) / one_in {
                        blocks.push([x, y, z]);
                        edits.push((at(x, y, z), stone));
                    }
                }
            }
        }
        world.set_blocks(&edits).unwrap();

        for _ in 0..1000 {
            let side = HALF as f32 + 2.0;
            let origin = [0; 3].map(|_| random.between(-side, side));
            let mut direction = [0; 3].map(|_| random.between(-1.0, 1.0));
            // Some rays in a plane or along an axis.
            for component in &mut direction {
                if random.next() >> 61 == 0 {
                    *component = 0.0;
                }
            }
            let ray = ray(origin, direction, random.between(0.0, 24.0));
            if ray.direction == Vec3::ZERO {
                continue;
            }

            let nearest = blocks
                .iter()
                .filter_map(|&block| Some((slab(&ray, block)?, block)))
                .filter(|&(distance, _)| distance <= f64::from(ray.reach))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let found = cast(&world, &ray);
            match (nearest, found) {
                (None, None) => misses += 1,
                (Some((distance, [x, y, z])), Some(found)) => {
                    hits += 1;
                    assert_eq!(found.block, at(x, y, z), "{ray:?}");
                    assert!(
                        (f64::from(found.distance) - distance).abs() < 1e-4,
                        "{ray:?}"
                    );
                    check_before(&world, &ray, &found);
                }
                _ => panic!("{ray:?}: the search gives {nearest:?}, the walk {found:?}"),
            }
        }
    }
    // Both outcomes are well covered.
    assert!(hits > 500 && misses > 500, "{hits} hits, {misses} misses");
}

/// The block before a hit is air, and the face it shares with the block hit is
/// where the ray entered it.
fn check_before(world: &World, ray: &Ray, found: &RayHit) {
    let Some(before) = found.before else {
        assert_eq!(found.distance, 0.0, "{ray:?}");
        return;
    };
    assert_eq!(world.block(before), BlockId::AIR, "{ray:?}");
    let step = [
        found.block.x - before.x,
        found.block.y - before.y,
        found.block.z - before.z,
    ];
    assert_eq!(step.map(i32::abs).iter().sum::<i32>(), 1, "{ray:?}");
    let point = ray.origin + ray.direction.normalize() * found.distance;
    let low = [found.block.x, found.block.y, found.block.z];
    for axis in 0..3 {
        if step[axis] != 0 {
            // Entering along +axis meets the low plane, along −axis the high.
            let plane = low[axis] + i32::from(step[axis] < 0);
            assert!((point[axis] - plane as f32).abs() < 1e-3, "{ray:?}");
        }
    }
}
