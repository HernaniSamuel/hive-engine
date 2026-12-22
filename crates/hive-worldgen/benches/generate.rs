//! Benchmark of [`Generator::generate`] on three chunks (ADR 0015): run it
//! with `cargo bench -p hive-worldgen`.
//!
//! One group, `generate`, with the sandbox's default terrain:
//!
//! - `generate/surface`: a chunk the surface crosses, which computes the noise
//!   of its 1024 columns. M6 asks for at most 250 µs.
//! - `generate/sky`: a chunk above every possible height, left as air.
//! - `generate/deep`: a chunk below every possible soil, filled with rock.
//!
//! The generator is built once and one [`ChunkBlocks`] reused, so what is
//! timed is one call, clearing included.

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
fn generator() -> Generator {
    let mut builder = RegistryBuilder::new();
    let [surface, soil, rock] = ["bench:grass", "bench:dirt", "bench:stone"].map(|name| {
        let properties = BlockProperties {
            color: [0.5; 3],
            opaque: true,
            textures: None,
        };
        builder.register(name, properties).unwrap()
    });
    Generator::new(&WorldGenDef {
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
    })
}

fn bench_generate(c: &mut Criterion) {
    let generator = generator();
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
            b.iter(|| generator.generate(black_box(pos), black_box(&mut blocks)));
        });
    }
    group.finish();
}

criterion_group!(benches, bench_generate);
criterion_main!(benches);
