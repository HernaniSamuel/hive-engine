//! `hive-api`, the Game API: what a game sees of the engine (contract 6 of
//! `docs/ARCHITECTURE.md`, ADR 0035).
//!
//! It is the boundary of the engine: it depends on no other HIVE crate, only on
//! glam (ADR 0010), and only `hive`, games and launchers depend on it (ADR
//! 0035). `hive` re-exports the types a game is written against, so a launcher
//! or a test keeps the paths it had. It does not re-export what hosting a game
//! takes ([`Declarations`], [`KnownNames`], [`wire`], [`Op`], [`dispatch`],
//! [`StageHost`], [`MapHost`], [`ShapeHost`], [`MapPart`], [`StageOp`],
//! [`StageWork`], [`StageOpError`], [`dispatch_stage`], [`StageReply`],
//! [`ShapeReply`] and [`PANIC_IMPORT`]), nor [`module!`] and the limits
//! [`MAX_ACTIONS`], [`MAX_FILL_RADIUS`], [`MAX_PARAMS`], [`MAX_SOUNDS`] and
//! [`MAX_STREAM_RADIUS`].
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
//! - orders that write a whole region: [`Fill`], [`Shape`], [`Over`] and
//!   [`FillError`] (ADR 0045);
//! - blocks and coordinates: [`BlockDef`], [`BlockId`], [`TextureId`],
//!   [`BlockTextures`], [`WorldPos`], [`ChunkPos`], [`LocalPos`] and
//!   [`CHUNK_SIZE`];
//! - rays and boxes: [`Ray`], [`RayHit`], [`BoxMove`], [`Moved`] and
//!   [`MoveStart`] (ADR 0022, 0026);
//! - terrain: [`WorldGenDef`], [`Land`], [`TerrainDef`], [`BiomeLayout`]
//!   and its sea, [`SeaDef`] (ADR 0025, 0049, 0054);
//! - biomes: [`BiomeDef`], [`Climate`] and [`HighGround`] (ADR 0049, 0050);
//! - trees: [`TreeDef`], [`Crown`], [`CrownShape`] and [`Growth`] (ADR 0051,
//!   0052);
//! - stages of generation that a game writes: [`StageDef`], [`StageId`],
//!   [`StageUse`], [`Place`], the trait [`Stages`] with [`StageWorld`] and
//!   [`StageStart`], and what one is given: [`StageChunk`] over the trait
//!   [`StageHost`], [`MapRegion`] over [`MapHost`], with [`Grid`], and
//!   [`ShapeColumn`] over [`ShapeHost`]; they tell the [`Ground`],
//!   [`ChunkGround`] and [`BiomeId`] (ADR 0055, 0056, 0057, 0059, 0060);
//! - input: [`Button`], [`Tick`], [`TickInput`], [`ActionId`], [`ActionSet`],
//!   [`Look`], [`Loudness`] and [`PresentInput`] (ADR 0005, 0007, 0009, 0029);
//! - parameters: [`ParamDef`], [`ParamId`] and [`ParamChanges`] (ADR 0007);
//! - presentation: [`Frame`], [`Camera`], [`Cube`], [`Color`] and [`Target`];
//! - sounds: [`SoundDef`], [`SoundId`], [`SoundPlay`], [`PlayError`] and
//!   [`sound!`] (ADR 0027);
//! - the engine's values a game may ask for: [`Setting`] and [`SettingError`]
//!   (ADR 0038);
//! - declarations: [`ActionDef`], [`TextureDef`] and [`texture!`] (ADR 0016),
//!   and [`TickRate`];
//! - [`math`], the glam types the API uses.
//!
//! And what makes a game a module, one line of its crate: [`module!`].
//!
//! And the boundary of a game module (ADR 0033), which games do not use:
//!
//! - [`wire`], the encoding of the types above, with [`wire::ABI`], its number;
//! - [`Op`], the operations of [`Host`] as a module imports them,
//!   [`dispatch`], the engine's answer to one, and [`PANIC_IMPORT`]; [`StageOp`]
//!   and [`dispatch_stage`] for those of [`StageHost`], [`MapHost`] and
//!   [`ShapeHost`], of which a [`StageWork`] is one, with [`StageOpError`] and
//!   [`MapPart`]; and [`StageReply`], what a stage made of its chunk, as
//!   [`ShapeReply`] is of a column's ground;
//! - on `wasm32` only, the module's side: what [`module!`] exports calls into,
//!   and [`Host`] and the three of a stage over the imports.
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
//!   [`TextureId`], [`StageId`]) can be made from any number, so whoever is given one
//!   checks it.
//! - Decoding bytes of a module never panics, whatever they are.
//! - The only `unsafe` code is the module's side calling its imports, and the
//!   `no_mangle` of [`module!`]'s exports.

mod biome;
mod block;
mod coords;
mod dispatch;
mod frame;
mod game;
#[cfg(target_arch = "wasm32")]
#[doc(hidden)]
pub mod guest;
mod input;
mod options;
mod param;
mod physics;
#[cfg(any(test, target_arch = "wasm32"))]
mod remote;
mod sea;
mod setting;
mod setup;
mod sound;
mod stage;
mod terrain;
mod tick_rate;
mod tree;
pub mod wire;
mod world;

