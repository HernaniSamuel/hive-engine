//! `hive-noise`, noise and seeds that give the same bits on every platform.
//!
//! This crate is layer 0 and depends on nothing. It is a *library for games*
//! (ADR 0058): besides `hive-worldgen`, which makes the engine's land with it,
//! a game may compile it into itself, as a module too, and use it in its
//! stages of generation. It implements no contract of `docs/ARCHITECTURE.md`.
//! Entry points: [`named_seed`], [`Fractal::new`] and [`Fractal::sample`].
//!
//! ```
//! use hive_noise::{Fractal, named_seed};
//!
//! // Two noises of one stage, which have nothing in common but its seed.
//! let stage_seed = 7;
//! let height = Fractal::new(named_seed(stage_seed, "height"), 160.0, 5, 0.5);
//! let color = Fractal::new(named_seed(stage_seed, "color"), 40.0, 2, 0.5);
//! // The column of blocks at x = 100, z = -20.
//! assert!((-1.0..=1.0).contains(&height.sample(100.0, -20.0)));
//! assert_ne!(height.sample(100.0, -20.0), color.sample(100.0, -20.0));
//! ```
//!
//! # What it does
//!
//! - [`Fractal`]: smooth noise over a plane, in -1..=1, summed over octaves.
//! - [`named_seed`]: a seed from another and a name, so that each use of
//!   chance has its own and adding one changes no other.
//! - [`mix`]: a seed from any number, to mix in a position or an index.
//!
//! # What it deliberately does not do
//!
//! - It knows nothing of blocks, chunks or worlds: what a value means is the
//!   caller's.
//! - It has no noise in three dimensions: the milestone of caves, the first to
//!   need it, adds it.
//! - It keeps no value: a caller that needs one twice stores it.
//!
//! # Invariants
//!
//! - The same arguments give the same bits on native and web. Seeds are
//!   integers, and floats use only operations that are exact under IEEE 754
//!   (ADR 0019); the crate's `clippy.toml`, the same as `hive-worldgen`'s,
//!   refuses the others. Hashes of fixed grids of values, committed in
//!   `tests/fingerprint/mod.rs`, are checked on native by
//!   `tests/determinism.rs` and in WebAssembly by the gate `worldgen-wasm`.
//! - **The output is a promise to games** (ADR 0058). Another value for the
//!   same arguments moves the engine's land, which raises
//!   `hive_worldgen::GENERATOR_VERSION`, and every stage of a game that uses
//!   it. A new kind of noise is a new function, with hashes of its own.
//! - No argument panics: [`Fractal::new`] brings its numbers into range.

mod noise;
mod seed;

pub use noise::Fractal;
pub use seed::{mix, named_seed};
