use std::collections::{BTreeMap, BTreeSet};

use hive_world::{BlockProperties, CHUNK_SIZE, ChunkBlocks, ChunkPos, RegistryBuilder, WorldPos};

use super::*;
use crate::biomes::{Biome, BiomeField, BiomeLayout, Biomes};
use crate::generator::{Generator, Land, WorldGenDef};
use crate::land::Ground;
use crate::terrain::TerrainDef;
use crate::trees::{Crown, CrownShape, Tree, Trees};

const SEED: u64 = 7;

#[derive(Clone, Copy)]
struct Ids {
    grass: BlockId,
    dirt: BlockId,
    stone: BlockId,
    sand: BlockId,
    water: BlockId,
    floor: BlockId,
    beach: BlockId,
    wood: BlockId,
    leaves: BlockId,
}

fn ids() -> Ids {
    let mut registry = RegistryBuilder::new();
    let [grass, dirt, stone, sand, water, floor, beach, wood, leaves] = [
        "test:grass",
        "test:dirt",
        "test:stone",
        "test:sand",
        "test:water",
        "test:floor",
        "test:beach",
        "test:wood",
        "test:leaves",
    ]
    .map(|name| {
        let properties = BlockProperties {
            color: [0.5; 3],
            opaque: true,
            textures: None,
        };
        registry.register(name, properties).expect("a new name")
    });
    Ids {
        grass,
        dirt,
        stone,
        sand,
        water,
        floor,
        beach,
        wood,
        leaves,
    }
}

fn biome(
    name: &str,
    climate: [f32; 2],
    (base_height, amplitude, wavelength): (f32, f32, f32),
    [surface, soil]: [BlockId; 2],
) -> Biome {
    Biome {
        name: name.to_owned(),
        temperature: climate[0],
        humidity: climate[1],
        land: TerrainDef {
            base_height,
            amplitude,
            wavelength,
            octaves: 4,
            roughness: 0.5,
            soil_depth: 3,
            surface,
            soil,
            rock: ids().stone,
        },
        high: None,
    }
}

fn biomes() -> Biomes {
    let ids = ids();
    Biomes::new(vec![
        biome(
            "test:plains",
            [0.55, 0.60],
            (68.0, 10.0, 220.0),
            [ids.grass, ids.dirt],
        ),
        biome(
            "test:desert",
            [0.85, 0.20],
            (72.0, 16.0, 140.0),
            [ids.sand, ids.sand],
        ),
        biome(
            "test:mountains",
            [0.35, 0.35],
            (110.0, 60.0, 300.0),
            [ids.stone, ids.stone],
        ),
    ])
}

/// A sea small enough for a test to cross shores many times.
fn sea() -> Sea {
    let ids = ids();
    Sea {
        level: 66.0,
        share: 0.4,
        size: 512.0,
        coast: 48.0,
        depth: 20.0,
        beach_height: 2,
        water: ids.water,
        floor: ids.floor,
        beach: ids.beach,
    }
}

fn layout(sea: Option<Sea>) -> BiomeLayout {
    BiomeLayout {
        size: 256.0,
        blend: 0.12,
        trees: 1.0,
        sea,
    }
}

fn definition_of(seed: u64, sea: Option<Sea>, biomes: Biomes, trees: Vec<Tree>) -> WorldGenDef {
    let trees = Trees::new(trees, &biomes);
    WorldGenDef {
        seed,
        land: Land::Biomes {
            layout: layout(sea),
            biomes,
            trees,
        },
    }
}

fn definition(sea: Option<Sea>) -> WorldGenDef {
    definition_of(SEED, sea, biomes(), Vec::new())
}

/// The field of the biomes stage of `def`.
fn field(def: &WorldGenDef) -> BiomeField {
    let Land::Biomes { layout, biomes, .. } = def.clone().clamped().land else {
        panic!("biomes");
    };
    BiomeField::new(named_seed(def.seed, "hive:biomes"), layout, &biomes)
}

