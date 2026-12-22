//! `hive`, the facade of the engine: what a game uses, and the loop that runs
//! it.
//!
//! This crate implements contract 6 of `docs/ARCHITECTURE.md` (the Game API)
//! and the simulation half of "Simulation and presentation" (ADR 0004).
//!
//! # What it does
//!
//! - The **Game API**: the [`Game`] trait, [`Setup`] (where a game declares
//!   its actions, parameters, textures and blocks), [`World`] (the blocks, which the
//!   engine owns and a game reads and writes in [`Game::tick`], ADR 0013), with
//!   the coordinate and handle types it uses ([`WorldPos`], [`ChunkPos`],
//!   [`LocalPos`], [`BlockId`], [`CHUNK_SIZE`]), [`TickInput`] (what the
//!   simulation receives each tick, ADR 0005, 0007; its [`Look`] is the mouse
//!   motion, ADR 0009), [`PresentInput`] (what [`Game::present`] receives: the
//!   interpolation factor and the motion still pending), [`Frame`] with its
//!   [`Camera`], [`Cube`]s and [`Color`] (what a game hands to presentation),
//!   and [`math`], the glam types the API uses (ADR 0010).
//! - The **fixed-tick simulation**: [`TickRate`], [`FixedClock`] (turns elapsed
//!   time into a number of ticks, and the interpolation factor between ticks)
//!   and [`Simulation`] (a game plus its tick counter).
//! - **Input as commands**: [`InputCollector`] folds button events and
//!   parameter changes into one [`TickInput`] per tick, and [`Runner`] is the
//!   loop without a window: it takes frame times, button events, mouse motion
//!   and parameter changes, runs the ticks they owe (or exactly one, with
//!   [`Runner::step`]), and produces the [`Frame`] to draw.
//! - **Blocks** (ADR 0012): the engine ships none except `hive:air`; a game
//!   declares each with [`Setup::block`] and a [`BlockDef`] (name, debug color
//!   and textures) in [`Game::init`], gets its [`BlockId`], and after `init` the
//!   registry is frozen. [`Simulation`] makes the [`World`] from it and passes
//!   it to every [`Game::tick`]; [`Simulation::world`] and [`Runner::world`]
//!   read it back.
//! - **Terrain** (ADR 0018): in a tick a game asks with [`World::generate`]
//!   for the terrain of a [`ChunkArea`], described by a [`WorldGenDef`] (a
//!   seed and a [`TerrainDef`], which names the game's blocks), and
//!   [`Simulation`] generates it after each tick, 64 chunks at a time, with
//!   `hive-worldgen`; [`GenerateError`] says why a request was refused.
//! - **Textures** (ADR 0016): a game declares each with [`Setup::texture`] and
//!   a [`TextureDef`] (name and PNG bytes, built by [`texture!`]), gets its
//!   [`TextureId`] and names it per face in [`BlockDef::textures`]
//!   ([`BlockTextures`]). [`Simulation::textures`] gives the definitions. Only
//!   the client decodes them.
//! - **Parameters** (ADR 0007): `f32` values with a range that a game declares
//!   with [`Setup::param`] and tools change; a change reaches the game as
//!   [`TickInput::param`] on the next tick.
//! - With the feature `client` (on by default): [`run`] opens a window on
//!   desktop or in the browser, starts the renderer, and drives a [`Runner`]
//!   with the window's keyboard and mouse events, configured by [`Config`],
//!   and draws a debug panel over the game (frame rate, timings, settings, the
//!   game's parameters as sliders); and [`screenshot`] runs a game for a
//!   number of ticks and renders it to an [`Image`], with or without the
//!   panel, with no window (desktop only). Both draw the world's chunks as
//!   `hive-mesh`'s face-culling mesh by default; the panel's `chunks` group
//!   switches live to the naive mesh or to M3's instanced cubes
//!   ([`ChunkDrawing`], which a [`Screenshot`] states too, as it does the
//!   [`Wireframe`] of the renderer's debug view). Both decode the game's
//!   textures right after `init` and fail with the name of one that cannot be
//!   used ([`TextureError`]).
//!
//! # What it deliberately does not do
//!
//! Everything except `client` has no window, no GPU and no clock access: time
//! comes in as [`std::time::Duration`]s, so every test is exact and the
//! simulation can run on a dedicated server (ADR 0004). Built with
//! `--no-default-features`, this crate depends on glam (ADR 0010),
//! `hive-world` (the world, ADR 0013) and `hive-worldgen` (its terrain, ADR
//! 0018) and no other crate; the gate `headless` of `scripts/check.sh` checks
//! that winit and wgpu stay out and that these are its only direct
//! dependencies.
//!
//! # Invariants
//!
//! - Rules 1 to 4 of ADR 0003 hold for everything a game sees: handles
//!   ([`ActionId`], [`ParamId`]) instead of references, fixed entry points
//!   ([`Game`]) instead of callbacks, plain data, and one [`TickInput`] per
//!   tick.
//! - [`Game::tick`] is the only place game state changes; [`Game::present`]
//!   takes `&self`. The world is changed only through the `&mut World` that
//!   [`Game::tick`] receives and the generation it asks for there, which runs
//!   in [`Simulation::step`], so every change goes through `hive-world` and is
//!   versioned (ADR 0013, ADR 0004 rule 4).
//! - World space is right-handed with +Y up, one unit a metre, angles in
//!   radians; a camera with the identity rotation looks along −Z (ADR 0010).
//! - A game has at most 256 actions and 32 parameters, all declared in
//!   [`Game::init`]; actions and parameters share one namespace of names,
//!   blocks and textures each have their own, with the `hive` namespace
//!   reserved for the engine (ADR 0012).

#[cfg(feature = "client")]
mod client;
mod clock;
mod collector;
mod frame;
mod game;
mod generation;
mod input;
mod param;
mod runner;
mod setup;
mod simulation;
mod world;

#[cfg(feature = "client")]
pub use client::{
    ChunkDrawing, Config, Image, RunError, Screenshot, ScreenshotError, Wireframe, run, screenshot,
};
pub use clock::{FixedClock, TickRate};
pub use collector::InputCollector;
pub use frame::{Camera, Color, Cube, Frame};
pub use game::Game;
pub use generation::{ChunkArea, GenerateError};
pub use glam as math;
#[cfg(feature = "client")]
pub use hive_assets::TextureError;
pub use hive_world::{
    BlockId, BlockTextures, CHUNK_SIZE, ChunkPos, LocalPos, TextureId, WorldError, WorldPos,
};
pub use hive_worldgen::{TerrainDef, WorldGenDef};
pub use input::{ActionId, ActionSet, Button, Look, PresentInput, Tick, TickInput};
pub use param::{ParamChanges, ParamDef, ParamId};
pub use runner::Runner;
pub use setup::{ActionDef, BlockDef, Setup, SetupError, TextureDef};
pub use simulation::Simulation;
pub use world::World;

/// The [`TextureDef`] of a PNG file of the calling crate (ADR 0016).
///
/// `name` is the texture's name, `namespace:name`, and `path` a string literal
/// with the file's path from the directory of the crate's `Cargo.toml`. The
/// bytes are embedded at compile time, so nothing is read at run time, and the
/// definition keeps the file's full path for hot reload on desktop.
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
            path: ::core::option::Option::Some(::std::string::String::from(::core::concat!(
                ::core::env!("CARGO_MANIFEST_DIR"),
                "/",
                $path
            ))),
        }
    };
}
