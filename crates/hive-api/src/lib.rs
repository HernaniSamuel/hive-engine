//! `hive-api`, the Game API: what a game sees of the engine (contract 6 of
//! `docs/ARCHITECTURE.md`, ADR 0035).
//!
//! It is the boundary of the engine: it depends on no other HIVE crate, only on
//! glam (ADR 0010), and only `hive` and games depend on it. `hive` re-exports
//! all of it, so a launcher or a test keeps the paths it had.
//!
//! # What it holds
//!
//! Everything a game sees:
//!
//! - [`Options`], what a launcher tells the game it starts;
//! - the [`Game`] trait, [`Setup`] (where a game declares what it has, held as
//!   [`Declarations`]) and [`RestoreError`];
//! - [`World`], the blocks the engine owns, and [`Host`], the trait behind it
//!   that the engine implements (ADR 0035), with [`EditError`],
//!   [`StreamArea`] and [`StreamError`];
//! - blocks and coordinates: [`BlockDef`], [`BlockId`], [`TextureId`],
//!   [`BlockTextures`], [`WorldPos`], [`ChunkPos`], [`LocalPos`] and
//!   [`CHUNK_SIZE`];
//! - rays and boxes: [`Ray`], [`RayHit`], [`BoxMove`], [`Moved`] and
//!   [`MoveStart`] (ADR 0022, 0026);
//! - terrain: [`WorldGenDef`] and [`TerrainDef`] (ADR 0025);
//! - input: [`Button`], [`Tick`], [`TickInput`], [`ActionId`], [`ActionSet`],
//!   [`Look`], [`Loudness`] and [`PresentInput`] (ADR 0005, 0007, 0009, 0029);
//! - parameters: [`ParamDef`], [`ParamId`] and [`ParamChanges`] (ADR 0007);
//! - presentation: [`Frame`], [`Camera`], [`Cube`], [`Color`] and [`Target`];
//! - sounds: [`SoundDef`], [`SoundId`], [`SoundPlay`], [`PlayError`] and
//!   [`sound!`] (ADR 0027);
//! - declarations: [`ActionDef`], [`TextureDef`] and [`texture!`] (ADR 0016),
//!   and [`TickRate`];
//! - [`math`], the glam types the API uses.
//!
//! And the boundary of a game module (ADR 0033), which games do not use:
//!
//! - [`wire`], the encoding of the types above, with [`wire::ABI`], its number;
//! - [`Op`], the operations of [`Host`] as a module imports them, and
//!   [`dispatch`], the engine's answer to one.
//!
//! # What it deliberately does not do
//!
//! It runs nothing: no clock, no collecting of events, no queue of sound
//! requests, no blocks, no file reading. Those are the engine's, behind
//! [`Host`]. It does not depend on the engine's types: `hive` converts at that
//! trait.
//!
//! # Invariants
//!
//! - Rules 1 to 4 of ADR 0003: handles instead of references, fixed entry
//!   points instead of callbacks, and plain data.
//! - A handle ([`ActionId`], [`ParamId`], [`SoundId`], [`BlockId`],
//!   [`TextureId`]) can be made from any number, so whoever is given one
//!   checks it.
//! - Decoding bytes of a module never panics, whatever they are.

mod block;
mod coords;
mod dispatch;
mod frame;
mod game;
mod input;
mod options;
mod param;
mod physics;
#[cfg(test)]
mod remote;
mod setup;
mod sound;
mod terrain;
mod tick_rate;
pub mod wire;
mod world;

pub use block::{BlockId, BlockTextures, TextureId};
pub use coords::{CHUNK_SIZE, ChunkPos, LocalPos, WorldPos};
pub use dispatch::{Op, dispatch};
pub use frame::{Camera, Color, Cube, Frame, Target};
pub use game::{Game, RestoreError};
pub use glam as math;
pub use input::{
    ActionId, ActionSet, Button, Look, Loudness, MAX_ACTIONS, PresentInput, Tick, TickInput,
};
pub use options::Options;
pub use param::{MAX_PARAMS, ParamChanges, ParamDef, ParamId};
pub use physics::{BoxMove, MoveStart, Moved, Ray, RayHit};
pub use setup::{ActionDef, BlockDef, Declarations, Setup, SetupError, TextureDef};
pub use sound::{MAX_SOUNDS, PlayError, SoundDef, SoundId, SoundPlay};
pub use terrain::{TerrainDef, WorldGenDef};
pub use tick_rate::TickRate;
pub use world::{EditError, Host, MAX_STREAM_RADIUS, StreamArea, StreamError, World};

/// The [`TextureDef`] of a PNG file of the calling crate (ADR 0016).
///
/// `name` is the texture's name, `namespace:name`, and `path` a string literal
/// with the file's path from the directory of the crate's `Cargo.toml`. The
/// bytes are embedded at compile time, so nothing is read at run time, and the
/// definition of a debug build keeps the file's full path for hot reload on
/// desktop. Without `debug_assertions` its path is `None`, so that a binary
/// given to others does not carry the directories of the machine that built it.
///
/// ```ignore
/// let stone = setup.texture(&hive::texture!("game:stone", "assets/textures/stone.png"))?;
/// ```
#[macro_export]
macro_rules! texture {
    ($name:expr, $path:literal) => {
        $crate::TextureDef {
            name: ::std::string::String::from($name),
            png: ::core::include_bytes!(::core::concat!(
                ::core::env!("CARGO_MANIFEST_DIR"),
                "/",
                $path
            ))
            .to_vec(),
            path: if ::core::cfg!(debug_assertions) {
                ::core::option::Option::Some(::std::string::String::from(::core::concat!(
                    ::core::env!("CARGO_MANIFEST_DIR"),
                    "/",
                    $path
                )))
            } else {
                ::core::option::Option::None
            },
        }
    };
}

/// The [`SoundDef`] of a WAV file of the calling crate (ADR 0027).
///
/// `name` is the sound's name, `namespace:name`, and `path` a string literal
/// with the file's path from the directory of the crate's `Cargo.toml`. The
/// bytes are embedded at compile time, so nothing is read at run time.
///
/// ```ignore
/// let step = setup.sound(&hive::sound!("game:step", "assets/sounds/step.wav"))?;
/// ```
#[macro_export]
macro_rules! sound {
    ($name:expr, $path:literal) => {
        $crate::SoundDef {
            name: ::std::string::String::from($name),
            wav: ::core::include_bytes!(::core::concat!(
                ::core::env!("CARGO_MANIFEST_DIR"),
                "/",
                $path
            ))
            .to_vec(),
        }
    };
}
