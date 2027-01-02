use std::collections::BTreeSet;

use hive_world::{BlockProperties, ChunkPos, RegistryBuilder, WorldPos};

use super::*;
use crate::generator::{Generator, Land, WorldGenDef};
use crate::trees::Trees;

const SEED: u64 = 7;

/// Grass, dirt, stone, sand, sandstone, snow, frost and a second rock.
fn blocks() -> [BlockId; 8] {
    let mut registry = RegistryBuilder::new();
    [
        "test:grass",
        "test:dirt",
        "test:stone",
        "test:sand",
        "test:sandstone",
        "test:snow",
        "test:frost",
        "test:granite",
    ]
    .map(|name| {
        let properties = BlockProperties {
            color: [0.5; 3],
            opaque: true,
            textures: None,
        };
        registry.register(name, properties).expect("a new name")
    })
}

/// A biome of the plan's table: its climate, the shape of its land and its
/// surface and soil.
fn biome(
    name: &str,
    climate: [f32; 2],
    shape: (f32, f32, f32, u8, f32),
    top: [BlockId; 2],
) -> Biome {
    let [.., rock, _, _, _, _, _] = blocks();
    let (base_height, amplitude, wavelength, octaves, roughness) = shape;
    let [surface, soil] = top;
    Biome {
        name: name.to_owned(),
        temperature: climate[0],
        humidity: climate[1],
        land: TerrainDef {
            base_height,
            amplitude,
            wavelength,
            octaves,
            roughness,
            soil_depth: 3,
            surface,
            soil,
            rock,
        },
        high: None,
    }
}

/// The plan's four biomes, mountains with snow from 170.
fn table() -> Vec<Biome> {
    let [grass, dirt, stone, sand, sandstone, snow, frost, _] = blocks();
    let mut mountains = biome(
        "test:mountains",
        [0.35, 0.35],
        (150.0, 130.0, 420.0, 6, 0.5),
        [stone, stone],
    );
    mountains.high = Some(HighGround {
        from: 170.0,
        surface: snow,
        soil: snow,
    });
    vec![
        biome(
            "test:plains",
            [0.55, 0.60],
            (68.0, 10.0, 220.0, 4, 0.45),
            [grass, dirt],
        ),
        biome(
            "test:desert",
            [0.85, 0.20],
            (72.0, 16.0, 140.0, 3, 0.4),
            [sand, sandstone],
        ),
        mountains,
        biome(
            "test:tundra",
            [0.12, 0.60],
            (70.0, 14.0, 260.0, 4, 0.45),
            [frost, dirt],
        ),
    ]
}

const LAYOUT: BiomeLayout = BiomeLayout {
    size: 1024.0,
    blend: 0.12,
    trees: 1.0,
    sea: None,
};

fn definition(seed: u64, layout: BiomeLayout, biomes: Vec<Biome>) -> WorldGenDef {
    WorldGenDef {
        seed,
        land: Land::Biomes {
            layout,
            biomes: Biomes::new(biomes),
            trees: Trees::default(),
        },
    }
}

/// The table's biomes with zones small enough for a test to cross many.
fn small() -> BiomeLayout {
    BiomeLayout {
        size: 128.0,
        ..LAYOUT
    }
}

fn field(seed: u64, layout: BiomeLayout, biomes: &Biomes) -> BiomeField {
    BiomeField::new(named_seed(seed, "hive:biomes"), layout, biomes)
}

fn pos(x: i64, y: i64, z: i64) -> ChunkPos {
    ChunkPos::new(x, y, z).expect("in range")
}

fn generate(generator: &Generator, at: ChunkPos) -> ChunkBlocks {
    let mut out = ChunkBlocks::new();
    generator.generate(at, &mut out).expect("no stage fails");
    out
}

