//! `hive`, the facade of the engine: what a game uses, and the loop that runs it.
//!
//! This crate implements contract 6 of `docs/ARCHITECTURE.md` (the Game API)
//! and the simulation half of "Simulation and presentation" (ADR 0004).
//!
//! # What it does
//!
//! - The **Game API**: the [`Game`] trait, [`Setup`] (where a game declares its
//!   actions and parameters), [`TickInput`] (what the simulation receives each
//!   tick, ADR 0005, 0007; its [`Look`] is the mouse motion, ADR 0009),
//!   [`PresentInput`] (what [`Game::present`] receives: the interpolation
//!   factor and the motion still pending), [`Frame`] with its [`Camera`],
//!   [`Cube`]s and [`Color`] (what a game hands to presentation), and
//!   [`math`], the glam types the API uses (ADR 0010).
//! - The **fixed-tick simulation**: [`TickRate`], [`FixedClock`] (turns elapsed
//!   time into a number of ticks, and the interpolation factor between ticks)
//!   and [`Simulation`] (a game plus its tick counter).
//! - **Input as commands**: [`InputCollector`] folds button events and
//!   parameter changes into one [`TickInput`] per tick, and [`Runner`] is the
//!   loop without a window: it takes frame times, button events, mouse motion
//!   and parameter changes, runs the ticks they owe (or exactly one, with
//!   [`Runner::step`]), and produces the [`Frame`] to draw.
//! - **Parameters** (ADR 0007): `f32` values with a range that a game declares
//!   with [`Setup::param`] and tools change; a change reaches the game as
//!   [`TickInput::param`] on the next tick.
//! - With the feature `client` (on by default): [`run`] opens a window on
//!   desktop or in the browser, starts the renderer, and drives a [`Runner`]
//!   with the window's keyboard and mouse events, configured by [`Config`],
//!   and draws a debug panel over the game (frame rate, timings, settings, the
//!   game's parameters as sliders); and [`screenshot`] runs a game for a
//!   number of ticks and renders it to an [`Image`], with or without the
//!   panel, with no window (desktop only).
//!
//! # What it deliberately does not do
//!
//! Everything except `client` has no window, no GPU and no clock access: time
//! comes in as [`std::time::Duration`]s, so every test is exact and the
//! simulation can run on a dedicated server (ADR 0004). Built with
//! `--no-default-features`, this crate depends on glam and no other crate
//! (ADR 0010); the gate `headless` of `scripts/check.sh` checks that winit and
//! wgpu stay out.
//!
//! # Invariants
//!
//! - Rules 1 to 4 of ADR 0003 hold for everything a game sees: handles
//!   ([`ActionId`], [`ParamId`]) instead of references, fixed entry points ([`Game`])
//!   instead of callbacks, plain data, and one [`TickInput`] per tick.
//! - [`Game::tick`] is the only place game state changes; [`Game::present`]
//!   takes `&self`.
//! - World space is right-handed with +Y up, one unit a metre, angles in
//!   radians; a camera with the identity rotation looks along −Z (ADR 0010).
//! - A game has at most 256 actions and 32 parameters, all declared in
//!   [`Game::init`]; actions and parameters share one namespace of names.

#[cfg(feature = "client")]
mod client;
mod clock;
mod collector;
mod frame;
mod game;
mod input;
mod param;
mod runner;
mod setup;
mod simulation;

#[cfg(feature = "client")]
pub use client::{Config, Image, RunError, Screenshot, ScreenshotError, run, screenshot};
pub use clock::{FixedClock, TickRate};
pub use collector::InputCollector;
pub use frame::{Camera, Color, Cube, Frame};
pub use game::Game;
pub use glam as math;
pub use input::{ActionId, ActionSet, Button, Look, PresentInput, Tick, TickInput};
pub use param::{ParamChanges, ParamDef, ParamId};
pub use runner::Runner;
pub use setup::{ActionDef, Setup, SetupError};
pub use simulation::Simulation;