/// `c` and `w` of the sea's rules, worked out here from the plan's words.
fn c_and_w(def: Sea, world_seed: u64, x: i64, z: i64) -> (f64, f64) {
    let noise = Fractal::new(
        named_seed(named_seed(world_seed, "hive:biomes"), "sea"),
        f64::from(def.size),
        5,
        0.5,
    );
    let u = 1.0 - 2.0 * f64::from(def.share);
    let c = noise.sample(x as f64, z as f64) + (0.235 * u + 0.09 * u * u * u);
    (c, f64::from(def.coast) * 1.25 / f64::from(def.size))
}

fn pos(x: i64, y: i64, z: i64) -> ChunkPos {
    ChunkPos::new(x, y, z).expect("in range")
}

fn generate(generator: &Generator, at: ChunkPos) -> ChunkBlocks {
    let mut out = ChunkBlocks::new();
    generator.generate(at, &mut out).expect("no stage fails");
    out
}

/// The chunk written one block at a time from [`Generator::ground`].
fn block_by_block(def: &WorldGenDef, at: ChunkPos) -> ChunkBlocks {
    let Land::Biomes { layout, biomes, .. } = def.clone().clamped().land else {
        panic!("biomes");
    };
    let generator = Generator::new(def);
    let mut out = ChunkBlocks::new();
    for (local, _) in ChunkBlocks::new().blocks() {
        let block: WorldPos = at.block(local);
        let Ground {
            height,
            biome,
            water,
            surface,
        } = generator.ground(block.x, block.z).expect("biomes");
        let land = biomes.as_slice()[biome.expect("biomes")].land;
        let mut top = (land.surface, land.soil);
        if let Some(sea) = layout.sea {
            let (c, w) = c_and_w(sea, def.seed, block.x, block.z);
            let level = sea.level as i64;
            if height < level {
                top = (sea.floor, sea.floor);
            } else if height <= level + i64::from(sea.beach_height) && (0.0..w / 2.0).contains(&c) {
                top = (sea.beach, sea.beach);
            }
        }
        assert_eq!(surface, top.0, "{block:?}");
        let below = height.saturating_sub(block.y);
        let id = match below {
            ..0 => match water {
                Some(level) if block.y <= level => layout.sea.expect("water").water,
                _ => BlockId::AIR,
            },
            0 => top.0,
            _ if below <= i64::from(land.soil_depth) => top.1,
            _ => land.rock,
        };
        out.set(local, id);
    }
    out.compact();
    out
}

/// The chunk column of the first chunk going out along x, and then z, whose
/// every column is as `wanted` says of its ground.
fn chunk_column(def: &WorldGenDef, wanted: impl Fn(Ground) -> bool) -> [i64; 2] {
    let generator = Generator::new(def);
    let side = i64::from(CHUNK_SIZE);
    (0..40_000_i64)
        .map(|i| [i % 200 - 100, i / 200 - 100])
        .find(|&[cx, cz]| {
            [0, 8, 16, 24, 31].iter().all(|&x| {
                [0, 8, 16, 24, 31].iter().all(|&z| {
                    wanted(
                        generator
                            .ground(cx * side + x, cz * side + z)
                            .expect("biomes"),
                    )
                })
            })
        })
        .expect("a chunk column")
}

/// Columns around the origin across shores, coasts, open sea and inland.
fn samples() -> impl Iterator<Item = (i64, i64)> {
    (-150..150).flat_map(|x| (-150..150).map(move |z| (x * 17, z * 13)))
}

