//! `hive-worldgen`, world generation: how a chunk's blocks follow from a seed
//! and its position.
//!
//! This crate is layer 2 and depends on `hive-world` only. It fills a
//! [`hive_world::ChunkBlocks`], which its caller hands to
//! [`hive_world::World::replace_chunk`] (contract 1 of
//! `docs/ARCHITECTURE.md`). It follows ADRs 0019 and 0021. Entry point: build
//! a [`Generator`] from a [`WorldGenDef`] with [`Generator::new`], or from
//! [`Stage`]s of its own with [`Generator::with_stages`], and call
//! [`Generator::generate`] for each chunk.
//!
//! # What it does
//!
//! - [`Generator`]: an ordered list of stages run over one chunk.
//! - [`WorldGenDef`] and [`TerrainDef`]: the seed and the settings of the
//!   engine's stages, as plain data.
//! - The stage `hive:terrain`: hills from gradient noise, a surface block over
//!   soil over rock.
//! - [`Stage`] and [`StageContext`]: a named step of generation, and what it
//!   sees: the chunk's position and two seeds of its own.
//!
//! # What it deliberately does not do
//!
//! - It holds no world and decides which chunks to make for nobody: the caller
//!   does both.
//! - It uses no thread, clock or file, and builds for the web like everything
//!   else.
//! - Its terrain is a heightmap, one height per column: no overhangs, caves,
//!   ores, structures, biomes or water.
//!
//! # Invariants
//!
//! - The same stages, world seed and position give the same blocks on native
//!   and web. The seeds and hashes are this crate's own code (FNV-1a and
//!   `SplitMix64`); floats use only operations that are exact under IEEE 754
//!   (`+ - * /`, `sqrt`, `floor`, `ceil`, `round`, `trunc`, `abs`, `min`,
//!   `max`, `clamp` and conversions), and no container is randomly ordered.
//!   The crate's `clippy.toml` refuses the platform-dependent float functions
//!   (trigonometry, exponentials, logarithms, powers, `cbrt`, `hypot`),
//!   `mul_add`, `HashMap` and `HashSet`. Hashes of fixed chunks, committed in
//!   `tests/fingerprint/mod.rs`, are checked on native by
//!   `tests/determinism.rs` and in WebAssembly by the gate `worldgen-wasm`.
//! - A stage's seeds depend on the world's seed, the stage's name and, for
//!   [`StageContext::chunk_seed`], the position: adding, removing or
//!   reordering stages never changes another stage's seeds.
//! - A stage writes only the chunk it is given.

mod generator;
mod noise;
mod seed;
mod stage;
mod terrain;

pub use generator::{Generator, WorldGenDef};
pub use stage::{Stage, StageContext};
pub use terrain::TerrainDef;
