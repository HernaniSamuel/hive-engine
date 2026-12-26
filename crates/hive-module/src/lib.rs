//! `hive-module`, what runs a WebAssembly module: it compiles one, calls its
//! exports and answers its imports, all as bytes (ADR 0033, 0034).
//!
//! It is layer 0, so it depends on no HIVE crate, and it knows nothing of games
//! or worlds: what the bytes mean is the caller's (`hive`, with the encoding of
//! `hive-api`). On native it runs wasmtime.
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
//! - It does not run modules on the web yet: [`SUPPORTED`] is false there and
//!   [`Module::compile`] fails (M12b).
//!
//! # Invariants
//!
//! - A module is not trusted: whatever it does, the result is a
//!   [`ModuleError`], never a panic of this crate.
//! - An import's operation runs only after both its ranges of memory are inside
//!   it and the module's room for the reply holds the operation's largest one
//!   ([`Imports::max_reply`]), so nothing is cut short or done twice.
//! - After an error the instance's [`Imports`] can still be taken back, though
//!   the module's own state may be broken.

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(target_arch = "wasm32")]
mod web;

use std::fmt;

#[cfg(not(target_arch = "wasm32"))]
pub use native::{Instance, Module};
#[cfg(target_arch = "wasm32")]
pub use web::{Instance, Module};

/// Whether this build can run modules. Where it cannot, [`Module::compile`]
/// gives [`ModuleError::Unsupported`].
pub const SUPPORTED: bool = cfg!(not(target_arch = "wasm32"));

/// What answers the imports of an [`Instance`].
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
    /// This build cannot run modules ([`SUPPORTED`]).
    Unsupported,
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
    /// The module could not be instantiated: an import of the wrong type, or a
    /// start function that failed.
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
            Self::Unsupported => f.write_str("this build cannot run game modules"),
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
