//! `hive-jobs`, the engine's background work: a small pool that runs jobs on
//! worker threads on native (ADR 0020), and on the web in Web Workers those
//! that are data, and the rest a slice at a time on the frame's thread (ADR
//! 0043).
//!
//! This crate implements contract 2 of `docs/ARCHITECTURE.md` (jobs). It is
//! layer 0, so it depends on no HIVE crate.
//!
//! # What it does
//!
//! - [`Jobs`]: a cloneable handle to one first-in, first-out queue.
//!   [`Jobs::new`] has worker threads on native, started by the first job, and
//!   is *inline* if no thread can start; on the web it has Web Workers, made
//!   by the first portable job. [`Jobs::inline`] is inline everywhere, so a
//!   test decides when each job runs. Inline jobs run in [`Jobs::run_one`] and
//!   [`Jobs::run_pending`].
//! - [`JobGroup`]: each system has its own. It submits closures that return a
//!   `T` and hands each result back, with the time its job took
//!   ([`Finished`]).
//! - [`PortableJob`]: a job that is data, which turns itself and its output
//!   into bytes and back, so that it can run in another copy of the program
//!   (ADR 0043). A group takes it with [`JobGroup::submit_portable`]. Only on
//!   the web is there such a copy: elsewhere it runs as a closure does, and no
//!   byte is made. [`Jobs::set_workers`] moves the web's work back to the
//!   frame's thread, and [`Jobs::take_message_time`] tells what the messages
//!   cost that thread.
//! - [`Jobs::share`]: bytes that many jobs read, by a number, with
//!   [`shared()`]. Each Web Worker is sent them once.
//! - [`Jobs::with_worker_script`]: on the web, a script whose functions answer
//!   some of the program's imports inside the workers (ADR 0056), where all
//!   the others throw.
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
//! - Shared bytes reach a worker before the jobs submitted after them, and are
//!   in the table of the page's program too, so a job finds them wherever it
//!   runs, while a [`Shared`] of them lives.
//! - Every submitted job gives its group exactly one result, a value or a
//!   panic, while a handle to the pool lives. A panic is caught where the job
//!   runs and resumed in [`JobGroup::try_next`] or [`JobGroup::wait_next`]; the
//!   pool goes on working. A web build cannot unwind: a job that panics on the
//!   page's thread ends the program, and one that panics in a worker does so
//!   when its result is taken.
//! - Workers are never required: until one is ready, and where none starts,
//!   portable jobs run on the frame's thread. The page keeps each job it sent
//!   until it is answered. A worker that fails is dropped, and its jobs return
//!   to the queue.
//! - Dropping the last [`Jobs`] or [`JobGroup`] of a pool drops its queued
//!   jobs, lets the running ones finish and joins the threads; on the web it
//!   terminates the workers.
//! - The one `unsafe` operation turns the number a page sends a worker back
//!   into a job's code (`web.rs`).

mod group;
mod pool;
mod portable;
mod share;
#[cfg(target_arch = "wasm32")]
mod web;

pub use group::{Finished, JobGroup};
pub use pool::Jobs;
pub use portable::PortableJob;
pub use share::{Shared, shared};
