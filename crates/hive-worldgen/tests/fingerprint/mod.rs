//! The chunks whose hashes are committed, and how one is hashed (ADR 0019).
//!
//! `tests/determinism.rs` checks them on native and
//! `examples/wasm_fingerprint.rs` compiles this same file to WebAssembly, so
//! both targets generate the same cases and compare against the same values.
//! A change of the generator's output changes these hashes on purpose: the
//! native test prints the new values, and the commit says why they changed. It
//! also raises [`hive_worldgen::GENERATOR_VERSION`], and [`HASHES_VERSION`]
//! with it.

use hive_world::{BlockId, BlockProperties, ChunkBlocks, ChunkPos, RegistryBuilder};
use hive_worldgen::{
    Biome, BiomeLayout, Biomes, Crown, CrownShape, Generator, HighGround, Land, Sea, TerrainDef,
    Tree, Trees, WorldGenDef,
};

/// The terrain settings of a case: a [`TerrainDef`] without its blocks.
struct Settings {
    base_height: f32,
    amplitude: f32,
    wavelength: f32,
    octaves: u8,
    roughness: f32,
    soil_depth: u8,
}

/// The sandbox's default settings (the plan of M6).
const HILLS: Settings = Settings {
    base_height: 64.0,
    amplitude: 56.0,
    wavelength: 160.0,
    octaves: 5,
    roughness: 0.5,
    soil_depth: 3,
};

/// A base and a wavelength that are not integers, and every octave.
const RUGGED: Settings = Settings {
    base_height: -10.5,
    amplitude: 30.0,
    wavelength: 97.3,
    octaves: 8,
    roughness: 0.7,
    soil_depth: 1,
};

/// The largest amplitude and soil, where a height takes the most bits of the
/// noise.
const MOUNTAINS: Settings = Settings {
    base_height: 0.0,
    amplitude: 4096.0,
    wavelength: 3000.5,
    octaves: 8,
    roughness: 0.6,
    soil_depth: 32,
};

/// The shortest wavelength: far out, the finest octave's cells reach 2^38.
const FINEST: Settings = Settings {
    base_height: 0.0,
    amplitude: 20.0,
    wavelength: 1.0,
    octaves: 8,
    roughness: 1.0,
    soil_depth: 3,
};

/// The blocks of every case, by id: a registry gives ids in declaration order.
pub(crate) const GRASS: u16 = 1;
const DIRT: u16 = 2;
pub(crate) const STONE: u16 = 3;
pub(crate) const SAND: u16 = 4;
const SANDSTONE: u16 = 5;
pub(crate) const SNOW: u16 = 6;
pub(crate) const FROST: u16 = 7;
pub(crate) const WOOD: u16 = 8;
pub(crate) const LEAVES: u16 = 9;
pub(crate) const NEEDLES: u16 = 10;
pub(crate) const CACTUS: u16 = 11;
pub(crate) const WATER: u16 = 12;

/// A biome of the cases: one of the table of the plan of M20.
struct BiomeSettings {
    name: &'static str,
    climate: [f32; 2],
    settings: Settings,
    surface: u16,
    soil: u16,
    /// The height, surface and soil of the high ground.
    high: Option<(f32, u16, u16)>,
}

/// The settings of a biome's land, each with three blocks of soil.
const fn shape(
    base_height: f32,
    amplitude: f32,
    wavelength: f32,
    octaves: u8,
    roughness: f32,
) -> Settings {
    Settings {
        base_height,
        amplitude,
        wavelength,
        octaves,
        roughness,
        soil_depth: 3,
    }
}

/// The four biomes of the plan of M20, in every case of biomes.
const BIOMES: [BiomeSettings; 4] = [
    BiomeSettings {
        name: "test:plains",
        climate: [0.55, 0.60],
        settings: shape(68.0, 10.0, 220.0, 4, 0.45),
        surface: GRASS,
        soil: DIRT,
        high: None,
    },
    BiomeSettings {
        name: "test:desert",
        climate: [0.85, 0.20],
        settings: shape(72.0, 16.0, 140.0, 3, 0.40),
        surface: SAND,
        soil: SANDSTONE,
        high: None,
    },
    BiomeSettings {
        name: "test:mountains",
        climate: [0.35, 0.35],
        settings: shape(150.0, 130.0, 420.0, 6, 0.50),
        surface: STONE,
        soil: STONE,
        high: Some((170.0, SNOW, SNOW)),
    },
    BiomeSettings {
        name: "test:tundra",
        climate: [0.12, 0.60],
        settings: shape(70.0, 14.0, 260.0, 4, 0.45),
        surface: FROST,
        soil: DIRT,
        high: None,
    },
];