#[test]
fn the_chunks_are_those_written_block_by_block_from_the_ground() {
    // Levels at a chunk's first block, its last, and below y = 0.
    for level in [66.0, 64.0, 63.0, -33.0, -32.0] {
        let def = definition(Some(Sea { level, ..sea() }));
        let generator = Generator::new(&def);
        let level_chunk = (level as i64).div_euclid(32);
        // Chunk columns at the shore, in the open sea and inland.
        let shore = chunk_column(&def, |g| g.height >= level as i64 - 4);
        let open = chunk_column(&def, |g| g.height <= level as i64 - 15);
        let mixed = (0..100)
            .map(|i| [i % 10 - 5, i / 10 - 5])
            .find(|&[cx, cz]| {
                let wet = |x, z| {
                    generator
                        .ground(cx * 32 + x, cz * 32 + z)
                        .expect("biomes")
                        .water
                        .is_some()
                };
                wet(0, 0) != wet(31, 31)
            })
            .expect("a shore");
        for [cx, cz] in [shore, open, mixed] {
            for y in level_chunk - 2..=level_chunk + 1 {
                let at = pos(cx, y, cz);
                assert!(
                    generate(&generator, at) == block_by_block(&def, at),
                    "{level} {at:?}"
                );
            }
        }
    }
}

#[test]
fn water_stands_from_the_ground_to_the_level_and_nowhere_else() {
    let def = definition(Some(sea()));
    let generator = Generator::new(&def);
    let water = ids().water;
    let level = 66;
    let [mut wet, mut dry, mut whole] = [0; 3];
    for cx in -6..6 {
        for cz in -6..6 {
            for cy in 1..=2 {
                let at = pos(cx, cy, cz);
                let blocks = generate(&generator, at);
                whole += usize::from(blocks.blocks().all(|(_, id)| id == water));
                for (local, id) in blocks.blocks() {
                    let block = at.block(local);
                    let ground = generator.ground(block.x, block.z).expect("biomes");
                    let under = block.y > ground.height && block.y <= level;
                    assert_eq!(id == water, under, "{block:?} {ground:?}");
                    assert_eq!(ground.water.is_some(), ground.height < level);
                    if under {
                        wet += 1;
                    } else if id == BlockId::AIR {
                        dry += 1;
                    }
                }
            }
        }
    }
    assert!(wet > 1000 && dry > 1000, "{wet} {dry}");
    // A level of 95, the last block of a chunk, over a bed below it: chunks of
    // water alone.
    let deep = definition(Some(Sea {
        level: 95.0,
        share: 0.95,
        depth: 100.0,
        ..sea()
    }));
    let [cx, cz] = chunk_column(&deep, |g| g.height < 30);
    let blocks = generate(&Generator::new(&deep), pos(cx, 2, cz));
    assert!(blocks.blocks().all(|(_, id)| id == water), "{whole}");
    assert!(format!("{blocks:?}").contains("compact: true"));
}

#[test]
fn a_water_of_air_leaves_the_bed_dry_and_says_no_water() {
    let def = definition(Some(Sea {
        water: BlockId::AIR,
        ..sea()
    }));
    let generator = Generator::new(&def);
    let [cx, cz] = chunk_column(&def, |g| g.height < 60);
    let ground = generator.ground(cx * 32, cz * 32).expect("biomes");
    assert_eq!(ground.water, None);
    let blocks = generate(&generator, pos(cx, 2, cz));
    assert!(blocks.blocks().all(|(_, id)| id == BlockId::AIR));
}

#[test]
fn the_height_never_jumps_at_the_shore_or_the_coasts_inner_edge() {
    let step = 0.001;
    let def = definition(Some(sea()));
    let field = field(&def);
    let Some(clamped) = field.sea() else {
        panic!("a sea");
    };
    let w = c_and_w(clamped, SEED, 0, 0).1;
    // Which side of 0 and of w the column's c is on.
    let side = |x: f64, z: f64| {
        let c = SeaField::new(named_seed(SEED, "hive:biomes"), clamped).sample(x, z);
        (c < 0.0, c < w)
    };
    let mut crossed = BTreeSet::new();
    for (dx, dz) in [(1.0, 0.3), (-0.2, 1.0)] {
        let mut last = None;
        let mut along = 0.0;
        while along < 6000.0 {
            let now = side(dx * along, dz * along);
            if let Some((previous, before)) = last
                && before != now
            {
                let (mut low, mut high) = (previous, along);
                while high - low > step {
                    let middle = f64::midpoint(low, high);
                    if side(dx * middle, dz * middle) == before {
                        low = middle;
                    } else {
                        high = middle;
                    }
                }
                let (a, _) = field.unfloored(dx * low, dz * low);
                let (b, _) = field.unfloored(dx * high, dz * high);
                assert!((a - b).abs() < 0.05, "{low}: {a} {b}");
                crossed.insert((before.0 != now.0, before.1 != now.1));
            }
            last = Some((along, now));
            along += 0.7;
        }
    }
    assert_eq!(crossed, BTreeSet::from([(false, true), (true, false)]));
}