/// The chunk computed one block at a time from the field, with no shortcut.
fn block_by_block(field: &BiomeField, at: ChunkPos) -> ChunkBlocks {
    let mut out = ChunkBlocks::new();
    for (local, _) in ChunkBlocks::new().blocks() {
        let block: WorldPos = at.block(local);
        let Spot {
            height,
            biome: index,
            ..
        } = field.at(block.x, block.z);
        let biome = &field.biomes.as_slice()[index];
        let land = biome.land;
        let high = biome
            .high
            .filter(|high| height as f64 >= f64::from(high.from));
        // Saturating: the difference passes `i64` at the ends of the world.
        let below = height.saturating_sub(block.y);
        let id = match below {
            ..0 => BlockId::AIR,
            0 => high.map_or(land.surface, |high| high.surface),
            _ if below <= i64::from(land.soil_depth) => high.map_or(land.soil, |high| high.soil),
            _ => land.rock,
        };
        out.set(local, id);
    }
    out
}

/// The first chunk column, going out from the origin, whose columns are of
/// more than one biome.
fn border(field: &BiomeField) -> (i64, i64) {
    (0..4000_i64)
        .map(|i| (i % 63 - 31, i / 63 - 31))
        .find(|&(cx, cz)| {
            let spot = |x: u8, z: u8| field.at(cx * 32 + i64::from(x), cz * 32 + i64::from(z));
            let column = Column::new(|x, z| kept(spot(x, z)));
            column.biomes().iter().any(|&b| b != column.biomes()[0])
        })
        .expect("a border")
}

#[test]
fn the_height_never_jumps_across_borders() {
    let biomes = Biomes::new(table());
    let step = 0.001;
    for seed in 0..4 {
        // The plan's layout: with smaller zones the blend is narrower and the
        // slopes steeper than the game's.
        let field = field(seed, LAYOUT, &biomes);
        let mut seen = BTreeSet::new();
        let mut last_biome = None;
        let mut crossed = 0;
        // Two slanted lines of 8000 blocks: a fine step at samples 0.7 apart,
        // and at every border between two of them.
        for (dx, dz) in [(1.0, 0.3), (-0.2, 1.0)] {
            let mut along = 0.0;
            while along < 8000.0 {
                let (x, z) = (dx * along, dz * along);
                let (height, nearest) = field.unfloored(x, z);
                let (near, _) = field.unfloored(x + dx * step, z + dz * step);
                assert!((height - near).abs() < 0.01, "{seed}: {x} {z}");
                seen.insert(nearest);
                // The border itself: halve the step between two biomes until
                // it is found.
                if let Some((previous, biome)) = last_biome
                    && biome != nearest
                {
                    let (mut low, mut high) = (previous, along);
                    while high - low > step {
                        let middle = f64::midpoint(low, high);
                        if field.unfloored(dx * middle, dz * middle).1 == biome {
                            low = middle;
                        } else {
                            high = middle;
                        }
                    }
                    let (a, _) = field.unfloored(dx * low, dz * low);
                    let (b, _) = field.unfloored(dx * high, dz * high);
                    assert!((a - b).abs() < 0.01, "{seed}: border at {low}");
                    crossed += 1;
                }
                last_biome = Some((along, nearest));
                along += 0.7;
            }
            last_biome = None;
        }
        assert!(crossed > 2 && seen.len() > 1, "{seed}: {crossed} {seen:?}");
    }
}

#[test]
fn one_biome_alone_gives_the_height_of_its_own_noise() {
    let [grass, dirt, ..] = blocks();
    let only = biome(
        "test:plains",
        [0.5, 0.5],
        (-10.5, 40.25, 97.0, 5, 0.6),
        [grass, dirt],
    );
    let noise = Fractal::new(
        named_seed(named_seed(SEED, "hive:biomes"), "test:plains"),
        97.0,
        5,
        f64::from(0.6_f32),
    );
    let generator = Generator::new(&definition(SEED, LAYOUT, vec![only]));
    for i in -300..300 {
        let (x, z) = (i * 13, i * -7 + 3);
        let expected = (-10.5 + 40.25 * noise.sample(x as f64, z as f64)).floor() as i64;
        let ground = generator.ground(x, z).expect("biomes");
        assert_eq!(
            (ground.height, ground.biome),
            (expected, Some(0)),
            "{x} {z}"
        );
    }
}

