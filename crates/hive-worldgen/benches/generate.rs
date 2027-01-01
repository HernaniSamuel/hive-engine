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
//! - `load/biomes`: the same chunks of a world of the four biomes of the plan
//!   of M20, which must take at most the time `load/hills` had before the
//!   kept columns. Its values do not follow the sandbox's tuning, so that its
//!   numbers stay comparable.
//! - `load/trees-none` and `load/trees` (M21): the same chunks of a world of
//!   five biomes, those and a forest, without trees and with the oaks, pines
//!   and cacti of the plan of M21. `load/trees` takes at most 1.25 times
//!   `load/trees-none`.
//! - `load/trees-many`: 30 kinds of tree, all dense in the forest, for the
//!   cost of many candidates; it has no target.
//! - `load/sea-none` and `load/sea-inland` (M22a): the chunks around chunk
//!   (-60, 4, 0), inland, of the world of five biomes without trees, without
//!   and with the sandbox's sea. `load/sea-inland` takes at most 1.3 times
//!   `load/sea-none`.
//! - `load/sea-none-coast` and `load/sea-coast`: the same around chunk
//!   (20, 4, 0), on a coast. `load/sea-coast` takes at most 1.2 times
//!   `load/sea-none-coast`.

// The criterion macros generate undocumented public items.
#![allow(missing_docs)]
// Clippy exempts `unwrap` only inside `#[test]` functions; a benchmark may
// stop at the first error, as a test does.
#![allow(clippy::unwrap_used)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use hive_world::{BlockId, BlockProperties, ChunkBlocks, ChunkPos, RegistryBuilder};
use hive_worldgen::{
    Biome, BiomeLayout, Biomes, Crown, CrownShape, Generator, HighGround, Land, Sea, TerrainDef,
    Tree, Trees, WorldGenDef,
};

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
        land: Land::Hills(TerrainDef {
            base_height: 64.0,
            amplitude: 56.0,
            wavelength: 160.0,
            octaves: 5,
            roughness: 0.5,
            soil_depth: 3,
            surface,
            soil,
            rock,
        }),
    }
}

/// The plan of M20's table of biomes, seed 7, zones of 1024 blocks, blend
/// 0.12.
fn biomes_definition() -> WorldGenDef {
    let mut builder = RegistryBuilder::new();
    let [grass, dirt, stone, sand, sandstone, snow, frost] = [
        "bench:grass",
        "bench:dirt",
        "bench:stone",
        "bench:sand",
        "bench:sandstone",
        "bench:snow",
        "bench:frost",
    ]
    .map(|name| {
        let properties = BlockProperties {
            color: [0.5; 3],
            opaque: true,
            textures: None,
        };
        builder.register(name, properties).unwrap()
    });
    let biome = |name: &str,
                 [temperature, humidity]: [f32; 2],
                 (base_height, amplitude, wavelength): (f32, f32, f32),
                 (octaves, roughness): (u8, f32),
                 [surface, soil]: [BlockId; 2]| Biome {
        name: name.to_owned(),
        temperature,
        humidity,
        land: TerrainDef {
            base_height,
            amplitude,
            wavelength,
            octaves,
            roughness,
            soil_depth: 3,
            surface,
            soil,
            rock: stone,
        },
        high: None,
    };
    let mut mountains = biome(
        "bench:mountains",
        [0.35, 0.35],
        (150.0, 130.0, 420.0),
        (6, 0.5),
        [stone, stone],
    );
    mountains.high = Some(HighGround {
        from: 170.0,
        surface: snow,
        soil: snow,
    });
    let biomes = vec![
        biome(
            "bench:plains",
            [0.55, 0.60],
            (68.0, 10.0, 220.0),
            (4, 0.45),
            [grass, dirt],
        ),
        biome(
            "bench:desert",
            [0.85, 0.20],
            (72.0, 16.0, 140.0),
            (3, 0.4),
            [sand, sandstone],
        ),
        mountains,
        biome(
            "bench:tundra",
            [0.12, 0.60],
            (70.0, 14.0, 260.0),
            (4, 0.45),
            [frost, dirt],
        ),
    ];
    WorldGenDef {
        seed: 7,
        land: Land::Biomes {
            layout: BiomeLayout {
                size: 1024.0,
                blend: 0.12,
                trees: 0.0,
                sea: None,
            },
            biomes: Biomes::new(biomes),
            trees: Trees::default(),
        },
    }
}