#[test]
fn land_beyond_the_coast_keeps_its_heights_and_blocks() {
    let (with, without) = (definition(Some(sea())), definition(None));
    let (wet_field, dry_field) = (field(&with), field(&without));
    let (with_generator, without_generator) = (Generator::new(&with), Generator::new(&without));
    let clamped = wet_field.sea().expect("a sea");
    let (mut beyond, mut coast) = (0, 0);
    for (x, z) in samples() {
        let (c, w) = c_and_w(clamped, SEED, x, z);
        let (x_f, z_f) = (x as f64, z as f64);
        let (now, _) = wet_field.unfloored(x_f, z_f);
        let (old, _) = dry_field.unfloored(x_f, z_f);
        if c >= w {
            assert_eq!(now.to_bits(), old.to_bits(), "{x} {z}");
            beyond += 1;
        } else if now.to_bits() != old.to_bits() {
            coast += 1;
        }
    }
    assert!(beyond > 10_000 && coast > 1000, "{beyond} {coast}");

    let mut compared = 0;
    for cx in -12..12 {
        for cz in -12..12 {
            let at = pos(cx, 2, cz);
            let (new, old) = (
                generate(&with_generator, at),
                generate(&without_generator, at),
            );
            for (local, id) in new.blocks() {
                let block = at.block(local);
                let (c, w) = c_and_w(clamped, SEED, block.x, block.z);
                let ground = with_generator.ground(block.x, block.z).expect("biomes");
                // A lake's bed has the floor block.
                if c >= w && ground.water.is_none() {
                    assert_eq!(id, old.get(local), "{block:?}");
                    compared += 1;
                }
            }
        }
    }
    assert!(compared > 100_000, "{compared}");
}

#[test]
fn the_share_of_the_sea_is_about_that_asked() {
    for share in [0.1, 0.4, 0.8] {
        for seed in 0..3 {
            let field = SeaField::new(
                named_seed(seed, "hive:biomes"),
                Sea {
                    share,
                    size: 256.0,
                    ..sea()
                },
            );
            let (mut under, mut all) = (0, 0);
            for x in 0..400 {
                for z in 0..400 {
                    all += 1;
                    under +=
                        usize::from(field.sample(f64::from(x) * 97.0, f64::from(z) * 89.0) < 0.0);
                }
            }
            let measured = under as f64 / f64::from(all);
            assert!(
                (measured - f64::from(share)).abs() < 0.05,
                "{share} {seed}: {measured}"
            );
        }
    }
}

#[test]
fn a_low_biome_far_from_the_sea_is_a_lake() {
    let ids = ids();
    let low = Biomes::new(vec![biome(
        "test:pit",
        [0.5, 0.5],
        (40.0, 0.0, 100.0),
        [ids.grass, ids.dirt],
    )]);
    let def = definition_of(
        SEED,
        Some(Sea {
            share: 0.05,
            ..sea()
        }),
        low,
        Vec::new(),
    );
    let generator = Generator::new(&def);
    let clamped = field(&def).sea().expect("a sea");
    let (x, z) = samples()
        .find(|&(x, z)| {
            let (c, w) = c_and_w(clamped, SEED, x, z);
            c >= 2.0 * w
        })
        .expect("inland");
    let ground = generator.ground(x, z).expect("biomes");
    assert_eq!((ground.height, ground.water), (40, Some(66)));
    let at = WorldPos::new(x, 40, z).chunk();
    let local = WorldPos::new(x, 40, z).local();
    assert_eq!(generate(&generator, at).get(local), ids.floor);
    // The water reaches the level, in a chunk that is above all the land.
    for (y, id) in [(64, ids.water), (66, ids.water), (67, BlockId::AIR)] {
        let block = WorldPos::new(x, y, z);
        assert_eq!(
            generate(&generator, block.chunk()).get(block.local()),
            id,
            "{y}"
        );
    }
}

