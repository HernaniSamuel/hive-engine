//! `hive-api`, the Game API: what a game sees of the engine (contract 6 of
//! `docs/ARCHITECTURE.md`, ADR 0035).
//!
//! It is the boundary of the engine: it depends on no other HIVE crate, only on
//! glam (ADR 0010), and only `hive` and games depend on it. `hive` re-exports
//! all of it, so a launcher or a test keeps the paths it had.
//!
//! # What it holds
//!
//! The types of the Game API that need no engine crate:
//!
//! - input: [`Button`], [`Tick`], [`TickInput`], [`ActionId`], [`ActionSet`],
//!   [`Look`], [`Loudness`] and [`PresentInput`] (ADR 0005, 0007, 0009, 0029);
//! - parameters: [`ParamDef`], [`ParamId`] and [`ParamChanges`] (ADR 0007);
//! - presentation: [`Frame`], [`Camera`], [`Cube`], [`Color`] and [`Target`];
//! - sounds: [`SoundDef`], [`SoundId`], [`SoundPlay`], [`PlayError`] and
//!   [`sound!`] (ADR 0027);
//! - declarations: [`ActionDef`], [`TextureDef`] and [`texture!`] (ADR 0016),
//!   and [`TickRate`];
//! - [`RestoreError`] (ADR 0032);
//! - [`math`], the glam types the API uses.
//!
//! # What it deliberately does not do
//!
//! It runs nothing: no clock, no collecting of events, no queue of sound
//! requests, no file reading. Those are `hive`'s. The `Game` trait, `Setup`
//! and `World`, with the block, coordinate and physics types, are still in
//! `hive`.
//!
//! # Invariants
//!
//! - Rules 1 to 4 of ADR 0003: handles instead of references, fixed entry
//!   points instead of callbacks, and plain data.
//! - A handle ([`ActionId`], [`ParamId`], [`SoundId`]) can be made from any
//!   number, so whoever is given one checks it.

mod frame;
mod game;
mod input;
mod param;
mod setup;
mod sound;
mod tick_rate;

pub use frame::{Camera, Color, Cube, Frame, Target};
pub use game::RestoreError;
pub use glam as math;
pub use input::{
    ActionId, ActionSet, Button, Look, Loudness, MAX_ACTIONS, PresentInput, Tick, TickInput,
};
pub use param::{MAX_PARAMS, ParamChanges, ParamDef, ParamId};
pub use setup::{ActionDef, TextureDef};
pub use sound::{MAX_SOUNDS, PlayError, SoundDef, SoundId, SoundPlay};
pub use tick_rate::TickRate;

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
