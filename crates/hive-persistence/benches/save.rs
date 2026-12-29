//! Benchmarks of the save format, on chunks of its own, since this crate does
//! not see `hive-worldgen`: `cargo bench -p hive-persistence`.
//!
//! - `encode/surface`, `decode/surface`: one chunk of a heightmap, stone under
//!   dirt under grass (targets: 40 µs and 60 µs).
//! - `encode/random`, `decode/random`: blocks of four kinds at random, the worst
//!   case for runs.
//! - `save/100_chunks`: 100 edited chunks encoded and their files listed
//!   (target: 5 ms).
//! - `open/10000_chunks`: the files of 10 000 edited chunks opened (target:
//!   500 ms).

// The criterion macros generate undocumented public items.
#![allow(missing_docs)]
// Clippy exempts `unwrap` only inside `#[test]` functions; a benchmark may
// stop at the first error, as a test does.
#![allow(clippy::unwrap_used)]

use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use hive_persistence::{Save, TerrainId};
use hive_world::{
    BlockProperties, BlockRegistry, Chunk, ChunkBlocks, ChunkPos, LocalPos, RegistryBuilder, World,
};

/// Seed of the random chunk. Any non-zero value works for xorshift.
const NOISE_SEED: u64 = 0x2545_F491_4F6C_DD1D;

fn registry() -> BlockRegistry {
    let mut builder = RegistryBuilder::new();
    for name in ["bench:stone", "bench:dirt", "bench:grass"] {
        let properties = BlockProperties {
            color: [0.5; 3],
            opaque: true,
            textures: None,
        };
        builder.register(name, properties).unwrap();
    }
    builder.build()
}

/// The chunk of `registry` filled by `block(x, y, z)`, a place in the list of
/// block names, 0 being air.
fn chunk(registry: &BlockRegistry, mut block: impl FnMut(u8, u8, u8) -> usize) -> Chunk {
    let ids: Vec<_> = registry.ids().collect();
    let mut blocks = ChunkBlocks::new();
    for y in 0..32 {
        for z in 0..32 {
            for x in 0..32 {
                blocks.set(LocalPos::new(x, y, z).unwrap(), ids[block(x, y, z)]);
            }
        }
    }
    let mut world = World::new(registry.clone());
    let at = ChunkPos::new(0, 0, 0).unwrap();
    world.replace_chunk(at, &blocks).unwrap();
    world.chunk(at).unwrap().clone()
}

/// A hilly surface: the height is the sum of two triangle waves, then three
/// blocks of dirt and one of grass, so the runs are about as many as in the
/// sandbox's terrain (ADR 0030 measured 1.4 KB a chunk there).
fn surface(registry: &BlockRegistry) -> Chunk {
    let wave = |v: u8, period: u8, height: u8| {
        let t = v % period;
        t.min(period - t) * height / (period / 2)
    };
    chunk(registry, |x, y, z| {
        let top = 12 + wave(x, 62, 6) + wave(z, 46, 4);
        match top.checked_sub(y) {
            None => 0,
            Some(0) => 3,
            Some(1..=3) => 2,
            Some(_) => 1,
        }
    })
}

/// Blocks of four kinds drawn by xorshift.
fn random(registry: &BlockRegistry) -> Chunk {
    let mut state = NOISE_SEED;
    chunk(registry, |_, _, _| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % 4) as usize
    })
}

/// The `n`th chunk position of a flat grid 100 chunks wide, so that 10 000
/// chunks cover 49 regions.
fn position(n: usize) -> ChunkPos {
    ChunkPos::new((n % 100) as i64, 0, (n / 100) as i64).unwrap()
}

fn save_of(count: usize, chunk: &Chunk, registry: &BlockRegistry) -> Save {
    let mut save = Save::new();
    for n in 0..count {
        save.set_chunk(
            TerrainId::WRITTEN,
            position(n),
            Some(chunk.content()),
            registry,
        );
    }
    save
}

fn one_chunk(c: &mut Criterion) {
    let registry = registry();
    for (name, chunk) in [
        ("surface", surface(&registry)),
        ("random", random(&registry)),
    ] {
        let mut save = save_of(1, &chunk, &registry);
        c.bench_function(&format!("encode/{name}"), |b| {
            b.iter(|| {
                save.set_chunk(
                    TerrainId::WRITTEN,
                    position(0),
                    Some(black_box(&chunk).content()),
                    &registry,
                );
            });
        });
        let encoded = save.chunk(TerrainId::WRITTEN, position(0)).unwrap();
        c.bench_function(&format!("decode/{name}"), |b| {
            b.iter(|| black_box(&encoded).decode(&registry));
        });
    }
}

fn many_chunks(c: &mut Criterion) {
    let registry = registry();
    let chunk = surface(&registry);
    c.bench_function("save/100_chunks", |b| {
        b.iter_batched(
            Save::new,
            |mut save| {
                for n in 0..100 {
                    save.set_chunk(
                        TerrainId::WRITTEN,
                        position(n),
                        Some(chunk.content()),
                        &registry,
                    );
                }
                let files = save.take_changes();
                (save, files)
            },
            BatchSize::SmallInput,
        );
    });

    let files: Vec<(String, Vec<u8>)> = save_of(10_000, &chunk, &registry)
        .take_changes()
        .into_iter()
        .map(|file| (file.name, file.parts.concat()))
        .collect();
    let mut group = c.benchmark_group("open");
    group.sample_size(20);
    group.bench_function("10000_chunks", |b| {
        b.iter_batched(
            || files.clone(),
            |files| Save::open(files).unwrap(),
            BatchSize::LargeInput,
        );
    });
    group.finish();
}

criterion_group!(benches, one_chunk, many_chunks);
criterion_main!(benches);