#[test]
fn beaches_are_near_the_shore_and_low() {
    let def = definition(Some(sea()));
    let field = field(&def);
    let clamped = field.sea().expect("a sea");
    let (mut beaches, mut low_inland) = (0, 0);
    for (x, z) in samples() {
        let spot = field.at(x, z);
        let (c, w) = c_and_w(clamped, SEED, x, z);
        let low = (66..=68).contains(&spot.height);
        assert_eq!(spot.beach, low && (0.0..w / 2.0).contains(&c), "{x} {z}");
        beaches += usize::from(spot.beach);
        low_inland += usize::from(low && c >= w);
    }
    assert!(beaches > 100 && low_inland > 100, "{beaches} {low_inland}");
}

fn tree(name: &str, on: Vec<BlockId>) -> Tree {
    let ids = ids();
    Tree {
        name: name.to_owned(),
        trunk: ids.wood,
        height: [20, 24],
        crown: Some(Crown {
            leaves: ids.leaves,
            shape: CrownShape::Ball { radius: 3 },
        }),
        spacing: 6,
        on,
        grows: ["test:plains", "test:desert", "test:mountains"]
            .map(|biome| (biome.to_owned(), 40.0))
            .to_vec(),
    }
}

/// The chunks of the trunks of a forest over shores, `level` in their middle.
fn forest(on: Vec<BlockId>) -> (WorldGenDef, Vec<ChunkPos>) {
    let def = definition_of(SEED, Some(sea()), biomes(), vec![tree("test:tree", on)]);
    let chunks = (-5..5)
        .flat_map(|x| (-5..5).flat_map(move |z| (1..=3).map(move |y| pos(x, y, z))))
        .collect();
    (def, chunks)
}

#[test]
fn no_tree_starts_under_water_and_a_beach_refuses_by_its_block() {
    let ids = ids();
    // Any surface but air, then grass alone, then the beach's block.
    for on in [Vec::new(), vec![ids.grass], vec![ids.beach]] {
        let (def, chunks) = forest(on.clone());
        let generator = Generator::new(&def);
        let field = field(&def);
        let (mut wood, mut on_beach) = (0, 0);
        for &at in &chunks {
            let blocks = generate(&generator, at);
            for (local, id) in blocks.blocks() {
                if id != ids.wood {
                    continue;
                }
                let block = at.block(local);
                let spot = field.at(block.x, block.z);
                assert!(spot.height >= 66, "{on:?}: {block:?}");
                wood += 1;
                on_beach += usize::from(spot.beach);
            }
        }
        assert!(wood > 0, "{on:?}");
        if on == vec![ids.grass] {
            assert_eq!(on_beach, 0);
        } else {
            assert!(on_beach > 0, "{on:?}");
        }
    }
}

#[test]
fn no_tree_stands_on_the_bed_of_a_sea_whose_water_is_air() {
    let ids = ids();
    let (mut def, mut chunks) = forest(Vec::new());
    let Land::Biomes { layout, .. } = &mut def.land else {
        panic!("biomes");
    };
    layout.sea = Some(Sea {
        water: BlockId::AIR,
        ..sea()
    });
    // Twice as wide as the forest's, for some of it to be open sea.
    chunks.extend((-10..10).flat_map(|x| (-10..10).map(move |z| pos(x, 1, z))));
    let generator = Generator::new(&def);
    let (mut wood, mut bed) = (0, 0);
    for &at in &chunks {
        for (local, id) in generate(&generator, at).blocks() {
            let block = at.block(local);
            bed += usize::from(id == ids.floor);
            if id == ids.wood {
                let ground = generator.ground(block.x, block.z).expect("biomes");
                assert_eq!(ground.water, None);
                assert!(ground.height >= 66, "{block:?}");
                wood += 1;
            }
        }
    }
    assert!(wood > 0 && bed > 0, "{wood} {bed}");
}

