//! `hive-module`, what runs a WebAssembly module: it compiles one, calls its
//! exports and answers its imports, all as bytes (ADR 0033, 0034).
//!
//! It is layer 0, so it depends on no HIVE crate, and it knows nothing of games
//! or worlds: what the bytes mean is the caller's (`hive`, with the encoding of
//! `hive-api`). On native it runs wasmtime (ADR 0034); in a browser, where
//! every build also hosts modules, the browser's own engine, on the page and,
//! over a script, in the Web Workers of `hive-jobs` (ADR 0056).
//!
//! It implements none of the contracts of `docs/ARCHITECTURE.md`: it carries
//! the bytes under which `hive` hosts the Game API (contract 6).
//!
//! # Main entry points
//!
//! - [`Module::compile`]: a module's bytes to machine code, on any thread.
//! - [`Instance::new`]: one running copy of a module, with the [`Imports`] that
//!   answer it.
//! - [`Instance::call`] and [`Instance::number`]: its exports.
//! - [`Module::for_worker`] and [`WORKER_SCRIPT`]: a module in a Web Worker.
//!
//! # The shape of the boundary
//!
//! Every number is a `u32`, and addresses are in the module's memory.
//!
//! - **What a module exports:** `memory`; `hive_buffer(len) -> address`, which
//!   makes a buffer of the module's hold at least `len` bytes, their contents
//!   then undefined (`hive_buffer(0)` only gives the address); and one function
//!   per entry point, `(request_len) -> reply_len`, whose request and reply are
//!   in that buffer.
//! - **What it imports:** functions of the module `hive`,
//!   `(request, request_len, reply, reply_capacity) -> reply_len`.
//!
//! # What it deliberately does not do
//!
//! - It gives a module nothing but its imports: no files, network or clock.
//! - No limit on a module's time or memory (modding, after M12): one that never
//!   returns hangs its caller, as linked code would.
//!
//! # What the web cannot tell
//!
//! JavaScript does not give the types of a module's imports and exports, so a
//! few faults that wasmtime finds at once show later or differently in a
//! browser:
//!
//! | | wasmtime | web |
//! |---|---|---|
//! | an import asked for with another type | [`ModuleError::Link`], at the start | [`ModuleError::Trap`] when called, or its arguments are converted; ranges are checked all the same |
//! | an export of another type | [`ModuleError::MissingExport`] | [`ModuleError::MissingExport`] for a wrong count of parameters or a result that is no number, else [`ModuleError::Trap`] |
//! | an import called by the start function | runs | [`ModuleError::Link`]: the memory is not known yet. Rust modules have no start function |
//! | a stack overflow inside an import's operation | [`ModuleError::Trap`]; the instance goes on | [`ModuleError::Trap`]; no import of that instance is answered from then on: each one throws |
//!
//! Such an overflow goes through the engine's own frames on the web without
//! running anything of theirs. The [`Imports`] are still there to be taken
//! back, but the operation that was cut short may be half done, and the
//! engine's stack in its linear memory is not rewound, so each overflow loses a
//! little of it, and any instance that the operation was running.
//!
//! # Invariants
//!
//! - A module is not trusted: whatever it does, the result is a
//!   [`ModuleError`], never a panic of this crate.
//! - An import's operation runs only after both its ranges of memory are inside
//!   it and the module's room for the reply holds the operation's largest one
//!   ([`Imports::max_reply`]), so nothing is cut short or done twice (a stack
//!   overflow on the web aside, above).
//! - After an error the instance's [`Imports`] can still be taken back, though
//!   the module's own state may be broken.
//! - An import at fault is the result of the call. A browser lets a module catch
//!   the exception the fault throws, so there the first fault is recorded, later
//!   imports throw without running, and the call fails with it whatever the
//!   module then does.

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
mod worker;

use std::fmt;
use std::ops::Range;

#[cfg(not(target_arch = "wasm32"))]
pub use native::{Instance, Module};
#[cfg(target_arch = "wasm32")]
pub use web::{Instance, Module};
#[cfg(target_arch = "wasm32")]
pub use worker::WORKER_SCRIPT;

/// What a pool of Web Workers must run in each of them for
/// [`Module::for_worker`] to work there, for `Jobs::with_worker_script` of
/// `hive-jobs`. Empty on native, which has none.
#[cfg(not(target_arch = "wasm32"))]
pub const WORKER_SCRIPT: &str = "";

/// The module imports are taken from.
const NAMESPACE: &str = "hive";
/// The export that holds the bytes of requests and replies.
const MEMORY: &str = "memory";
/// The export that gives the buffer of requests and replies of the exports.
const BUFFER: &str = "hive_buffer";