/// A kind of tree of the cases.
struct TreeSettings {
    name: &'static str,
    trunk: u16,
    height: [u8; 2],
    crown: Option<(u16, CrownShape)>,
    spacing: u8,
    on: &'static [u16],
    grows: &'static [(&'static str, f32)],
}

/// The trees of the plan of M21, growing in the [`BIOMES`] (which have no
/// forest) densely enough to meet borders.
const TREES: [TreeSettings; 3] = [
    TreeSettings {
        name: "test:oak",
        trunk: WOOD,
        height: [7, 10],
        crown: Some((LEAVES, CrownShape::Ball { radius: 3 })),
        spacing: 5,
        on: &[GRASS],
        grows: &[("test:plains", 30.0)],
    },
    TreeSettings {
        name: "test:pine",
        trunk: WOOD,
        height: [10, 15],
        crown: Some((
            NEEDLES,
            CrownShape::Cone {
                radius: 3,
                height: 8,
            },
        )),
        spacing: 4,
        on: &[GRASS, FROST, STONE],
        grows: &[("test:tundra", 20.0), ("test:mountains", 10.0)],
    },
    TreeSettings {
        name: "test:cactus",
        trunk: CACTUS,
        height: [2, 4],
        crown: None,
        spacing: 6,
        on: &[SAND],
        grows: &[("test:desert", 20.0)],
    },
];

/// The land of a case.
enum CaseLand {
    Hills(Settings),
    /// The [`BIOMES`], in zones of the plan's size and blend.
    Biomes,
    /// The same with the [`TREES`] on them.
    Trees,
    /// The same with the sea of the sandbox (the plan of M22a), whose bed and
    /// beach are sand.
    Sea,
}

