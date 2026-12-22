//! The cases of `tests/determinism.rs` as a WebAssembly module, for the gate
//! `worldgen-wasm` (ADR 0019): `scripts/wasm-fingerprint.mjs` loads it in Node
//! and compares each case's hash with the committed one.
//!
//! A `cdylib` with plain `extern "C"` exports and no imports, so that no
//! binding tool or extra crate is needed.

#[path = "../tests/fingerprint/mod.rs"]
mod fingerprint;

use fingerprint::{CASES, hash};

/// The number of cases; [`case_hash`] and [`case_expected`] take an index
/// below it.
// SAFETY: no other symbol of the module has this name.
#[unsafe(no_mangle)]
pub extern "C" fn case_count() -> u32 {
    CASES.len() as u32
}

/// The hash of the case's chunk, generated now.
///
/// # Panics
///
/// Panics, which traps in WebAssembly, if `index` is not below
/// [`case_count`].
// SAFETY: no other symbol of the module has this name.
#[unsafe(no_mangle)]
pub extern "C" fn case_hash(index: u32) -> u64 {
    let (blocks, ..) = CASES[index as usize].generate();
    hash(&blocks)
}

/// The committed hash of the case.
///
/// # Panics
///
/// Panics, which traps in WebAssembly, if `index` is not below
/// [`case_count`].
// SAFETY: no other symbol of the module has this name.
#[unsafe(no_mangle)]
pub extern "C" fn case_expected(index: u32) -> u64 {
    CASES[index as usize].expected
}
