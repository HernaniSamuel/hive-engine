//! Benchmark of [`Generator::generate`] on three chunks (ADR 0015): run it
//! with `cargo bench -p hive-worldgen`.
//!
//! Two groups, with the sandbox's default terrain. `generate`:
//!
//! - `generate/surface`: a chunk the surface crosses, which computes the noise
//!   of its 1024 columns: what the generator kept of them is thrown away
//!   before each call. M6 asks for at most 250 µs.
//! - `generate/sky`: a chunk above every possible height, left as air.
//! - `generate/deep`: a chunk below every possible soil, filled with rock.
//!
//! The generator is built once and one [`ChunkBlocks`] reused, so what is
//! timed is one call, clearing included.
//!
//! Group `load` is what a game pays to fill its view on one thread (M20):
//!
//! - `load/hills`: a new generator, so that nothing is kept from the last
//!   time, generates the 9171 chunks within 13 chunks of chunk (0, 4, 0),
//!   where the camera starts, nearest first, as streaming asks for them.

// The criterion macros generate undocumented public items.
#![allow(missing_docs)]
// Clippy exempts `unwrap` only inside `#[test]` functions; a benchmark may
// stop at the first error, as a test does.
#![allow(clippy::unwrap_used)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use hive_world::{BlockId, BlockProperties, ChunkBlocks, ChunkPos, RegistryBuilder};
use hive_worldgen::{Generator, TerrainDef, WorldGenDef};

/// The sandbox's default settings (the plan of M6).
fn definition() -> WorldGenDef {
    let mut builder = RegistryBuilder::new();
    let [surface, soil, rock] = ["bench:grass", "bench:dirt", "bench:stone"].map(|name| {
        let properties = BlockProperties {
            color: [0.5; 3],
            opaque: true,
            textures: None,
        };
        builder.register(name, properties).unwrap()
    });
    WorldGenDef {
        seed: 7,
        terrain: TerrainDef {
            base_height: 64.0,
            amplitude: 56.0,
            wavelength: 160.0,
            octaves: 5,
            roughness: 0.5,
            soil_depth: 3,
            surface,
            soil,
            rock,
        },
    }
}

/// The chunks within [`LOAD_RADIUS`] of [`LOAD_CENTRE`], nearest first; ties
/// by offset, x then y then z, as streaming orders them.
fn load_positions() -> Vec<ChunkPos> {
    let reach = -LOAD_RADIUS..=LOAD_RADIUS;
    let mut offsets: Vec<[i64; 3]> = reach
        .clone()
        .flat_map(|x| {
            reach
                .clone()
                .flat_map(move |y| (-LOAD_RADIUS..=LOAD_RADIUS).map(move |z| [x, y, z]))
        })
        .filter(|[x, y, z]| x * x + y * y + z * z <= LOAD_RADIUS * LOAD_RADIUS)
        .collect();
    offsets.sort_unstable_by_key(|&[x, y, z]| (x * x + y * y + z * z, [x, y, z]));
    let [cx, cy, cz] = LOAD_CENTRE;
    offsets
        .into_iter()
        .map(|[x, y, z]| ChunkPos::new(cx + x, cy + y, cz + z).unwrap())
        .collect()
}

/// In chunks: the view distance 12 of the sandbox and the chunk around it
/// that streaming also loads (ADR 0025).
const LOAD_RADIUS: i64 = 13;
/// The chunk the sandbox's camera starts in, by height.
const LOAD_CENTRE: [i64; 3] = [0, 4, 0];

fn bench_generate(c: &mut Criterion) {
    let generator = Generator::new(&definition());
    let mut blocks = ChunkBlocks::new();
    let mut group = c.benchmark_group("generate");
    // Chunk y 1 holds blocks 32..64; heights run from 8 to 120.
    for (name, y) in [("surface", 1), ("sky", 4), ("deep", -1)] {
        let pos = ChunkPos::new(0, y, 0).unwrap();
        // A chunk that stopped being what its name says would time the
        // wrong path.
        generator.generate(pos, &mut blocks);
        let air = blocks
            .blocks()
            .filter(|&(_, id)| id == BlockId::AIR)
            .count();
        match name {
            "surface" => assert!(air > 0 && air < 32 * 32 * 32, "air: {air}"),
            "sky" => assert_eq!(air, 32 * 32 * 32),
            _ => assert_eq!(air, 0),
        }
        group.bench_function(name, |b| {
            // Not the other two, which make no column.
            let forget = name == "surface";
            b.iter(|| {
                if forget {
                    generator.forget_columns();
                }
                generator.generate(black_box(pos), black_box(&mut blocks));
            });
        });
    }
    group.finish();
}

fn bench_load(c: &mut Criterion) {
    let def = definition();
    let positions = load_positions();
    assert_eq!(positions.len(), 9171);
    let mut blocks = ChunkBlocks::new();
    let mut group = c.benchmark_group("load");
    // One pass takes a good part of a second: criterion's fewest samples.
    group.sample_size(10);
    group.bench_function("hills", |b| {
        b.iter(|| {
            let generator = Generator::new(black_box(&def));
            for &pos in &positions {
                generator.generate(pos, black_box(&mut blocks));
            }
        });
    });
    group.finish();
}

criterion_group!(benches, bench_generate, bench_load);
criterion_main!(benches);
