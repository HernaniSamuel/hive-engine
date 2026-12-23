//! `hive-physics`, what moves through the voxel world and what it meets.
//!
//! This crate is layer 2: it reads the world through `hive-world` (contract 1
//! of `docs/ARCHITECTURE.md`) and depends on it and on `glam` alone. Its one
//! entry point is [`raycast`], which gives the first block a [`Ray`] meets as
//! a [`RayHit`] (ADR 0022). Games call it through `hive`, not this crate.
//!
//! # What it does
//!
//! - Walks a ray block by block and stops at the first block that is not air.
//!
//! # What it deliberately does not do
//!
//! - No collision yet, and no block that rays pass through.
//! - No batches of rays: one call, one ray.
//! - It keeps no state and writes nothing: a function of the world and the ray
//!   (ADR 0004, "pure physics"), so a server and its clients agree.
//! - It does not know which chunks are loaded: the caller says.
//!
//! # Invariants
//!
//! - The same world, loaded chunks and ray give the same result on native and
//!   web: the math is `f64` with `+ - * /`, `floor` and `sqrt` alone, which
//!   IEEE 754 makes exact (ADR 0010).
//! - Every ray ends: its reach is capped at 1024 blocks.

mod raycast;

pub use raycast::{Ray, RayHit, raycast};
