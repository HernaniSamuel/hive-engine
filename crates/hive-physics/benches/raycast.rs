//! Benchmark of [`raycast`] (ADR 0015): run it with
//! `cargo bench -p hive-physics`.
//!
//! `raycast/miss` is a ray with a reach of 8 that hits nothing, the longest
//! walk a player's ray makes: along a diagonal, the most blocks per unit of
//! length, from near a corner of its chunk, so that it enters three more. Each
//! of those chunks exists, so each is found and read. M8 asks for under 5 µs.

// The criterion macros generate undocumented public items.
#![allow(missing_docs)]
// Clippy exempts `unwrap` only inside `#[test]` functions; a benchmark may
// stop at the first error, as a test does.
#![allow(clippy::unwrap_used)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use glam::Vec3;
use hive_physics::{Ray, raycast};
use hive_world::{BlockProperties, RegistryBuilder, World, WorldPos};

/// Eight chunks around the block `(32, 32, 32)`, each with one block in a far
/// corner, off the ray.
fn world() -> World {
    let mut builder = RegistryBuilder::new();
    let properties = BlockProperties {
        color: [0.5; 3],
        opaque: true,
        textures: None,
    };
    let stone = builder.register("bench:stone", properties).unwrap();
    let mut world = World::new(builder.build());
    for x in [0, 63] {
        for y in [0, 63] {
            for z in [0, 63] {
                world.set_block(WorldPos::new(x, y, z), stone).unwrap();
            }
        }
    }
    world
}

fn bench_raycast(c: &mut Criterion) {
    let world = world();
    // Off the middle of the block, so no two planes are crossed at once.
    let ray = Ray {
        origin: Vec3::new(30.1, 30.4, 30.7),
        direction: Vec3::ONE,
        reach: 8.0,
    };
    assert!(raycast(&world, |_| true, &ray).is_none());
    let mut group = c.benchmark_group("raycast");
    group.bench_function("miss", |b| {
        b.iter(|| raycast(black_box(&world), |_| true, black_box(&ray)));
    });
    group.finish();
}

criterion_group!(benches, bench_raycast);
criterion_main!(benches);
