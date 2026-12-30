//! `hive-platform`, the layer that hides the differences between native and web.
//!
//! This crate implements the "Native and web" rule of `docs/ARCHITECTURE.md`:
//! every `cfg(target_arch = "wasm32")` of the engine lives here, so systems
//! above it never see the difference.
//!
//! # What it does
//!
//! - [`time::Instant`]: a monotonic clock that works on the web.
//! - [`IS_WEB`]: whether this build runs in a browser, for the few messages and
//!   choices that differ (the code above this crate has no `cfg` of its own).
//! - [`init_logging`]: sends the `log` facade to stderr (native) or the
//!   browser console (web), and on the web turns panics into console errors.
//! - With the feature `audio` (the module `audio`): the sound output, which
//!   asks a callback for samples, on native and web (ADR 0028), and says when
//!   the device is gone.
//! - With the same feature (the module `microphone`): the capture from the
//!   default microphone, as mono samples, on native and web (ADR 0029).
//! - With the feature `storage` (the module `storage`): where saves are kept, a
//!   directory per save on native and an `IndexedDB` database on the web, held
//!   by one window or process at a time (ADRs 0030, 0032).
//! - With the feature `fetch` (the module `fetch`): what a page asks of its
//!   server, on the web only: fetching a file beside it, waiting and reloading
//!   it (ADR 0037).
//! - With the feature `window` (the module `window`): the winit window, the event
//!   loop, a way to run an async function to completion, a way to show a
//!   fatal error to the user, and `pointer_lock_lost`, which tells the web's
//!   pointer lock events (winit reports none) to a caller that captures the
//!   mouse; and, for a page, [`window::page_query`], a word of its address, and
//!   [`window::show_report`], a measured run's report in the page.
//! - With the same feature (the module `clipboard`): copying text to the
//!   system's clipboard, on native and web.
//! - [`watch`]: a polling [`watch::FileWatcher`] that reports which files of a
//!   list changed, and [`watch::read_to_string`] and [`watch::read_bytes`], for
//!   the hot reload of shaders and textures. On the web there are no files: it
//!   watches nothing and reading fails with `Unsupported`.
//!
//! # What it deliberately does not do
//!
//! - It does not read the clipboard, and copies nothing but text.
//! - It does not translate input: it hands out winit's events untouched. The
//!   mapping to game actions belongs to `hive`, because actions are Game API
//!   (ADR 0005) and this crate sits below it.
//! - It does not touch the GPU: that is `hive-render`.
//! - It does not mix sounds: that is `hive-audio`, which `hive` joins to the
//!   output.
//! - It keeps and logs no sample of the microphone, and does not decide when
//!   it is on: that is `hive`'s, by the player's setting.
//! - It does not know what is in a save's files, nor decide when to write them:
//!   the format is `hive-persistence`'s, and the rest is `hive`'s.
//! - It does not load assets: reading and watching files is all it offers
//!   (decoding them is `hive-assets`).
//!
//! # Invariants
//!
//! - It depends on no other HIVE crate.
//! - The `window`, `audio`, `storage` and `fetch` features are off by default,
//!   so a headless build (a dedicated server, ADR 0004) never compiles winit,
//!   cpal or arboard, nor the web bindings.
//! - [`init_logging`] may be called any number of times, from any thread.

#[cfg(feature = "audio")]
pub mod audio;
#[cfg(feature = "window")]
pub mod clipboard;
#[cfg(feature = "fetch")]
pub mod fetch;
#[cfg(feature = "audio")]
pub mod microphone;
#[cfg(feature = "storage")]
pub mod storage;
pub mod watch;
#[cfg(feature = "window")]
pub mod window;

pub mod time {
    //! Time that works on every target.
    //!
    //! `std::time::Instant` panics on `wasm32-unknown-unknown`, so the engine
    //! uses this one, which reads `performance.now()` on the web and is the
    //! standard type everywhere else.

    pub use web_time::Instant;
}

use std::sync::Once;

/// True when built for the browser (`wasm32`), false on desktop.
///
/// For the crates above this one, which have no `cfg` of their own: for text
/// that depends on the platform, such as which fix to suggest for a missing
/// GPU, and to choose or refuse what only one platform has, such as a benchmark,
/// the watching of files or `hive::run_served`. Code that calls a platform's own
/// API belongs in this crate instead.
pub const IS_WEB: bool = cfg!(target_arch = "wasm32");

/// Sends `log` records to the right place for the platform; safe to call again.
///
/// Native: `env_logger` on stderr, level `info`, overridden by `RUST_LOG`.
/// Web: the browser console at level `info`, plus a panic hook that prints
/// panics to the console, since a panic in WebAssembly is otherwise silent.
///
/// If the application already installed another logger, this leaves it alone.
pub fn init_logging() {
    static INIT: Once = Once::new();
    INIT.call_once(init_logging_once);
}

#[cfg(not(target_arch = "wasm32"))]
fn init_logging_once() {
    // `try_init` fails only when a logger is already installed; keeping that
    // one is what we want, so the error is dropped.
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();
}

#[cfg(target_arch = "wasm32")]
fn init_logging_once() {
    console_error_panic_hook::set_once();
    // Same as above: an existing logger wins.
    let _ = console_log::init_with_level(log::Level::Info);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn instant_advances_across_a_sleep() {
        let start = time::Instant::now();
        std::thread::sleep(Duration::from_millis(20));
        assert!(start.elapsed() >= Duration::from_millis(20));
    }

    #[test]
    fn init_logging_can_be_called_twice() {
        init_logging();
        init_logging();
        log::info!("logging works after init_logging");
    }
}
