//! `hive-persistence`, the save format: a world's edited chunks, the engine's
//! parameters and the game's own state as a set of small, versioned files, and
//! back (ADRs 0030, 0031, 0032).
//!
//! This crate is layer 2. It depends on `hive-world` only, and implements no
//! contract of `docs/ARCHITECTURE.md` by itself: it is what `hive` uses to
//! save. Entry points: [`Save::new`] or [`Save::open`], then [`Save::terrain`],
//! [`Save::set_chunk`], [`Save::set_state`] and [`Save::take_changes`].
//!
//! # What it does not do
//!
//! - No input or output, clock, thread or `unsafe`: files are names and bytes.
//!   `hive-platform` stores them, so a dedicated server and tests use this
//!   crate as the window does.
//! - It does not generate terrain, and does not know what a setting means: a
//!   [`TerrainRecord`] is what tells one terrain's edits from another's.
//! - It does not read parts of a save on demand: everything is read when it
//!   opens and stays in memory, encoded.
//!
//! # The format, version 1
//!
//! All integers are little-endian; a string is a `u16` length and UTF-8; a
//! varint is LEB128 of a `u32`. A file is `HIVE`, a kind (`u8`: 0 world, 1
//! region), the version (`u16`), then records: a tag (`u8`), a length
//! (`u32`), the CRC-32 (IEEE) of tag and payload (`u32`) and the payload. The
//! last record is `END` (0), holding the number of records before it (`u32`),
//! which shows a cut file.
//!
//! | File | Record | Payload |
//! |---|---|---|
//! | world | `STATE` 1 | the game's bytes; exactly one, first |
//! | world | `PARAM` 2 | name, `f32`; in name order |
//! | region | `REGION` 16 | terrain `u32`, x, y, z `i64` (chunk coordinates divided by 16, floored); first |
//! | region | `TERRAIN` 19 | generator `u32`, seed `u64`, count `u16`, then for each setting, in name order, its name, kind `u8` (0 `f32`, 1 `u32`, 2 block name) and value; second, and absent for terrain 0 |
//! | region | `NAMES` 17 | count `u16`, strings; next |
//! | region | `CHUNK` 18 | index in the region `u16` (x + 16 z + 256 y), palette count `u16`, that many `u16` into `NAMES`, then runs: palette index varint, length varint, at least 1; in index order |
//!
//! The blocks of a chunk run x fastest, then z, then y, whatever
//! [`Chunk::blocks`](hive_world::Chunk::blocks) does. The files are
//! `world.hive` and `region.<terrain>.<x>.<y>.<z>.hive`.
//!
//! # Invariants
//!
//! - Every file stands alone: any subset of a save's files opens.
//! - [`Save::open`] checks everything, so decoding a chunk cannot fail. It
//!   never panics on bad bytes, and allocates by no length it has not checked
//!   against the file.
//! - The same calls give the same bytes on every platform: ordered maps only.
//! - A block is a name in a file, never a run-time id.
//! - Released versions of the format stay readable; `tests/saves/` holds a
//!   save of each.

mod chunk;
mod error;
mod format;
mod load;
mod save;
mod terrain;

pub use chunk::EncodedChunk;
pub use error::SaveError;
pub use save::{Save, SaveFile};
pub use terrain::{Setting, TerrainId, TerrainRecord};
