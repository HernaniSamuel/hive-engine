//! The page's half of the launcher (ADR 0037): the window of a page, which
//! fetches the game's module and takes each new build of it
//! (`hive::run_served`).
//!
//! The game is not linked into the web program, so what `sandbox_game::options`
//! and the desktop's command line say by default is written out here, on
//! purpose; a test compares the two.

use hive::{Config, Options, RunError, SaveName, Served, TickRate};

/// The module's file beside the page, as `build-module.mjs` writes it.
const MODULE: &str = "sandbox_game.wasm";

/// The build file beside it, which a published site does not have.
const BUILD_FILE: &str = "sandbox_game.build";

/// The terrain, as the window opens it.
fn options() -> Options {
    Options::new()
        .with("world", "terrain")
        .with("opening", "window")
}

/// The window, over the save `terrain` of the sandbox: the one desktop opens,
/// and the one a page had when the game was linked into it.
fn config() -> Config {
    Config {
        title: "HIVE sandbox".to_owned(),
        tick_rate: TickRate::DEFAULT,
        save: Some(SaveName::new("sandbox", "terrain").expect("`terrain` can name a save")),
        ..Config::default()
    }
}

/// Plays the game in the page.
///
/// # Errors
///
/// Those of [`hive::run_served`]; later failures are shown in the page.
pub(crate) fn run() -> Result<(), RunError> {
    let served = Served {
        module: MODULE.to_owned(),
        build: BUILD_FILE.to_owned(),
    };
    hive::run_served(served, options(), config())
}

#[cfg(test)]
mod tests {
    use sandbox_game::{Opening, WorldKind};

    use super::*;
    use crate::desktop::{parse_window, window};

    #[test]
    fn the_page_opens_what_the_desktop_opens_on_the_terrain() {
        let (rate, world, save) = parse_window([]).unwrap();
        assert_eq!(world, WorldKind::Terrain);
        assert_eq!(options(), sandbox_game::options(world, Opening::Window));
        assert_eq!(config(), window(rate, save));
    }

    /// Desktop has no page: the launcher builds the module there.
    #[test]
    fn a_page_is_not_run_on_desktop() {
        assert!(matches!(run(), Err(RunError::Unsupported)));
    }
}
