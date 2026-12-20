//! `hive`, the facade of the engine: what a game uses, and the loop that runs it.
//!
//! This crate implements contract 6 of `docs/ARCHITECTURE.md` (the Game API)
//! and the simulation half of "Simulation and presentation" (ADR 0004).
//!
//! # What it does
//!
//! - The **Game API**: the [`Game`] trait, [`Setup`] (where a game declares its
//!   actions), [`TickInput`] (what the simulation receives each tick, ADR 0005),
//!   [`Frame`] and [`Color`] (what a game hands to presentation).
//! - The **fixed-tick simulation**: [`TickRate`], [`FixedClock`] (turns elapsed
//!   time into a number of ticks, and the interpolation factor between ticks)
//!   and [`Simulation`] (a game plus its tick counter).
//! - **Input as commands**: [`InputCollector`] folds button events into one
//!   [`TickInput`] per tick, and [`Runner`] is the loop without a window: it
//!   takes frame times and button events, runs the ticks they owe, and
//!   produces the [`Frame`] to draw.
//!
//! # What it deliberately does not do
//!
//! This part of the crate has no window, no GPU and no clock access: time comes
//! in as [`std::time::Duration`]s, so every test is exact and the simulation
//! can run on a dedicated server (ADR 0004). It depends on no other HIVE crate.
//!
//! # Invariants
//!
//! - Rules 1 to 4 of ADR 0003 hold for everything a game sees: handles
//!   ([`ActionId`]) instead of references, fixed entry points ([`Game`])
//!   instead of callbacks, plain data, and one [`TickInput`] per tick.
//! - [`Game::tick`] is the only place game state changes; [`Game::present`]
//!   takes `&self`.
//! - A game has at most 256 actions, all declared in [`Game::init`].

mod clock;
mod collector;
mod frame;
mod game;
mod input;
mod runner;
mod setup;
mod simulation;

pub use clock::{FixedClock, TickRate};
pub use collector::InputCollector;
pub use frame::{Color, Frame};
pub use game::Game;
pub use input::{ActionId, ActionSet, Button, Tick, TickInput};
pub use runner::Runner;
pub use setup::{ActionDef, Setup, SetupError};
pub use simulation::Simulation;