/// The blocks of the trees, wood, leaves, needles and cactus, and the sea's
/// water, after the seven of [`biomes_definition`].
fn tree_blocks() -> [BlockId; 12] {
    let mut builder = RegistryBuilder::new();
    [
        "bench:grass",
        "bench:dirt",
        "bench:stone",
        "bench:sand",
        "bench:sandstone",
        "bench:snow",
        "bench:frost",
        "bench:wood",
        "bench:leaves",
        "bench:needles",
        "bench:cactus",
        "bench:water",
    ]
    .map(|name| {
        let properties = BlockProperties {
            color: [0.5; 3],
            opaque: true,
            textures: None,
        };
        builder.register(name, properties).unwrap()
    })
}

/// The biomes of [`biomes_definition`] and the forest of the plan of M21, with
/// the trees given.
fn with_trees(trees: Vec<Tree>) -> WorldGenDef {
    let WorldGenDef { seed, land } = biomes_definition();
    let Land::Biomes { biomes, .. } = land else {
        unreachable!("biomes");
    };
    let [grass, dirt, stone, ..] = tree_blocks();
    let mut list = biomes.as_slice().to_vec();
    list.push(Biome {
        name: "bench:forest".to_owned(),
        temperature: 0.50,
        humidity: 0.82,
        land: TerrainDef {
            base_height: 74.0,
            amplitude: 18.0,
            wavelength: 200.0,
            octaves: 4,
            roughness: 0.45,
            soil_depth: 3,
            surface: grass,
            soil: dirt,
            rock: stone,
        },
        high: None,
    });
    let biomes = Biomes::new(list);
    let trees = Trees::new(trees, &biomes);
    WorldGenDef {
        seed,
        land: Land::Biomes {
            layout: BiomeLayout {
                size: 1024.0,
                blend: 0.12,
                trees: 1.0,
                sea: None,
            },
            biomes,
            trees,
        },
    }
}

fn tree(
    name: &str,
    trunk: BlockId,
    height: [u8; 2],
    crown: Option<Crown>,
    spacing: u8,
    on: Vec<BlockId>,
    grows: &[(&str, f32)],
) -> Tree {
    Tree {
        name: name.to_owned(),
        trunk,
        height,
        crown,
        spacing,
        on,
        grows: grows
            .iter()
            .map(|&(biome, density)| (biome.to_owned(), density))
            .collect(),
    }
}

/// The trees of the plan of M21's table.
fn trees() -> Vec<Tree> {
    let [
        grass,
        _,
        stone,
        sand,
        _,
        _,
        frost,
        wood,
        leaves,
        needles,
        cactus,
        _,
    ] = tree_blocks();
    let ball = |leaves| {
        Some(Crown {
            leaves,
            shape: CrownShape::Ball { radius: 3 },
        })
    };
    vec![
        tree(
            "bench:oak",
            wood,
            [7, 10],
            ball(leaves),
            5,
            vec![grass],
            &[("bench:forest", 40.0), ("bench:plains", 1.5)],
        ),
        tree(
            "bench:pine",
            wood,
            [10, 15],
            Some(Crown {
                leaves: needles,
                shape: CrownShape::Cone {
                    radius: 3,
                    height: 8,
                },
            }),
            4,
            vec![grass, frost, stone],
            &[
                ("bench:tundra", 5.0),
                ("bench:mountains", 4.0),
                ("bench:forest", 4.0),
            ],
        ),
        tree(
            "bench:cactus",
            cactus,
            [2, 4],
            None,
            6,
            vec![sand],
            &[("bench:desert", 2.0)],
        ),
    ]
}

/// 30 kinds in the forest, each of density 40, with spacings of 4 to 8 in turn.
fn many_trees() -> Vec<Tree> {
    let [grass, .., wood, leaves, _, _, _] = tree_blocks();
    (0..30_u8)
        .map(|i| {
            tree(
                &format!("bench:tree{i}"),
                wood,
                [7, 10],
                Some(Crown {
                    leaves,
                    shape: CrownShape::Ball { radius: 3 },
                }),
                4 + i % 5,
                vec![grass],
                &[("bench:forest", 40.0)],
            )
        })
        .collect()
}

