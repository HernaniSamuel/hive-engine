//! The land that the benchmark `stages` of `hive` fills a view of: the biomes,
//! trees and sea that the `load` benchmarks of `hive-worldgen` have
//! (`benches/generate.rs` there, which says where the numbers come from),
//! declared as a game does. Here because a module is what asks for it, and a
//! copy because a game sees none of that crate.

use hive_api::{
    BiomeDef, BiomeLayout, BlockDef, BlockId, Climate, Color, Crown, CrownShape, Growth,
    HighGround, Land, SeaDef, Setup, SetupError, TerrainDef, TreeDef,
};

/// The seed those benchmarks use.
pub(crate) const SEED: u64 = 7;

/// A land of `base_height`, `amplitude`, `wavelength`, `octaves` and
/// `roughness`, of `surface` over `soil` over `rock`.
fn land(
    (base_height, amplitude, wavelength): (f32, f32, f32),
    (octaves, roughness): (u8, f32),
    [surface, soil, rock]: [BlockId; 3],
) -> TerrainDef {
    TerrainDef {
        base_height,
        amplitude,
        wavelength,
        octaves,
        roughness,
        soil_depth: 3,
        surface,
        soil,
        rock,
    }
}

/// Declares the blocks, the five biomes and the three trees, and gives the land
/// to ask for.
pub(crate) fn declare(setup: &mut Setup) -> Result<Land, SetupError> {
    let mut block = |name: &str| setup.block(&BlockDef::new(format!("load:{name}")));
    let [grass, dirt, stone] = [block("grass")?, block("dirt")?, block("stone")?];
    let [sand, sandstone] = [block("sand")?, block("sandstone")?];
    let [snow, frost] = [block("snow")?, block("frost")?];
    let [wood, leaves] = [block("wood")?, block("leaves")?];
    let [needles, cactus, water] = [block("needles")?, block("cactus")?, block("water")?];

    declare_biomes(setup, [grass, dirt, stone, sand, sandstone, snow, frost])?;
    declare_trees(
        setup,
        [grass, stone, sand, frost, wood, leaves, needles, cactus],
    )?;
    Ok(Land::Biomes(BiomeLayout {
        size: 1024.0,
        blend: 0.12,
        trees: 1.0,
        sea: Some(SeaDef {
            level: 62.0,
            share: 0.4,
            size: 3000.0,
            coast: 160.0,
            depth: 30.0,
            beach_height: 2,
            water,
            floor: sand,
            beach: sand,
        }),
    }))
}

fn declare_biomes(
    setup: &mut Setup,
    [grass, dirt, stone, sand, sandstone, snow, frost]: [BlockId; 7],
) -> Result<(), SetupError> {
    let rocky = [stone, stone, stone];
    for (name, [temperature, humidity], land, high) in [
        (
            "load:plains",
            [0.55, 0.60],
            land((68.0, 10.0, 220.0), (4, 0.45), [grass, dirt, stone]),
            None,
        ),
        (
            "load:desert",
            [0.85, 0.20],
            land((72.0, 16.0, 140.0), (3, 0.4), [sand, sandstone, stone]),
            None,
        ),
        (
            "load:mountains",
            [0.35, 0.35],
            land((150.0, 130.0, 420.0), (6, 0.5), rocky),
            Some(HighGround {
                from: 170.0,
                surface: snow,
                soil: snow,
            }),
        ),
        (
            "load:tundra",
            [0.12, 0.60],
            land((70.0, 14.0, 260.0), (4, 0.45), [frost, dirt, stone]),
            None,
        ),
        (
            "load:forest",
            [0.50, 0.82],
            land((74.0, 18.0, 200.0), (4, 0.45), [grass, dirt, stone]),
            None,
        ),
    ] {
        setup.biome(BiomeDef {
            name: name.to_owned(),
            color: Color::default(),
            climate: Climate {
                temperature,
                humidity,
            },
            land,
            high,
        })?;
    }
    Ok(())
}

fn declare_trees(
    setup: &mut Setup,
    [grass, stone, sand, frost, wood, leaves, needles, cactus]: [BlockId; 8],
) -> Result<(), SetupError> {
    let grows = |list: &[(&str, f32)]| {
        list.iter()
            .map(|&(biome, density)| Growth {
                biome: format!("load:{biome}"),
                density,
            })
            .collect()
    };
    let crown = |leaves, shape| Some(Crown { leaves, shape });
    let pointed = CrownShape::Cone {
        radius: 3,
        height: 8,
    };
    for (name, trunk, height, crown, spacing, on, grows) in [
        (
            "load:oak",
            wood,
            [7, 10],
            crown(leaves, CrownShape::Ball { radius: 3 }),
            5,
            vec![grass],
            grows(&[("forest", 40.0), ("plains", 1.5)]),
        ),
        (
            "load:pine",
            wood,
            [10, 15],
            crown(needles, pointed),
            4,
            vec![grass, frost, stone],
            grows(&[("tundra", 5.0), ("mountains", 4.0), ("forest", 4.0)]),
        ),
        (
            "load:cactus",
            cactus,
            [2, 4],
            None,
            6,
            vec![sand],
            grows(&[("desert", 2.0)]),
        ),
    ] {
        setup.tree(TreeDef {
            name: name.to_owned(),
            trunk,
            height,
            crown,
            spacing,
            on,
            grows,
        })?;
    }
    Ok(())
}
