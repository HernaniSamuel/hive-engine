//! Benchmark of every [`Mesher`] on six chunks (ADR 0015): run it with
//! `cargo bench -p hive-mesh`.
//!
//! One group, `mesh`, with one measurement per mesher and chunk, named
//! `mesh/<mesher>/<chunk>`. Adding a mesher is one more line in `meshers()`.
//! The chunks and the [`BlockTable`] are built once, outside the timing; one
//! [`ChunkMesh`] is reused per measurement, so what is timed is a mesher's
//! work and not the first growth of its output. Each chunk lives in a world
//! of its own, and only `buried` has neighbours.
//!
//! The chunks (for a mesher that culls hidden faces `buried` is the best case
//! and `checker` the worst):
//!
//! - `empty`: no block; the cost of scanning 32 768 air cells.
//! - `solid`: every block stone; culling leaves the six outer faces.
//! - `checker`: a 3D checkerboard, no block touches another by a face, so
//!   culling drops nothing.
//! - `terrain`: a heightmap from a fixed integer formula, about half full;
//!   the shape real chunks have, and the one the 1 ms target of M4a is for.
//! - `noise`: half the blocks at random, from a fixed-seed xorshift (no
//!   `rand`), so every run meshes the same chunk.
//! - `buried`: stone between six chunks of stone, all seven stored as one
//!   block, as the rock underground is; no face can show (target of M8b for
//!   culling: at most 1 µs).

// The criterion macros generate undocumented public items.
#![allow(missing_docs)]
// Clippy exempts `unwrap` only inside `#[test]` functions; a benchmark may
// stop at the first error, as a test does.
#![allow(clippy::unwrap_used)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use hive_mesh::{
    BinaryGreedyMesher, BlockTable, ChunkMesh, ChunkView, CullingMesher, Mesher, NaiveMesher,
};
use hive_world::{
    BlockId, BlockProperties, BlockTextures, CHUNK_SIZE, ChunkBlocks, ChunkPos, Face,
    RegistryBuilder, World, WorldPos,
};

/// Every mesher measured.
fn meshers() -> Vec<Box<dyn Mesher>> {
    vec![
        Box::new(NaiveMesher),
        Box::new(CullingMesher),
        Box::new(BinaryGreedyMesher),
    ]
}

/// The side of a chunk, an `i64` as a [`WorldPos`] coordinate is.
const SIDE: i64 = CHUNK_SIZE as i64;

/// Seed of the `noise` chunk. Any non-zero value works for xorshift; this one
/// is arbitrary and fixed, so every run and every machine meshes the same
/// chunk.
const NOISE_SEED: u64 = 0x2545_F491_4F6C_DD1D;

/// A world with one chunk at the origin, filled by `solid(x, y, z)` (local
/// coordinates), and the table of its registry.
fn world_with(mut solid: impl FnMut(i64, i64, i64) -> bool) -> (World, BlockTable) {
    let mut builder = RegistryBuilder::new();
    // Six different textures, so the table lookup per face reads real layers.
    let [pos_x, neg_x, pos_y, neg_y, pos_z, neg_z] = ["px", "nx", "py", "ny", "pz", "nz"]
        .map(|face| builder.register_texture(&format!("bench:{face}")).unwrap());
    let stone: BlockId = builder
        .register(
            "bench:stone",
            BlockProperties {
                color: [0.5, 0.5, 0.5],
                opaque: true,
                textures: Some(BlockTextures {
                    pos_x,
                    neg_x,
                    pos_y,
                    neg_y,
                    pos_z,
                    neg_z,
                }),
            },
        )
        .unwrap();
    let mut world = World::new(builder.build());
    let mut edits = Vec::new();
    for y in 0..SIDE {
        for z in 0..SIDE {
            for x in 0..SIDE {
                if solid(x, y, z) {
                    edits.push((WorldPos::new(x, y, z), stone));
                }
            }
        }
    }
    if edits.is_empty() {
        // A world makes a chunk only for a non-air write: write a block and
        // then air over it, as the tests do, to get an empty chunk.
        world.set_block(WorldPos::new(0, 0, 0), stone).unwrap();
        world
            .set_block(WorldPos::new(0, 0, 0), BlockId::AIR)
            .unwrap();
    } else {
        world.set_blocks(&edits).unwrap();
    }
    let table = BlockTable::new(world.registry());
    (world, table)
}

/// A world of seven chunks of stone, each stored as one block: the one at the
/// origin and its six neighbours.
fn buried() -> (World, BlockTable) {
    // For its registry and table; the chunk of air it holds is replaced.
    let (mut world, table) = world_with(|_, _, _| false);
    let mut stone = ChunkBlocks::new();
    stone.fill(world.registry().id("bench:stone").unwrap());
    let neighbours = Face::ALL.map(Face::normal);
    for [x, y, z] in std::iter::once([0; 3]).chain(neighbours) {
        let pos = ChunkPos::new(x.into(), y.into(), z.into()).unwrap();
        world.replace_chunk(pos, &stone).unwrap();
        assert!(world.chunk(pos).unwrap().uniform().is_some());
    }
    (world, table)
}

/// The six chunks, by name (see the module docs).
fn chunks() -> Vec<(&'static str, World, BlockTable)> {
    let mut state = NOISE_SEED;
    let mut xorshift = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let cases: Vec<(&'static str, (World, BlockTable))> = vec![
        ("empty", world_with(|_, _, _| false)),
        ("solid", world_with(|_, _, _| true)),
        ("checker", world_with(|x, y, z| (x + y + z) % 2 == 0)),
        (
            "terrain",
            // Column heights from 9 to 23 (mean 16, half of 32), varying from
            // one column to the next so there are steps for culling to find.
            world_with(|x, y, z| y < 16 + (x * 3) % 8 - (z * 5) % 8),
        ),
        // The top bit of the 64-bit state is the best mixed.
        ("noise", world_with(|_, _, _| xorshift() >> 63 == 1)),
        ("buried", buried()),
    ];
    cases
        .into_iter()
        .map(|(name, (world, table))| (name, world, table))
        .collect()
}

fn bench_meshers(c: &mut Criterion) {
    let chunks = chunks();
    let mut group = c.benchmark_group("mesh");
    for mesher in meshers() {
        for (name, world, table) in &chunks {
            let view = ChunkView::new(world, table, ChunkPos::new(0, 0, 0).unwrap())
                .expect("the chunk exists");
            let mut out = ChunkMesh::new();
            group.bench_function(format!("{}/{name}", mesher.name()), |b| {
                b.iter(|| {
                    mesher.mesh(black_box(&view), black_box(&mut out));
                });
            });
        }
    }
    group.finish();
}

criterion_group!(benches, bench_meshers);
criterion_main!(benches);
