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
use hive_worldgen::{Generator, TerrainDef, WorldGenDef};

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
}

/// One chunk and the hash it must have.
// The WebAssembly build reads neither the name nor the kind.
#[allow(dead_code)]
pub(crate) struct Case {
    pub(crate) name: &'static str,
    pub(crate) kind: Kind,
    seed: u64,
    settings: Settings,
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
        settings,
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
    use Kind::{Deep, Sky, Surface};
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
    ]
};

impl Case {
    /// What the case generates: the definition and the chunk's position, and
    /// the id its settings give the surface and rock.
    pub(crate) fn request(&self) -> (WorldGenDef, ChunkPos, BlockId, BlockId) {
        // The ids are 1, 2 and 3: a registry gives them in declaration order.
        let mut builder = RegistryBuilder::new();
        let [surface, soil, rock] = ["test:grass", "test:dirt", "test:stone"].map(|name| {
            let properties = BlockProperties {
                color: [0.5; 3],
                opaque: true,
                textures: None,
            };
            builder.register(name, properties).expect("a new name")
        });
        let settings = &self.settings;
        let def = WorldGenDef {
            seed: self.seed,
            terrain: TerrainDef {
                base_height: settings.base_height,
                amplitude: settings.amplitude,
                wavelength: settings.wavelength,
                octaves: settings.octaves,
                roughness: settings.roughness,
                soil_depth: settings.soil_depth,
                surface,
                soil,
                rock,
            },
        };
        let [x, y, z] = self.chunk;
        let pos = ChunkPos::new(x, y, z).expect("a case's chunk is in range");
        (def, pos, surface, rock)
    }

    /// The case's chunk, and the id its settings give the surface and rock.
    pub(crate) fn generate(&self) -> (ChunkBlocks, BlockId, BlockId) {
        let (def, pos, surface, rock) = self.request();
        let mut blocks = ChunkBlocks::new();
        Generator::new(&def).generate(pos, &mut blocks);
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