#[test]
fn the_order_the_biomes_are_given_in_changes_nothing() {
    let mut reversed = table();
    reversed.reverse();
    assert_eq!(Biomes::new(table()), Biomes::new(reversed.clone()));
    let names: Vec<_> = Biomes::new(reversed)
        .as_slice()
        .iter()
        .map(|b| b.name.clone())
        .collect();
    assert_eq!(
        names,
        [
            "test:desert",
            "test:mountains",
            "test:plains",
            "test:tundra"
        ]
    );
}

#[test]
fn an_added_biome_changes_only_the_columns_it_weighs_in() {
    let [grass, dirt, ..] = blocks();
    let new = biome(
        "test:meadow",
        [0.95, 0.95],
        (200.0, 50.0, 100.0, 3, 0.5),
        [grass, dirt],
    );
    let mut more = table();
    more.push(new.clone());
    let (before, after) = (Biomes::new(table()), Biomes::new(more));
    let (mut same, mut changed) = (0, 0);
    for seed in 0..4 {
        let (before_field, after_field) =
            (field(seed, small(), &before), field(seed, small(), &after));
        for x in -100..100 {
            for z in -100..100 {
                let (x, z) = (f64::from(x) * 7.0, f64::from(z) * 7.0);
                let [t, h] = after_field.climate(x, z);
                let distance = |b: &Biome| {
                    let dt = t - f64::from(b.temperature);
                    let dh = h - f64::from(b.humidity);
                    (dt * dt + dh * dh).sqrt()
                };
                let nearest = after
                    .as_slice()
                    .iter()
                    .map(distance)
                    .fold(f64::INFINITY, f64::min);
                let (old, old_biome) = before_field.unfloored(x, z);
                let (now, now_biome) = after_field.unfloored(x, z);
                if distance(&new) - nearest >= f64::from(small().blend) {
                    assert_eq!(old.to_bits(), now.to_bits(), "{x} {z}");
                    assert_eq!(
                        before.as_slice()[old_biome].name,
                        after.as_slice()[now_biome].name
                    );
                    same += 1;
                } else if old.to_bits() != now.to_bits() {
                    changed += 1;
                }
            }
        }
    }
    assert!(same > 1000 && changed > 100, "{same} {changed}");
}

#[test]
fn a_tie_goes_to_the_first_name_and_blends_by_half() {
    let [grass, dirt, ..] = blocks();
    let low = biome(
        "test:b",
        [0.5, 0.5],
        (0.0, 0.0, 100.0, 1, 0.0),
        [dirt, dirt],
    );
    let high = biome(
        "test:a",
        [0.5, 0.5],
        (100.0, 0.0, 100.0, 1, 0.0),
        [grass, dirt],
    );
    let generator = Generator::new(&definition(SEED, LAYOUT, vec![low, high]));
    for x in -20..20 {
        let ground = generator.ground(x * 50, x * 31).expect("biomes");
        assert_eq!((ground.height, ground.biome), (50, Some(0)));
    }
}

#[test]
fn equal_heights_blend_to_that_height_exactly() {
    let [grass, dirt, ..] = blocks();
    let flat = |name, climate| biome(name, climate, (70.0, 0.0, 100.0, 1, 0.0), [grass, dirt]);
    let biomes = vec![
        flat("test:a", [0.3, 0.4]),
        flat("test:b", [0.6, 0.5]),
        flat("test:c", [0.5, 0.8]),
    ];
    let layout = BiomeLayout {
        blend: 1.0,
        ..small()
    };
    // Every biome weighs almost everywhere, with all kinds of weights: without
    // the clamp some means round below 70 and floor to 69.
    let generator = Generator::new(&definition(SEED, layout, biomes));
    for x in -200..200 {
        for z in -200..200 {
            let ground = generator.ground(x * 3, z * 3).expect("biomes");
            assert_eq!(ground.height, 70, "{x} {z}");
        }
    }
}

