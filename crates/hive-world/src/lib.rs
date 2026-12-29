//! `hive-world`, the data every system reads about the world: where a block
//! is, what it is, and the chunks that hold it.
//!
//! This crate is layer 1 and implements contract 1 of `docs/ARCHITECTURE.md`
//! (world access) with ADRs 0012 and 0013. It depends on `glam` and on no
//! HIVE crate. Entry points: build a [`BlockRegistry`] with a
//! [`RegistryBuilder`], make a [`World`] from it, and write and read blocks by
//! [`WorldPos`]; readers that work per chunk use [`World::chunks`] and
//! [`Chunk::version`], code that makes whole chunks fills a [`ChunkBlocks`]
//! for [`World::replace_chunk`], a whole region is written with a [`Fill`]
//! through [`World::fill`], and code that works on chunks elsewhere takes them
//! with [`World::share_chunk`].
//!
//! # What it does
//!
//! - [`WorldPos`], [`ChunkPos`] and [`LocalPos`]: one type per coordinate
//!   space, with the conversions between them ([`WorldPos::chunk`],
//!   [`WorldPos::local`], [`ChunkPos::origin`], [`ChunkPos::block`]). Chunks
//!   are cubes of [`CHUNK_SIZE`] blocks.
//! - [`Face`]: the six faces of a block or a chunk, which meshes and border
//!   versions are named by.
//! - [`is_valid_name`]: the one rule for `namespace:name` identifiers (blocks,
//!   actions, parameters).
//! - [`RegistryBuilder`] and [`BlockRegistry`]: the blocks a game declares, by
//!   name, in order; [`RegistryBuilder::build`] freezes them (ADR 0012). Each
//!   block gets a [`BlockId`] assigned at run time, with its
//!   [`BlockProperties`]. `hive:air` is always [`BlockId::AIR`], and the `hive`
//!   namespace is reserved for the engine.
//! - Textures by name (ADR 0016): [`RegistryBuilder::register_texture`] gives a
//!   [`TextureId`], at most [`MAX_TEXTURES`], which [`BlockTextures`] names per
//!   face in a block's properties. Textures have their own names.
//! - [`Chunk`]: [`CHUNK_SIZE`]³ blocks, read-only outside the crate, with the
//!   version of its last change and, per [`Face`], of the last change to the
//!   border of blocks touching it ([`Chunk::border_version`], ADR 0023).
//! - [`ChunkBlocks`]: the blocks of a chunk without a version, which other
//!   crates may write and reuse. A chunk of a single block is stored as that
//!   one id ([`ChunkBlocks::compact`], [`Chunk::uniform`]).
//! - Blocks as bytes for another copy of the program (ADR 0043):
//!   [`BlockId::to_bits`], [`ChunkBlocks::encode`], [`Chunk::encode`] and
//!   [`Chunk::encode_border`], with their `decode`. An array of blocks goes as
//!   runs of equal ids, unless it has too many. They are no format: saves are
//!   `hive-persistence`'s.
//! - [`World`]: the chunks of a game, made by the first non-air write into
//!   them, read and written by position (one block or a batch), or replaced a
//!   whole chunk at a time. One counter
//!   versions the changes: each call that changes a block stamps the chunks it
//!   changed, so a reader finds what changed since it last looked by comparing
//!   versions (ADR 0013). Single-block change events are not here yet.
//! - Regions (ADR 0045): a [`Fill`] is a [`Shape`] (a box or a ball), the block
//!   to write and [`Over`] which blocks. [`Fill::chunks`] names the chunks it
//!   touches, [`World::fill`] writes its part in the chunks given as one
//!   change, and [`Fill::apply`] does so to blocks that are in no world.
//! - Chunks move out whole: [`World::share_chunk`] gives one without copying
//!   and [`World::remove_chunk`] takes one out.
//!
//! # What it deliberately does not do
//!
//! - It knows nothing of meshes, the GPU, files or threads: it is data, and
//!   builds for the web like everything else.
//! - It never holds a picture: a texture is a name here, and `hive-assets`
//!   reads the images.
//! - It uses no `HashMap` or other randomly ordered container where order can
//!   be seen: the same writes give the same world on every platform (ADR 0004).
//!
//! # Invariants
//!
//! - Every `i64` is a valid [`WorldPos`] coordinate; the world is unbounded on
//!   every axis within them.
//! - A [`ChunkPos`] only holds coordinates in `ChunkPos::MIN..=ChunkPos::MAX`,
//!   the chunks that contain an `i64` block, so no conversion between spaces
//!   can overflow.
//! - A [`LocalPos`] only holds coordinates in `0..32`.
//! - Chunk storage is private to [`ChunkBlocks`], which a [`Chunk`] holds:
//!   nothing outside it depends on the array's layout, so it can become a
//!   palette or a tree (contract 1).
//! - Chunk versions are above 0 and no two changes of one world share one,
//!   even for the same chunk; reading a missing chunk gives air, and a chunk
//!   is never made by writing air.
//! - A border version is at most the chunk's version, and 0 only while that
//!   layer has been air since the chunk was made block by block.
//! - A chunk someone else holds never changes: a write to it goes to a copy
//!   that takes its place in the world.
//! - A write with an id the world's registry did not give is refused, and a
//!   batch or a whole chunk containing one writes nothing. Restoring a chunk
//!   that holds one panics.
//! - Only a registry gives a new [`BlockId`] or a [`TextureId`];
//!   [`BlockId::from_bits`] restores one that was sent within the program. Ids
//!   follow declaration order, and a [`BlockRegistry`] never changes. A [`World`] can
//!   be given another one that keeps every id and name it had and may add
//!   some ([`World::replace_registry`], ADR 0036).

mod chunk;
mod coords;
mod face;
mod fill;
mod name;
mod registry;
mod world;

pub use chunk::{Chunk, ChunkBlocks};
pub use coords::{CHUNK_SIZE, ChunkPos, LocalPos, WorldPos};
pub use face::Face;
pub use fill::{Fill, Over, Shape};
pub use name::is_valid_name;
pub use registry::{
    BlockId, BlockProperties, BlockRegistry, BlockTextures, MAX_TEXTURES, RegistryBuilder,
    RegistryError, TextureId,
};
pub use world::{World, WorldError};
