//! `hive-jobs`, the engine's background work: a small pool that runs closures
//! on worker threads on native, and a slice at a time on the frame's thread on
//! the web (ADR 0020).
//!
//! This crate implements contract 2 of `docs/ARCHITECTURE.md` (jobs). It is
//! layer 0, so it depends on no HIVE crate.
//!
//! # What it does
//!
//! - [`Jobs`]: a cloneable handle to one first-in, first-out queue.
//!   [`Jobs::new`] has worker threads on native, started by the first job, and
//!   is *inline* on the web or if no thread can start; [`Jobs::inline`] is
//!   inline everywhere, so a test decides when each job runs. Inline jobs run
//!   in [`Jobs::run_one`] and [`Jobs::run_pending`].
//! - [`JobGroup`]: each system has its own. It submits closures that return a
//!   `T` and hands each result back, with the time its job took
//!   ([`Finished`]).
//! - [`PortableJob`]: a job that is data, which turns itself and its output
//!   into bytes and back, so that it can run in another copy of the program
//!   (ADR 0043). A group takes it with [`JobGroup::submit_portable`]. There is
//!   no such copy yet: it runs as a closure does, and no byte is made.
//!
//! # What it deliberately does not do
//!
//! - No priorities and no cancelling. A system keeps its own ordered list of
//!   what it wants, has only a few jobs in flight, and drops the results it no
//!   longer wants.
//! - No splitting of one computation, no futures and no waiting for one job in
//!   particular.
//! - No metrics: `hive-diagnostics` is in the same layer. It measures each
//!   job's time, and whoever takes the result records it.
//!
//! # Invariants
//!
//! - A job is pure: owned or shared input, a returned value, no lock on engine
//!   state. It should take about 1 ms at most, since the web cannot interrupt
//!   one. It should not hold a [`Jobs`] or a [`JobGroup`]: queued on an inline
//!   pool that nothing else holds, it would keep itself alive for ever.
//! - Every submitted job gives its group exactly one result, a value or a
//!   panic, while a handle to the pool lives. A panic is caught where the job
//!   runs and resumed in [`JobGroup::try_next`] or [`JobGroup::wait_next`]; the
//!   pool goes on working.
//! - Dropping the last [`Jobs`] or [`JobGroup`] of a pool drops its queued
//!   jobs, lets the running ones finish and joins the threads.

mod group;
mod pool;
mod portable;

pub use group::{Finished, JobGroup};
pub use pool::Jobs;
pub use portable::PortableJob;