/// What answers the imports of an [`Instance`].
///
/// An operation may make and run other instances, whose imports may do the same,
/// but never the one whose import it answers, which is still running. What goes
/// wrong in an instance inside is its caller's to handle: the one around it goes
/// on.
///
/// On native each instance that runs may take 512 KiB of the thread's stack,
/// wasmtime's limit, whatever those around it took, and a thread whose stack ends
/// takes the program with it. Three, one inside the other, were measured to fit in
/// the 2 MiB of a thread of `std`'s, and four not; two do not fit in the 1 MiB of
/// the main thread on Windows. On the web all share one stack, whose end is a
/// trap.
pub trait Imports: 'static {
    /// The most bytes [`call`](Self::call) replies with for this import. A
    /// module that leaves less room is refused before the operation runs.
    fn max_reply(&self, import: usize) -> usize;

    /// Runs the import at position `import` of the names the instance was made
    /// with, on the arguments in `request`, and writes its result into `reply`,
    /// which comes empty.
    ///
    /// # Errors
    ///
    /// A message saying why the module is at fault, such as a request that
    /// cannot be read. The module stops there, and the call of its export gives
    /// [`ModuleError::Import`].
    fn call(&mut self, import: usize, request: &[u8], reply: &mut Vec<u8>) -> Result<(), String>;
}

/// Why a module could not be compiled, started or run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModuleError {
    /// The bytes are not a WebAssembly module the runtime accepts.
    Invalid(String),
    /// The module asks for an import that is not among the names, or that is
    /// not a function of the module `hive`.
    MissingImport {
        /// The module the import is taken from.
        module: String,
        /// The import's name.
        name: String,
    },
    /// The module could not be instantiated: an import of the wrong type, a
    /// start function that failed or, on the web, one that called an import.
    Link(String),
    /// The module lacks an export, or has it with another type.
    MissingExport(String),
    /// The module stopped while running: a trap, such as the one a panic ends
    /// in.
    Trap(String),
    /// An address or a length of the module's reaches outside its memory.
    OutOfBounds,
    /// An import gave less room for its reply than the operation may need.
    SmallReply {
        /// The import's name.
        import: &'static str,
        /// The room given.
        capacity: usize,
        /// The largest reply of the operation.
        needed: usize,
    },
    /// What answers the imports refused a call.
    Import {
        /// The import's name.
        import: &'static str,
        /// What it said.
        message: String,
    },
}

impl fmt::Display for ModuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(why) => write!(f, "not a WebAssembly module: {why}"),
            Self::MissingImport { module, name } => write!(
                f,
                "the module asks for the import `{module}.{name}`, which is not offered"
            ),
            Self::Link(why) => write!(f, "the module could not be started: {why}"),
            Self::MissingExport(name) => {
                write!(
                    f,
                    "the module lacks the export `{name}`, or its type differs"
                )
            }
            Self::Trap(why) => write!(f, "the module stopped: {why}"),
            Self::OutOfBounds => {
                f.write_str("the module gave an address or a length outside its memory")
            }
            Self::SmallReply {
                import,
                capacity,
                needed,
            } => write!(
                f,
                "the module gave the import `{import}` room for {capacity} bytes of reply, \
                 of the {needed} it may need"
            ),
            Self::Import { import, message } => {
                write!(f, "the import `{import}` refused the module: {message}")
            }
        }
    }
}

impl std::error::Error for ModuleError {}

/// The range of `len` bytes at `address`, if it is inside a memory of `size`
/// bytes.
fn range(size: usize, address: u32, len: u32) -> Result<Range<usize>, ModuleError> {
    let start = address as usize;
    start
        .checked_add(len as usize)
        .filter(|&end| end <= size)
        .map(|end| start..end)
        .ok_or(ModuleError::OutOfBounds)
}

/// Runs the operation of one call of an import, whose two ranges are already
/// inside the module's memory, leaving in `reply` what fits in the `capacity`
/// bytes of room the module gave.
fn operate<I: Imports>(
    imports: &mut I,
    index: usize,
    name: &'static str,
    request: &[u8],
    capacity: usize,
    reply: &mut Vec<u8>,
) -> Result<(), ModuleError> {
    let needed = imports.max_reply(index);
    if capacity < needed {
        return Err(ModuleError::SmallReply {
            import: name,
            capacity,
            needed,
        });
    }
    reply.clear();
    let refused = |message| ModuleError::Import {
        import: name,
        message,
    };
    imports.call(index, request, reply).map_err(refused)?;
    // A mistake of the engine, not of the module: better a fault than a write
    // past the room the module gave.
    if reply.len() > capacity {
        return Err(refused(format!(
            "replied {} bytes, above its largest reply",
            reply.len()
        )));
    }
    Ok(())
}
