//! `hive-physics`, what moves through the voxel world and what it meets.
//!
//! This crate is layer 2: it reads the world through `hive-world` (contract 1
//! of `docs/ARCHITECTURE.md`) and depends on it and on `glam` alone. Its two
//! entry points are [`raycast`], which gives the first block a [`Ray`] meets as
//! a [`RayHit`] (ADR 0022), and [`move_box`], which moves an upright box as
//! far as the blocks let it, as a [`BoxMove`] asks, and gives a [`Moved`]
//! (ADR 0026). Games call them through `hive`, not this crate.
//!
//! # What it does
//!
//! - Walks a ray block by block and stops at the first block that is not air.
//! - Sweeps a box along y, then x, then z, stopping each axis at the first
//!   layer of blocks in the way, so that it slides along walls and skips none.
//!
//! # What it deliberately does not do
//!
//! - No gravity, jumping or speeds, and no state of a body: the game's.
//! - No block that rays or boxes pass through: every block that is not air is
//!   solid. No climbing a step, and no collision between boxes.
//! - No batches: one call, one ray or one box.
//! - It keeps no state and writes nothing to the world: a function of the
//!   world and the request (ADR 0004, "pure physics"), so a server and its
//!   clients agree.
//! - It does not know which chunks are loaded: the caller says.
//!
//! # Invariants
//!
//! - The same world, loaded chunks and request give the same result on native
//!   and web: the math is `f64` with `+ - * /`, `floor`, `ceil` and `sqrt`
//!   alone, which IEEE 754 makes exact (ADR 0010).
//! - Every ray and every move ends: a reach, and a motion on each axis, are
//!   capped at 1024 blocks.
//! - A box that starts free of blocks ends free of them.

mod boxes;
mod raycast;

pub use boxes::{BoxMove, MoveStart, Moved, move_box};
pub use raycast::{Ray, RayHit, raycast};