/// The world of `load/trees-none` with the sandbox's sea (the plan of M22a):
/// level 62, a share of 0.4, 3000 blocks in size, a coast of 160, 30 deep,
/// with 2 blocks of beach, and sand on the bed and the beach.
fn sea_definition() -> WorldGenDef {
    let mut def = with_trees(Vec::new());
    let [_, _, _, sand, .., water] = tree_blocks();
    let Land::Biomes { layout, .. } = &mut def.land else {
        unreachable!("biomes");
    };
    layout.sea = Some(Sea {
        level: 62.0,
        share: 0.4,
        size: 3000.0,
        coast: 160.0,
        depth: 30.0,
        beach_height: 2,
        water,
        floor: sand,
        beach: sand,
    });
    def
}

/// How many of the chunk columns of the view around `centre` hold water at
/// their middle, out of a hundred.
fn wet_percent(def: &WorldGenDef, [cx, _, cz]: [i64; 3]) -> usize {
    let generator = Generator::new(def);
    let (mut wet, mut all) = (0, 0);
    for x in -LOAD_RADIUS..=LOAD_RADIUS {
        for z in -LOAD_RADIUS..=LOAD_RADIUS {
            if x * x + z * z <= LOAD_RADIUS * LOAD_RADIUS {
                let ground = generator
                    .ground((cx + x) * 32 + 16, (cz + z) * 32 + 16)
                    .unwrap();
                wet += usize::from(ground.water.is_some());
                all += 1;
            }
        }
    }
    wet * 100 / all
}

/// The chunks within [`LOAD_RADIUS`] of `centre`, nearest first; ties by
/// offset, x then y then z, as streaming orders them.
fn load_positions(centre: [i64; 3]) -> Vec<ChunkPos> {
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
    let [cx, cy, cz] = centre;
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
/// The centres of the loads of the sea: far from it, and on a coast of the
/// sandbox's default seed (the plan of M22a).
const INLAND_CENTRE: [i64; 3] = [-60, 4, 0];
const COAST_CENTRE: [i64; 3] = [20, 4, 0];

fn bench_generate(c: &mut Criterion) {
    let generator = Generator::new(&definition());
    let mut blocks = ChunkBlocks::new();
    let mut group = c.benchmark_group("generate");
    // Chunk y 1 holds blocks 32..64; heights run from 8 to 120.
    for (name, y) in [("surface", 1), ("sky", 4), ("deep", -1)] {
        let pos = ChunkPos::new(0, y, 0).unwrap();
        // A chunk that stopped being what its name says would time the
        // wrong path.
        generator.generate(pos, &mut blocks).unwrap();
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
                generator
                    .generate(black_box(pos), black_box(&mut blocks))
                    .unwrap();
            });
        });
    }
    group.finish();
}

fn bench_load(c: &mut Criterion) {
    // As above, a load of the sea that stopped being what its name says would
    // time the wrong thing.
    let sea = sea_definition();
    let (inland, coast) = (
        wet_percent(&sea, INLAND_CENTRE),
        wet_percent(&sea, COAST_CENTRE),
    );
    assert!(inland < 10, "inland: {inland} %");
    assert!((20..80).contains(&coast), "coast: {coast} %");
    let mut blocks = ChunkBlocks::new();
    let mut group = c.benchmark_group("load");
    // One pass takes a good part of a second: criterion's fewest samples.
    group.sample_size(10);
    for (name, def, centre) in [
        ("hills", definition(), LOAD_CENTRE),
        ("biomes", biomes_definition(), LOAD_CENTRE),
        ("trees-none", with_trees(Vec::new()), LOAD_CENTRE),
        ("trees", with_trees(trees()), LOAD_CENTRE),
        ("trees-many", with_trees(many_trees()), LOAD_CENTRE),
        ("sea-none", with_trees(Vec::new()), INLAND_CENTRE),
        ("sea-inland", sea.clone(), INLAND_CENTRE),
        ("sea-none-coast", with_trees(Vec::new()), COAST_CENTRE),
        ("sea-coast", sea, COAST_CENTRE),
    ] {
        let positions = load_positions(centre);
        assert_eq!(positions.len(), 9171);
        group.bench_function(name, |b| {
            b.iter(|| {
                let generator = Generator::new(black_box(&def));
                for &pos in &positions {
                    generator.generate(pos, black_box(&mut blocks)).unwrap();
                }
            });
        });
    }
    group.finish();
}

criterion_group!(benches, bench_generate, bench_load);
criterion_main!(benches);
