//! Benchmark of [`World::fill`] (ADR 0045): run it with
//! `cargo bench -p hive-world`.
//!
//! Both cases write air over rolling ground that passes through the middle of
//! the ball, rock below and air above: `fill/ball_100` over any block, and
//! `fill/ball_128_over`, the largest radius a game may ask for, over all blocks
//! but air, so that each is looked up. M18 asks for at most 5 and 10 ms. Only
//! the order is timed: each iteration has a new world, and the chunks are
//! listed once.

// The criterion macros generate undocumented public items.
#![allow(missing_docs)]
// Clippy exempts `unwrap` only inside `#[test]` functions; a benchmark may
// stop at the first error, as a test does.
#![allow(clippy::unwrap_used)]

use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use hive_world::{
    BlockId, BlockProperties, BlockRegistry, ChunkBlocks, ChunkPos, Fill, LocalPos, Over,
    RegistryBuilder, Shape, World, WorldPos,
};

/// The middle of the balls, off the corners of the chunks, at the mean height
/// of the ground.
const CENTER: WorldPos = WorldPos::new(5, 0, 11);

/// The height of the ground: hills some 36 blocks from foot to top.
fn height(x: i64, z: i64) -> i64 {
    (10.0 * (x as f64 / 37.0).sin() + 8.0 * (z as f64 / 23.0).cos()).floor() as i64
}

/// The chunks of rock that a ball of `radius` reaches, and around: the air
/// above them has no chunk.
fn ground(radius: u32, stone: BlockId) -> Vec<(ChunkPos, ChunkBlocks)> {
    let reach = i64::from(radius) / 32 + 1;
    let mut chunks = Vec::new();
    for x in -reach..=reach {
        for y in -reach..=reach {
            for z in -reach..=reach {
                let pos = ChunkPos::new(x, y, z).unwrap();
                let mut blocks = ChunkBlocks::new();
                for lx in 0..32 {
                    for lz in 0..32 {
                        let at = pos.block(LocalPos::new(lx, 0, lz).unwrap());
                        let above = (height(at.x, at.z) - at.y).clamp(0, 32) as u8;
                        for ly in 0..above {
                            blocks.set(LocalPos::new(lx, ly, lz).unwrap(), stone);
                        }
                    }
                }
                blocks.compact();
                chunks.push((pos, blocks));
            }
        }
    }
    chunks
}

fn world(registry: &BlockRegistry, ground: &[(ChunkPos, ChunkBlocks)]) -> World {
    let mut world = World::new(registry.clone());
    for (pos, blocks) in ground {
        world.replace_chunk(*pos, blocks).unwrap();
    }
    world
}

fn bench_fill(c: &mut Criterion) {
    let mut builder = RegistryBuilder::new();
    let properties = BlockProperties {
        color: [0.5; 3],
        opaque: true,
        textures: None,
    };
    let stone = builder.register("bench:stone", properties).unwrap();
    let registry = builder.build();

    let mut group = c.benchmark_group("fill");
    for (name, radius, over) in [
        ("ball_100", 100, Over::Any),
        // Air is id 0.
        ("ball_128_over", 128, Over::Except(vec![true])),
    ] {
        let fill = Fill {
            shape: Shape::Ball {
                center: CENTER,
                radius,
            },
            block: BlockId::AIR,
            over,
        };
        let chunks = fill.chunks();
        let ground = ground(radius, stone);
        group.bench_function(name, |b| {
            // The world is dropped outside the time.
            b.iter_batched_ref(
                || world(&registry, &ground),
                |world| world.fill(black_box(&fill), &chunks).unwrap(),
                BatchSize::PerIteration,
            );
        });
    }
    group.finish();
}

criterion_group!(benches, bench_fill);
criterion_main!(benches);
