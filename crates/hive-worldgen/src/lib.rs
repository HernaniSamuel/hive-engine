//! `hive-worldgen`, world generation: how a chunk's blocks follow from a seed
//! and its position.
//!
//! This crate is layer 2 and depends on `hive-world` only. It fills a
//! [`hive_world::ChunkBlocks`], which its caller hands to
//! [`hive_world::World::replace_chunk`] (contract 1 of
//! `docs/ARCHITECTURE.md`). It follows ADRs 0018 and 0019. Entry point: build
//! a [`Generator`] from [`Stage`]s with [`Generator::with_stages`] and call
//! [`Generator::generate`] for each chunk.
//!
//! # What it does
//!
//! - [`Generator`]: an ordered list of stages run over one chunk.
//! - [`Stage`] and [`StageContext`]: a named step of generation, and what it
//!   sees: the chunk's position and two seeds of its own.
//!
//! # What it deliberately does not do
//!
//! - It holds no world and decides which chunks to make for nobody: the caller
//!   does both.
//! - It uses no thread, clock or file, and builds for the web like everything
//!   else.
//! - It has no terrain of its own yet.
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
//!   `mul_add`, `HashMap` and `HashSet`.
//! - A stage's seeds depend on the world's seed, the stage's name and, for
//!   [`StageContext::chunk_seed`], the position: adding, removing or
//!   reordering stages never changes another stage's seeds.
//! - A stage writes only the chunk it is given.

mod generator;
mod seed;
mod stage;

pub use generator::Generator;
pub use stage::{Stage, StageContext};