#[test]
fn kept_columns_give_the_same_trees_as_columns_worked_out() {
    let (def, chunks) = forest(vec![ids().beach]);
    let together = Generator::new(&def);
    let all: BTreeMap<_, _> = chunks
        .iter()
        .map(|&at| (at, generate(&together, at)))
        .collect();
    for (&at, blocks) in all.iter().rev() {
        let alone = generate(&Generator::new(&def), at);
        assert!(alone == *blocks, "{at:?}");
    }
}

#[test]
fn settings_out_of_range_are_clamped_and_no_share_is_no_sea() {
    let clamped = |sea: Sea| {
        let def = definition(Some(sea)).clamped();
        let Land::Biomes { layout, .. } = def.land else {
            panic!("biomes");
        };
        layout.sea
    };
    let wild = |value: f32| Sea {
        level: value,
        share: 0.5,
        size: value,
        coast: value,
        depth: value,
        beach_height: 200,
        ..sea()
    };
    let expected = |level, size, coast, depth| Sea {
        level,
        share: 0.5,
        size,
        coast,
        depth,
        beach_height: 32,
        ..sea()
    };
    assert_eq!(
        clamped(wild(f32::NAN)),
        Some(expected(-65_536.0, 64.0, 1.0, 1.0))
    );
    assert_eq!(
        clamped(wild(1e9)),
        Some(expected(65_536.0, 65_536.0, 4096.0, 4096.0))
    );
    assert_eq!(
        clamped(Sea {
            level: -0.5,
            ..sea()
        }),
        Some(Sea {
            level: -1.0,
            ..sea()
        })
    );
    for (share, kept) in [(2.0, 0.95), (0.001, 0.05)] {
        let sea = clamped(Sea { share, ..sea() }).expect("a sea");
        assert_eq!(sea.share.to_bits(), f32::to_bits(kept));
    }
    for share in [0.0, -0.0, -1.0, f32::NAN, f32::NEG_INFINITY] {
        let none = definition(Some(Sea { share, ..sea() })).clamped();
        assert_eq!(none, definition(None).clamped(), "{share}");
    }
}

#[test]
fn a_definition_with_and_without_a_sea_survives_its_bytes() {
    // Numbers that are not integers, and ones out of range, which `encode`
    // keeps.
    let odd = Sea {
        level: 61.5,
        share: -0.0,
        size: 9e9,
        coast: 0.25,
        depth: 17.5,
        beach_height: 255,
        ..sea()
    };
    for def in [
        definition(None),
        definition(Some(sea())),
        definition(Some(odd)),
    ] {
        let mut bytes = Vec::new();
        def.encode(&mut bytes);
        bytes.push(0xBB);
        let mut rest = bytes.as_slice();
        assert_eq!(WorldGenDef::decode(&mut rest), def);
        assert_eq!(rest, [0xBB]);
    }
}

#[test]
fn the_ends_of_the_world_do_not_overflow() {
    let def = definition_of(
        SEED,
        Some(sea()),
        biomes(),
        vec![tree("test:tree", Vec::new())],
    );
    let generator = Generator::new(&def);
    for x in [ChunkPos::MIN, ChunkPos::MAX] {
        for y in [ChunkPos::MIN, 2, ChunkPos::MAX] {
            generate(&generator, pos(x, y, x));
        }
    }
    generator.ground(i64::MIN, i64::MAX).expect("biomes");
}