pub use biome::{BiomeDef, Climate, HighGround};
pub use block::{BlockId, BlockTextures, TextureId};
pub use coords::{CHUNK_SIZE, ChunkPos, LocalPos, WorldPos};
pub use dispatch::{Op, PANIC_IMPORT, StageOp, StageOpError, StageWork, dispatch, dispatch_stage};
pub use frame::{Camera, Color, Cube, Frame, Target};
pub use game::{Game, RestoreError};
pub use glam as math;
pub use input::{
    ActionId, ActionSet, Button, Look, Loudness, MAX_ACTIONS, PresentInput, Tick, TickInput,
};
pub use options::Options;
pub use param::{MAX_PARAMS, ParamChanges, ParamDef, ParamId};
pub use physics::{BoxMove, MoveStart, Moved, Ray, RayHit};
pub use sea::SeaDef;
pub use setting::{Setting, SettingError};
pub use setup::{ActionDef, BlockDef, Declarations, KnownNames, Setup, SetupError, TextureDef};
pub use sound::{MAX_SOUNDS, PlayError, SoundDef, SoundId, SoundPlay};
pub use stage::{
    BiomeId, ChunkGround, Grid, Ground, MapHost, MapPart, MapRegion, Place, ShapeColumn, ShapeHost,
    ShapeReply, StageChunk, StageDef, StageHost, StageId, StageReply, StageStart, StageUse,
    StageWorld, Stages,
};
pub use terrain::{BiomeLayout, Land, TerrainDef, WorldGenDef};
pub use tick_rate::TickRate;
pub use tree::{Crown, CrownShape, Growth, TreeDef};
pub use world::{
    EditError, Fill, FillError, Host, MAX_FILL_RADIUS, MAX_STREAM_RADIUS, Over, Shape, StreamArea,
    StreamError, World,
};

/// Makes a game a WebAssembly module the engine can host (ADR 0033, 0035):
/// defines the exports `hive_abi`, `hive_buffer`, `hive_init`, `hive_tick`,
/// `hive_present`, `hive_save`, `hive_restore`, `hive_stages`, `hive_stage`,
/// `hive_map` and `hive_shape`.
///
/// `create` is a function `fn(&Options) -> impl Game`, which the module calls
/// once, in `hive_init`. In a build that is not `wasm32` the macro only checks
/// its type. A panic of the game reaches the engine with its message and place,
/// and ends the module.
///
/// A game's crate uses it under a feature of its own, `module`, and is then
/// built as a `cdylib` for `wasm32-unknown-unknown`. Without the feature, a web
/// build with the game linked would export these functions and ask the page
/// for the imports.
///
/// ```ignore
/// #[cfg(feature = "module")]
/// hive_api::module!(create);
/// ```
#[macro_export]
macro_rules! module {
    ($create:path) => {
        const _: () = {
            fn __hive_create(options: &$crate::Options) -> ::std::boxed::Box<dyn $crate::Game> {
                ::std::boxed::Box::new($create(options))
            }

            // Elsewhere there is nothing to export, and `create` stays used.
            #[cfg(not(target_arch = "wasm32"))]
            const _: fn(&$crate::Options) -> ::std::boxed::Box<dyn $crate::Game> = __hive_create;

            #[cfg(target_arch = "wasm32")]
            #[unsafe(no_mangle)]
            pub extern "C" fn hive_abi() -> u32 {
                $crate::wire::ABI
            }

            #[cfg(target_arch = "wasm32")]
            #[unsafe(no_mangle)]
            pub extern "C" fn hive_buffer(len: u32) -> u32 {
                $crate::guest::buffer(len)
            }

            #[cfg(target_arch = "wasm32")]
            #[unsafe(no_mangle)]
            pub extern "C" fn hive_init(len: u32) -> u32 {
                $crate::guest::init(__hive_create, len)
            }

            #[cfg(target_arch = "wasm32")]
            #[unsafe(no_mangle)]
            pub extern "C" fn hive_tick(len: u32) -> u32 {
                $crate::guest::tick(len)
            }

            #[cfg(target_arch = "wasm32")]
            #[unsafe(no_mangle)]
            pub extern "C" fn hive_present(len: u32) -> u32 {
                $crate::guest::present(len)
            }

            #[cfg(target_arch = "wasm32")]
            #[unsafe(no_mangle)]
            pub extern "C" fn hive_save(len: u32) -> u32 {
                $crate::guest::save(len)
            }

            #[cfg(target_arch = "wasm32")]
            #[unsafe(no_mangle)]
            pub extern "C" fn hive_restore(len: u32) -> u32 {
                $crate::guest::restore(len)
            }

            #[cfg(target_arch = "wasm32")]
            #[unsafe(no_mangle)]
            pub extern "C" fn hive_stages(len: u32) -> u32 {
                $crate::guest::stages(len)
            }

            #[cfg(target_arch = "wasm32")]
            #[unsafe(no_mangle)]
            pub extern "C" fn hive_stage(len: u32) -> u32 {
                $crate::guest::stage(len)
            }

            #[cfg(target_arch = "wasm32")]
            #[unsafe(no_mangle)]
            pub extern "C" fn hive_map(len: u32) -> u32 {
                $crate::guest::map(len)
            }

            #[cfg(target_arch = "wasm32")]
            #[unsafe(no_mangle)]
            pub extern "C" fn hive_shape(len: u32) -> u32 {
                $crate::guest::shape(len)
            }
        };
    };
}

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
