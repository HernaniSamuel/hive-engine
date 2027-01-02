//! `hive-worldgen`, world generation: how a chunk's blocks follow from a seed
//! and its position.
//!
//! This crate is layer 2 and depends on `hive-world` and on `hive-noise`, whose
//! noise and seeds games may use too (ADR 0058). It fills a
//! [`hive_world::ChunkBlocks`], which its caller hands to
//! [`hive_world::World::replace_chunk`] (contract 1 of
//! `docs/ARCHITECTURE.md`). It follows ADRs 0019, 0025, 0049 to 0055, 0059
//! and 0060.
//! Entry point: build a [`Generator`] from a [`WorldGenDef`] with [`Generator::new`],
//! or with a game's [`Stage`]s among the engine's with
//! [`Generator::with_game_stages`], and call [`Generator::generate`] for each
//! chunk. [`GENERATOR_VERSION`] names what the engine's stages give.
//!
//! # What it does
//!
//! - [`Generator`]: an ordered list of stages run over one chunk.
//! - [`WorldGenDef`], [`Land`], [`TerrainDef`], [`BiomeLayout`], [`Sea`],
//!   [`Biomes`] and [`Trees`]: the seed and the settings of the engine's stages, as plain
//!   data. [`Land::Empty`] has none of those stages: a world of a game's alone.
//! - The stage `hive:terrain`, of [`Land::Hills`]: hills from gradient noise,
//!   a surface block over soil over rock.
//! - The stage `hive:biomes`, of [`Land::Biomes`]: noise gives each column a
//!   temperature and a humidity, the nearest biome's climate gives its blocks,
//!   and its height is the mean of those of the biomes near in climate, so
//!   that it never jumps (ADR 0050).
//! - The sea of a world of biomes ([`BiomeLayout::sea`]), if it has one: a
//!   third field of noise pulls the land down to the sea's level near the
//!   shore and below it at sea, water stands over ground below the level up to
//!   it, and the bed and the beaches have blocks of their own (ADRs 0053 and
//!   0054).
//! - The stage `hive:trees`, after `hive:biomes` and only where there are
//!   trees: each column is tried for a tree by its kinds' densities, a tree
//!   gives way to a stronger one too near, and each chunk writes the part of
//!   the trunks and crowns of the trees around that falls inside it, over air
//!   only, so that no block of the land is replaced (ADRs 0051 and 0052).
//! - [`Ground`]: the height, biome, water and top block of one column of the
//!   land. A stage asks for it, or for a whole chunk column's
//!   ([`ChunkGround`]), with [`StageContext::ground`] and
//!   [`StageContext::chunk_ground`], and so do the engine's trees: the parts of
//!   the land do not read each other's inside (ADR 0055). [`LandView`] asks the
//!   same for who cannot borrow the context. Outside a stage,
//!   [`Generator::ground`] says it without making a chunk, but of the engine's
//!   land alone, without what stages made of its shape.
//! - The map of a stage ([`Stage::map`], ADR 0059), for what one chunk cannot
//!   decide alone: square regions of bytes that only the stage reads, each
//!   planned whole over the land ([`MapContext`], [`MapLand`]) when a chunk
//!   first needs it, and read with [`StageContext::map`].
//! - The shape of the ground ([`Stage::shape`], [`Shape`], ADR 0060): before the
//!   land is laid, each stage that declares it may give the block columns of a
//!   chunk column another height, within its limit, and another top block, over
//!   what the stages before it left ([`ShapeContext`], [`ShapeLand`]). The land
//!   is laid on the result, its soil, rock and sea too, and every stage and the
//!   trees are told that ground, so blocks and answers cannot differ.
//! - It keeps the heights and biomes of the last 1024 chunk columns it worked
//!   out (about 5 MB a generator), which the chunks stacked over one another
//!   share, and, with trees, the candidates and trees of up to 2048 chunk
//!   columns (at most 17 MB), which the chunks near them share. With maps it
//!   keeps the last 4096 regions, at most 64 MiB, and with stages that shape
//!   the ground what they made of the last 2048 chunk columns, at most 16 MB.
//!   [`Generator::forget_columns`] frees them.
//! - [`Stage`] and [`StageContext`]: a named step of generation, and what it
//!   sees: the chunk's position, two seeds of its own, the land's ground and
//!   its map. One that fails gives a [`StageError`], and the chunk is not made.
//! - [`GENERATOR_VERSION`]: the version of the engine's stages' output, which
//!   a save keeps with the terrain its edits were made on.
//!
//! - [`WorldGenDef::encode`] and [`WorldGenDef::decode`] send a definition to
//!   another copy of the program, where the same chunks are generated from it
//!   (ADR 0043).
//!
//! # What it deliberately does not do
//!
//! - It holds no world and decides which chunks to make for nobody: the caller
//!   does both.
//! - The ground a stage is told is the land's, as it was shaped: it does not
//!   have the blocks other stages wrote. A map, and [`Generator::ground`], know
//!   the land alone.
//! - It uses no thread, clock or file, and builds for the web like everything
//!   else.
//! - Its terrain is a heightmap, one height per column: no overhangs, caves,
//!   ores, rivers or structures other than trees, which stand on it. Its water
//!   is a block like any other: nothing flows.
//!
//! # Invariants
//!
//! - The same stages, world seed and position give the same blocks on native
//!   and web. The noise and the mixing of seeds are `hive-noise`'s; floats use
//!   only operations that are exact under IEEE 754 (`+ - * /`, `sqrt`,
//!   `floor`, `ceil`, `round`, `trunc`, `abs`, `min`, `max`, `clamp` and
//!   conversions), and no container is randomly ordered.
//!   The crate's `clippy.toml` refuses the platform-dependent float functions
//!   (trigonometry, exponentials, logarithms, powers, `cbrt`, `hypot`),
//!   `mul_add`, `HashMap` and `HashSet`. Hashes of fixed chunks, committed in
//!   `tests/fingerprint/mod.rs`, are checked on native by
//!   `tests/determinism.rs` and in WebAssembly by the gate `worldgen-wasm`.
//! - A stage's seeds depend on the world's seed, the stage's name and, for
//!   [`StageContext::chunk_seed`], the position: adding, removing or
//!   reordering stages never changes another stage's seeds.
//! - In a world of biomes a column of the land is a function of its x and z
//!   alone, and the noise of a biome's land is seeded by its name: the order
//!   biomes are given in changes nothing, and a new one changes only the columns
//!   whose climate is near its own (ADR 0050). The sea moves no biome, and land beyond its
//!   coast and above its level keeps its blocks, bit for bit (ADR 0053).
//! - A stage writes only the chunk it is given. What crosses a border, a tree,
//!   has a start and a reach: each chunk finds every start that reaches it,
//!   from the definition alone, and no two trunks are nearer than the larger
//!   of their spacings (ADR 0051).
//! - A chunk's blocks do not depend on what was generated before it, on which
//!   generator of the same definition made it, or on the thread: what a
//!   generator keeps changes the time and never the blocks.
//! - A region of a map, and the shape of a chunk column, follow from the
//!   definition and their place alone. Making a region reads no other, and
//!   making a shape reads regions and no other shape, so threads that wait for
//!   one never wait for each other.

mod atlas;
mod biomes;
mod columns;
mod generator;
mod land;
mod sea;
mod seed;
mod stage;
mod terrain;
mod trees;

pub use biomes::{Biome, BiomeLayout, Biomes, HighGround};
pub use generator::{Generator, Land, WorldGenDef};
pub use land::{ChunkGround, Ground, Shape};
pub use sea::Sea;
pub use stage::{
    LandView, MapContext, MapLand, ShapeContext, ShapeLand, Stage, StageContext, StageError,
};
pub use terrain::TerrainDef;
pub use trees::{Crown, CrownShape, Tree, Trees};

/// The version of what the engine's stages generate: a save records it with
/// each edited terrain (ADRs 0030 and 0031), so that edits made on the output
/// of another version can be reported.
///
/// **Raise it whenever an existing definition gives other blocks** (ADR 0030),
/// any definition at all. A changed hash in `tests/fingerprint/mod.rs` is one
/// sure sign of that, but unchanged hashes do not prove the output is the
/// same: they cover only a few definitions and chunks. Only refactors and
/// speed-ups that keep the output leave it as it is. It says nothing of a
/// game's own [`Stage`]s.
pub const GENERATOR_VERSION: u32 = 1;
