//! `hive-world`, the data every system reads about the world: where a block
//! is, and what a name may look like.
//!
//! This crate is layer 1 and will implement contract 1 of
//! `docs/ARCHITECTURE.md` (world access) with ADRs 0012 and 0013. It depends
//! on `glam` and on no HIVE crate. Today it holds the coordinate types, the
//! name rule and the block registry; chunks and the world itself arrive in the
//! next steps of M3 and are documented here as they do.
//!
//! # What it does
//!
//! - [`WorldPos`], [`ChunkPos`] and [`LocalPos`]: one type per coordinate
//!   space, with the conversions between them ([`WorldPos::chunk`],
//!   [`WorldPos::local`], [`ChunkPos::origin`], [`ChunkPos::block`]). Chunks
//!   are cubes of [`CHUNK_SIZE`] blocks.
//! - [`is_valid_name`]: the one rule for `namespace:name` identifiers (blocks,
//!   actions, parameters).
//! - [`RegistryBuilder`] and [`BlockRegistry`]: the blocks a game declares, by
//!   name, in order; [`RegistryBuilder::build`] freezes them (ADR 0012). Each
//!   block gets a [`BlockId`] assigned at run time, with its
//!   [`BlockProperties`]. `hive:air` is always [`BlockId::AIR`], and the `hive`
//!   namespace is reserved for it.
//!
//! # What it deliberately does not do
//!
//! - It knows nothing of meshes, the GPU, files or threads: it is data, and
//!   builds for the web like everything else.
//! - It uses no `HashMap` or other randomly ordered container where order can
//!   be seen: the same writes give the same world on every platform (ADR 0004).
//!
//! # Invariants
//!
//! - Every `i32` is a valid [`WorldPos`] coordinate; the world is unbounded on
//!   every axis within them.
//! - A [`ChunkPos`] only holds coordinates in `ChunkPos::MIN..=ChunkPos::MAX`,
//!   the chunks that contain an `i32` block, so no conversion between spaces
//!   can overflow.
//! - A [`LocalPos`] only holds coordinates in `0..32`.
//! - Only a registry makes a [`BlockId`]; ids follow declaration order, and a
//!   [`BlockRegistry`] never changes.

mod coords;
mod name;
mod registry;

pub use coords::{CHUNK_SIZE, ChunkPos, LocalPos, WorldPos};
pub use name::is_valid_name;
pub use registry::{BlockId, BlockProperties, BlockRegistry, RegistryBuilder, RegistryError};