#[test]
fn ground_agrees_with_the_generated_chunks() {
    let generator = Generator::new(&definition(SEED, small(), table()));
    let biomes = Biomes::new(table());
    let (cx, cz) = border(&field(SEED, small(), &biomes));
    let chunks: Vec<ChunkBlocks> = (-2..=9)
        .map(|cy| generate(&generator, pos(cx, cy, cz)))
        .collect();
    let kept = generator.kept_columns();
    let fresh = Generator::new(&definition(SEED, small(), table()));
    let mut found = BTreeSet::new();
    for x in 0..32_u8 {
        for z in 0..32_u8 {
            let (world_x, world_z) = (cx * 32 + i64::from(x), cz * 32 + i64::from(z));
            let ground = fresh.ground(world_x, world_z).expect("biomes");
            let biome = &biomes.as_slice()[ground.biome.expect("a biome")];
            found.insert(ground.biome);
            let top = (-64..320_i64)
                .zip(chunks.iter().flat_map(|chunk| {
                    (0..32).map(move |y| chunk.get(LocalPos::new(x, y, z).expect("local")))
                }))
                .filter(|&(_, id)| id != BlockId::AIR)
                .last()
                .expect("ground");
            let surface = biome
                .high
                .filter(|high| ground.height as f64 >= f64::from(high.from))
                .map_or(biome.land.surface, |high| high.surface);
            assert_eq!(top, (ground.height, surface), "{world_x} {world_z}");
            assert_eq!(ground.surface, surface);
        }
    }
    assert!(found.len() > 1, "{found:?}");
    // It neither reads nor fills the kept columns.
    assert_eq!(fresh.kept_columns(), 0);
    assert_eq!(kept, 1);
    assert!(
        Generator::with_stages(SEED, Vec::new())
            .ground(0, 0)
            .is_none()
    );
}

#[test]
fn a_column_from_high_from_up_uses_the_high_blocks() {
    let [grass, dirt, _, _, _, snow, frost, _] = blocks();
    // Flat at 10: one with `high` below, at, and just above the height.
    for (from, expected) in [(9.0, snow), (10.0, snow), (10.5, grass)] {
        let mut only = biome(
            "test:a",
            [0.5, 0.5],
            (10.0, 0.0, 100.0, 1, 0.0),
            [grass, dirt],
        );
        only.high = Some(HighGround {
            from,
            surface: snow,
            soil: frost,
        });
        let generator = Generator::new(&definition(SEED, LAYOUT, vec![only]));
        let chunk = generate(&generator, pos(0, 0, 0));
        let at = |y| chunk.get(LocalPos::new(3, y, 4).expect("local"));
        assert_eq!(at(10), expected, "{from}");
        let soil = if expected == snow { frost } else { dirt };
        assert_eq!([at(9), at(7)], [soil, soil], "{from}");
        assert_eq!(at(6), blocks()[2]);
        assert_eq!(at(11), BlockId::AIR);
    }
}

#[test]
fn the_shortcuts_give_the_blocks_computed_one_by_one() {
    let [.., granite] = blocks();
    // With one rock and with two, which keeps the rock shortcut off under a
    // border.
    for second_rock in [None, Some(granite)] {
        let mut biomes = table();
        if let Some(rock) = second_rock {
            biomes[0].land.rock = rock;
            biomes[1].land.soil_depth = 32;
        }
        let list = Biomes::new(biomes.clone());
        let field = field(SEED, small(), &list);
        let generator = Generator::new(&definition(SEED, small(), biomes));
        let at_border = border(&field);
        for (cx, cz) in [at_border, (0, 0), (-9, 4)] {
            for cy in -3..=10 {
                let at = pos(cx, cy, cz);
                assert!(
                    generate(&generator, at) == block_by_block(&field, at),
                    "{second_rock:?} {at:?}"
                );
            }
        }
    }
}

#[test]
fn a_border_of_two_rocks_keeps_each_under_its_biome() {
    let [grass, dirt, stone, .., granite] = blocks();
    let a = biome(
        "test:a",
        [0.2, 0.5],
        (50.0, 0.0, 100.0, 1, 0.0),
        [grass, dirt],
    );
    let mut b = biome(
        "test:b",
        [0.8, 0.5],
        (50.0, 0.0, 100.0, 1, 0.0),
        [grass, dirt],
    );
    b.land.rock = granite;
    let list = Biomes::new(vec![a.clone(), b.clone()]);
    let field = field(SEED, small(), &list);
    let (cx, cz) = border(&field);
    let generator = Generator::new(&definition(SEED, small(), vec![a, b]));
    // Far below the ground: only rock, of both kinds.
    let deep = generate(&generator, pos(cx, -100, cz));
    let ids: BTreeSet<_> = deep.blocks().map(|(_, id)| id.index()).collect();
    assert_eq!(ids, BTreeSet::from([stone.index(), granite.index()]));
    assert!(deep == block_by_block(&field, pos(cx, -100, cz)));
}