/// What a case's chunk holds, so that a case cannot come to pin another path
/// of the stage than the one it is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The surface crosses it: the noise decides its blocks.
    Surface,
    /// Above every column: all air.
    Sky,
    /// Below every column's soil: all rock.
    Deep,
    /// The surface of biomes crosses it, with each of these blocks, by id, on
    /// top of some column: a border, or a snow line.
    Mixed(&'static [u16]),
    /// Each of these blocks, by id, is in it: trees of those kinds.
    Trees(&'static [u16]),
    /// Part of a crown of these leaves reaches it over a side face, and no
    /// trunk block is in it.
    Border(u16),
    /// The same over one of its vertical edges, where four chunks meet.
    Corner(u16),
    /// Each of these blocks, by id, is in it: the water and the ground of the
    /// sea, and what grows by it.
    Sea(&'static [u16]),
}

/// One chunk and the hash it must have.
// The WebAssembly build reads neither the name nor the kind.
#[allow(dead_code)]
pub(crate) struct Case {
    pub(crate) name: &'static str,
    pub(crate) kind: Kind,
    seed: u64,
    land: CaseLand,
    chunk: [i64; 3],
    pub(crate) expected: u64,
}

const fn case(
    name: &'static str,
    kind: Kind,
    seed: u64,
    settings: Settings,
    chunk: [i64; 3],
    expected: u64,
) -> Case {
    Case {
        name,
        kind,
        seed,
        land: CaseLand::Hills(settings),
        chunk,
        expected,
    }
}

const fn biome_case(
    name: &'static str,
    kind: Kind,
    seed: u64,
    chunk: [i64; 3],
    expected: u64,
) -> Case {
    Case {
        name,
        kind,
        seed,
        land: CaseLand::Biomes,
        chunk,
        expected,
    }
}

const fn tree_case(
    name: &'static str,
    kind: Kind,
    seed: u64,
    chunk: [i64; 3],
    expected: u64,
) -> Case {
    Case {
        name,
        kind,
        seed,
        land: CaseLand::Trees,
        chunk,
        expected,
    }
}

const fn sea_case(
    name: &'static str,
    kind: Kind,
    seed: u64,
    chunk: [i64; 3],
    expected: u64,
) -> Case {
    Case {
        name,
        kind,
        seed,
        land: CaseLand::Sea,
        chunk,
        expected,
    }
}

/// The chunk of the block `i32::MIN` and that of `i32::MAX`, on any axis.
const I32_MIN: i64 = (i32::MIN / 32) as i64;
const I32_MAX: i64 = (i32::MAX / 32) as i64;
/// The first and the last chunk of the world.
const MIN: i64 = ChunkPos::MIN;
const MAX: i64 = ChunkPos::MAX;

/// The [`hive_worldgen::GENERATOR_VERSION`] the hashes of [`CASES`] are of.
///
/// **A change of a committed hash must raise both**: saves name the generator
/// that made them by that number. A new case leaves it as it is. No test can
/// see that a hash changed without it, so the review of the change checks.
// The WebAssembly build compares hashes only.
#[allow(dead_code)]
pub(crate) const HASHES_VERSION: u32 = 1;

/// Every case, in the order the WebAssembly check numbers them.
#[rustfmt::skip] // One case per line.
// The hashes are pasted as the native test prints them, without separators.
#[allow(clippy::unreadable_literal)]
pub(crate) const CASES: &[Case] = {
    use Kind::{Border, Corner, Deep, Mixed, Sea, Sky, Surface, Trees};
    &[
        case("hills", Surface, 7, HILLS, [0, 1, 0], 0x65a17d653e01a89e),
        case("hills at a negative position", Surface, 7, HILLS, [-3, 1, -5], 0x7813ba269bfef196),
        case("hills of another seed", Surface, 999, HILLS, [0, 1, 0], 0x365c58c2c7631854),
        case("rugged, the highest seed", Surface, u64::MAX, RUGGED, [2, -1, -7], 0x59879940dce63f65),
        case("mountains", Surface, 12_345, MOUNTAINS, [10, -23, -20], 0x2035b1109259d455),
        case("hills at the highest x and z", Surface, 7, HILLS, [I32_MAX, 2, I32_MAX], 0x8615ec54003ec594),
        case("hills at the lowest x and z", Surface, 0, HILLS, [I32_MIN, 1, I32_MIN], 0xf51c96342c7ad4ed),
        case("finest noise far out", Surface, 42, FINEST, [I32_MAX, 0, I32_MIN], 0xb6ec9df656c211d5),
        case("sky", Sky, 7, HILLS, [0, 4, 0], 0xeb05052ea5b62325),
        case("the highest i32 chunk", Sky, 7, HILLS, [0, I32_MAX, 0], 0xeb05052ea5b62325),
        case("deep", Deep, 7, HILLS, [0, -1, 0], 0x6f2b1c315cc02325),
        case("the lowest i32 chunk", Deep, 7, HILLS, [I32_MIN, I32_MIN, I32_MAX], 0x6f2b1c315cc02325),
        // Beyond `i32` (ADR 0024). Blocks near 2^35, where `f64` is still
        // exact, and at the ends of the world, where it is not.
        case("hills beyond i32", Surface, 7, HILLS, [1 << 30, 2, -(1 << 30)], 0x73fa9fe748a36ebf),
        case("rugged beyond i32", Surface, 7, RUGGED, [-(1 << 45) - 3, -1, (1 << 40) + 7], 0x1f635c755af05516),
        case("finest noise at the ends of the world", Surface, 42, FINEST, [MAX, 0, MIN], 0x9274e6d6b4fdd325),
        case("the last chunk of the world", Sky, 7, HILLS, [MAX, MAX, MAX], 0xeb05052ea5b62325),
        case("the first chunk of the world", Deep, 7, HILLS, [MIN, MIN, MIN], 0x6f2b1c315cc02325),
        // Biomes (ADRs 0049 and 0050): borders of desert, mountains and tundra
        // with plains, a snow line, negative and far positions.
        biome_case("a border of desert and plains", Mixed(&[GRASS, SAND]), 7, [-200, 2, -140], 0x33ea54ac16e02c9d),
        biome_case("a snow line", Mixed(&[STONE, SNOW]), 7, [-200, 5, -116], 0xf0889e11569cbf56),
        biome_case("mountains meeting plains", Mixed(&[GRASS, STONE]), 7, [-600, 3, -585], 0x4c0935f07a3b81ef),
        biome_case("a border beyond i32", Mixed(&[GRASS, FROST]), 7, [1 << 30, 2, 1_073_741_923], 0x4b8ffa413150d886),
        // Trees (ADRs 0051 and 0052).
        tree_case("a border through a crown", Border(NEEDLES), 7, [2, 2, 1], 0x8fa8f706fb401321),
        tree_case("a crown over a corner of four chunks", Corner(LEAVES), 7, [-594, 4, -586], 0x4534f425baaaa035),
        tree_case("oaks at a negative position", Trees(&[WOOD, LEAVES]), 7, [-600, 3, -586], 0x80931ee825478e17),
        tree_case("pines beyond i32", Trees(&[WOOD, NEEDLES]), 7, [1 << 30, 5, -(1 << 30)], 0x72cc97cb06e46fed),
        tree_case("cacti", Trees(&[CACTUS]), 7, [-200, 2, -140], 0xd1ef8d9613403657),
        // The sea (ADRs 0053 and 0054): a shore with its beach, the open sea,
        // cacti on a beach by the water, negative and far positions.
        sea_case("a shore", Sea(&[WATER, SAND, GRASS]), 7, [92, 1, -147], 0x234c9ad132830ae8),
        sea_case("the open sea", Sea(&[WATER, SAND]), 7, [-125, 1, -150], 0xfb8813f86973e06a),
        sea_case("cacti by the water", Sea(&[WATER, SAND, CACTUS]), 7, [66, 1, -217], 0x2a4f6d03cb77e23a),
        sea_case("a shore at a negative position", Sea(&[WATER, SAND]), 7, [-523, 1, -716], 0xde38aae340e02fc5),
        sea_case("a shore beyond i32", Sea(&[WATER, SAND]), 7, [1_073_741_931, 1, -1_073_741_964], 0x9c352149126905aa),
    ]
};

/// The sea of the sandbox (the plan of M22a), whose bed and beach are `sand`.
fn sandbox_sea(water: BlockId, sand: BlockId) -> Sea {
    Sea {
        level: 62.0,
        share: 0.4,
        size: 3000.0,
        coast: 160.0,
        depth: 30.0,
        beach_height: 2,
        water,
        floor: sand,
        beach: sand,
    }
}

impl Case {
    /// What the case generates: the definition and the chunk's position, and
    /// the ids of grass and stone, the surface and rock of the hills.
    pub(crate) fn request(&self) -> (WorldGenDef, ChunkPos, BlockId, BlockId) {
        let mut builder = RegistryBuilder::new();
        let ids = [
            "test:grass",
            "test:dirt",
            "test:stone",
            "test:sand",
            "test:sandstone",
            "test:snow",
            "test:frost",
            "test:wood",
            "test:leaves",
            "test:needles",
            "test:cactus",
            "test:water",
        ]
        .map(|name| {
            let properties = BlockProperties {
                color: [0.5; 3],
                opaque: true,
                textures: None,
            };
            builder.register(name, properties).expect("a new name")
        });
        let block = |id: u16| ids[usize::from(id - 1)];
        let terrain = |settings: &Settings, surface, soil| TerrainDef {
            base_height: settings.base_height,
            amplitude: settings.amplitude,
            wavelength: settings.wavelength,
            octaves: settings.octaves,
            roughness: settings.roughness,
            soil_depth: settings.soil_depth,
            surface: block(surface),
            soil: block(soil),
            rock: block(STONE),
        };
        let land = match &self.land {
            CaseLand::Hills(settings) => Land::Hills(terrain(settings, GRASS, DIRT)),
            CaseLand::Biomes | CaseLand::Trees | CaseLand::Sea => {
                let biomes = Biomes::new(
                    BIOMES
                        .iter()
                        .map(|biome| Biome {
                            name: biome.name.to_owned(),
                            temperature: biome.climate[0],
                            humidity: biome.climate[1],
                            land: terrain(&biome.settings, biome.surface, biome.soil),
                            high: biome.high.map(|(from, surface, soil)| HighGround {
                                from,
                                surface: block(surface),
                                soil: block(soil),
                            }),
                        })
                        .collect(),
                );
                let trees = if matches!(self.land, CaseLand::Trees | CaseLand::Sea) {
                    TREES
                        .iter()
                        .map(|tree| Tree {
                            name: tree.name.to_owned(),
                            trunk: block(tree.trunk),
                            height: tree.height,
                            crown: tree.crown.map(|(leaves, shape)| Crown {
                                leaves: block(leaves),
                                shape,
                            }),
                            spacing: tree.spacing,
                            on: tree.on.iter().map(|&id| block(id)).collect(),
                            grows: tree
                                .grows
                                .iter()
                                .map(|&(biome, density)| (biome.to_owned(), density))
                                .collect(),
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let trees = Trees::new(trees, &biomes);
                Land::Biomes {
                    layout: BiomeLayout {
                        size: 1024.0,
                        blend: 0.12,
                        trees: 1.0,
                        sea: matches!(self.land, CaseLand::Sea)
                            .then(|| sandbox_sea(block(WATER), block(SAND))),
                    },
                    biomes,
                    trees,
                }
            }
        };
        let def = WorldGenDef {
            seed: self.seed,
            land,
        };
        let [x, y, z] = self.chunk;
        let pos = ChunkPos::new(x, y, z).expect("a case's chunk is in range");
        (def, pos, block(GRASS), block(STONE))
    }

    /// The case's chunk, and the ids of grass and stone.
    pub(crate) fn generate(&self) -> (ChunkBlocks, BlockId, BlockId) {
        let (def, pos, surface, rock) = self.request();
        let mut blocks = ChunkBlocks::new();
        Generator::new(&def)
            .generate(pos, &mut blocks)
            .expect("the engine's stages never fail");
        (blocks, surface, rock)
    }
}

/// FNV-1a, 64 bits, over every block's id as two little-endian bytes, in
/// storage order. Written here because it must not change with anything in the
/// crate under test.
pub(crate) fn hash(blocks: &ChunkBlocks) -> u64 {
    blocks
        .blocks()
        .flat_map(|(_, id)| (id.index() as u16).to_le_bytes())
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        })
}
