//! Benchmarks of [`move_box`] (ADR 0015): run them with
//! `cargo bench -p hive-physics`.
//!
//! The box is a player's, 0.6 × 1.8 × 0.6. `move_box/walk` is one move across
//! the corner of eight chunks, each of which exists, stopped by the floor and
//! by a wall and sliding along it. `move_box/fall` is 2 blocks of free fall.
//! M9 asks for under 5 µs each.

// The criterion macros generate undocumented public items.
#![allow(missing_docs)]
// Clippy exempts `unwrap` only inside `#[test]` functions; a benchmark may
// stop at the first error, as a test does.
#![allow(clippy::unwrap_used)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use glam::Vec3;
use hive_physics::{BoxMove, MoveStart, move_box};
use hive_world::{BlockProperties, RegistryBuilder, World, WorldPos};

/// A floor with its top at 31 and a wall at x = 33, around the block
/// `(32, 32, 32)`, and one block in a far corner of each of the eight chunks
/// that meet there, so that each is found and read.
fn world() -> World {
    let mut builder = RegistryBuilder::new();
    let properties = BlockProperties {
        color: [0.5; 3],
        opaque: true,
        textures: None,
    };
    let stone = builder.register("bench:stone", properties).unwrap();
    let mut world = World::new(builder.build());
    let mut blocks = Vec::new();
    for x in [0, 63] {
        for y in [0, 63] {
            for z in [0, 63] {
                blocks.push(WorldPos::new(x, y, z));
            }
        }
    }
    for z in 30..35 {
        for x in 30..35 {
            blocks.push(WorldPos::new(x, 30, z));
        }
        for y in 31..34 {
            blocks.push(WorldPos::new(33, y, z));
        }
    }
    for block in blocks {
        world.set_block(block, stone).unwrap();
    }
    world
}

fn bench_move_box(c: &mut Criterion) {
    let world = world();
    let size = Vec3::new(0.6, 1.8, 0.6);
    let walk = BoxMove {
        position: Vec3::new(31.9, 31.0, 31.9),
        size,
        motion: Vec3::new(1.0, -0.02, 0.15),
    };
    let fall = BoxMove {
        position: Vec3::new(31.9, 40.0, 31.9),
        size,
        motion: Vec3::new(0.0, -2.0, 0.0),
    };
    let mut contacts = Vec::with_capacity(64);
    let walked = move_box(&world, |_| true, &walk, &mut contacts);
    assert_eq!(walked.start, MoveStart::Free);
    assert!(walked.stopped_x && walked.stopped_y && !walked.stopped_z && walked.on_ground);
    let fallen = move_box(&world, |_| true, &fall, &mut contacts);
    assert_eq!(fallen.start, MoveStart::Free);
    assert!(!fallen.stopped_y);

    let mut group = c.benchmark_group("move_box");
    for (name, request) in [("walk", walk), ("fall", fall)] {
        group.bench_function(name, |b| {
            b.iter(|| {
                contacts.clear();
                move_box(
                    black_box(&world),
                    |_| true,
                    black_box(&request),
                    &mut contacts,
                )
            });
        });
    }
    group.finish();
}

criterion_group!(benches, bench_move_box);
criterion_main!(benches);