#[test]
fn settings_out_of_range_are_clamped() {
    let [grass, dirt, ..] = blocks();
    let mut wild = biome(
        "test:a",
        [f32::NAN, 2.0],
        (1e9, -1.0, 0.0, 0, 9.0),
        [grass, dirt],
    );
    wild.high = Some(HighGround {
        from: f32::NAN,
        surface: grass,
        soil: dirt,
    });
    let mut expected = biome(
        "test:a",
        [0.0, 1.0],
        (65_536.0, 0.0, 1.0, 1, 1.0),
        [grass, dirt],
    );
    expected.high = Some(HighGround {
        from: -65_536.0,
        surface: grass,
        soil: dirt,
    });
    assert_eq!(Biomes::new(vec![wild.clone()]).as_slice(), [expected]);
    wild.high.as_mut().expect("set").from = f32::INFINITY;
    wild.humidity = -1.0;
    let biomes = Biomes::new(vec![wild]);
    assert_eq!(biomes.as_slice()[0].high.map(|h| h.from), Some(65_536.0));
    assert_eq!(biomes.as_slice()[0].humidity.to_bits(), 0.0_f32.to_bits());

    let layout = |size, blend| BiomeLayout {
        size,
        blend,
        trees: 0.0,
        sea: None,
    };
    for (given, clamped) in [
        (layout(f32::NAN, f32::NAN), layout(64.0, 0.01)),
        (layout(1.0, -1.0), layout(64.0, 0.01)),
        (layout(f32::INFINITY, 5.0), layout(65_536.0, 1.0)),
    ] {
        assert_eq!(given.clamped(), clamped);
    }
    // `WorldGenDef::clamped` applies the layout's.
    let def = definition(1, layout(1.0, 9.0), table()).clamped();
    let Land::Biomes { layout: got, .. } = def.land else {
        panic!("biomes");
    };
    assert_eq!(got, layout(64.0, 1.0));
}

#[test]
fn the_ends_of_the_world_do_not_overflow() {
    let generator = Generator::new(&definition(SEED, small(), table()));
    let list = Biomes::new(table());
    let field = field(SEED, small(), &list);
    let (min, max) = (ChunkPos::MIN, ChunkPos::MAX);
    for x in [min, max] {
        for z in [min, max] {
            for y in [min, 0, max] {
                let at = pos(x, y, z);
                assert!(
                    generate(&generator, at) == block_by_block(&field, at),
                    "{at:?}"
                );
            }
        }
    }
    generator.ground(i64::MIN, i64::MAX).expect("biomes");
}

#[test]
fn a_definition_of_biomes_survives_its_bytes() {
    let def = definition(
        u64::MAX,
        BiomeLayout {
            size: 777.5,
            blend: 0.3,
            trees: 0.0,
            sea: None,
        },
        table(),
    );
    let mut many = table();
    for i in 0..252 {
        let mut biome = many[0].clone();
        biome.name = format!("test:n{i}");
        many.push(biome);
    }
    for def in [def, definition(3, LAYOUT, many)] {
        let mut bytes = Vec::new();
        def.encode(&mut bytes);
        bytes.push(0xBB);
        let mut rest = bytes.as_slice();
        assert_eq!(WorldGenDef::decode(&mut rest), def);
        assert_eq!(rest, [0xBB]);
    }
}

#[test]
#[should_panic(expected = "there must be 1 to 256")]
fn no_biomes_panics() {
    Biomes::new(Vec::new());
}

#[test]
#[should_panic(expected = "there must be 1 to 256")]
fn too_many_biomes_panic() {
    Biomes::new(vec![table().remove(0); 257]);
}

#[test]
#[should_panic(expected = "two biomes are named")]
fn a_repeated_biome_panics() {
    let mut biomes = table();
    biomes.push(biomes[1].clone());
    Biomes::new(biomes);
}
