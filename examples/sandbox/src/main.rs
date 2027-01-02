//! The sandbox's launcher: the program that runs HIVE's test game,
//! `examples/sandbox-game`, on desktop and in the browser (ADR 0035). It reads
//! the command line, takes the screenshots, and names the files; what is played
//! is the game's.
//!
//! `cargo run -p sandbox` opens the window on the terrain, the default, with
//! the player walking once the ground has loaded; `--world biomes` opens the
//! world of biomes, the same way, `--world shapes` the chunk of test shapes,
//! where the player flies, and `--world rooms` two closed rooms, of brick and of
//! dirt, where the player walks.
//! `--tick-rate <hz>` sets the ticks per second. The window saves (ADR 0032):
//! the save has the world's name, `terrain`, `biomes`, `shapes` or `rooms`;
//! `--save <name>` uses another, the world's name before it
//! (`terrain-<name>`), and `--no-save` plays without one.
//! `--record`, `--benchmark` and `--screenshot` never open a save.
//!
//! `--set <values>` gives values to set before the first tick, by name
//! (`hive::Values`), in any place of the line and at most once: the window,
//! `--screenshot` and `--benchmark` take it, `--record` does not. A window with
//! a save then saves the game's parameters so set.
//!
//! `--view <x,y,z,yaw,pitch>` puts the camera there, flying, before the first
//! tick and over what a save restored: the position in blocks and the angles in
//! radians, as the game's option `view` says. The window and `--screenshot`,
//! but not of `editing`, take it; `--benchmark` and `--record` do not.
//!
//! The window plays the game as a WebAssembly module (ADR 0035). On desktop,
//! under `cargo run` it is built first, and again after each change of the
//! game's sources, which the open game then takes; elsewhere it is the file
//! beside the program (`rebuild.rs`). For `--record` and `--benchmark` the game
//! is linked into the program.
//!
//! On the web the program does not contain the game (ADR 0037): the page
//! fetches the module beside it and follows its build file (`page.rs`). Both
//! are written by `build-module.mjs`, a hook of Trunk's (`Trunk.toml`), so that
//! under `trunk serve` the open page takes each new build as the window does.
//! The page opens the terrain or the biomes, by the address's `world`.
//! The address `?benchmark` measures the page instead (`page.rs`), and
//! `scripts/web-benchmark.mjs` runs it in a browser. The page takes `--set` as
//! `?set=<values>` and, without `benchmark`, `--view` as `?view=<view>`.
//!
//! `--record <file>` lets R start and stop a recording of a camera flight, at
//! most 90 s; the file is written when the window closes. `--benchmark` flies
//! the recorded flight once with `hive::benchmark` in a 1920×1080 window and
//! prints the report: run it in release. `--benchmark vertical` does the same
//! with the flight computed in code, down through the ground and up into the
//! sky; `--benchmark blasts` flies the recorded one blowing a ball of air of
//! radius 100 ahead of the camera every 2 s. `--no-culling`, after any, draws the chunks outside the camera's
//! view too, and `--mesher culling`, after it, meshes the chunks with the culling
//! mesher instead of the greedy one, both to measure against; `--panel`, last,
//! shows the debug panel, to measure what it costs. `--world biomes`, in any
//! place, flies over the biomes instead of the terrain, `--benchmark`'s only two
//! worlds. The report's first line then says `, world biomes`, `, culling off`,
//! `, mesher culling` or `, panel on`, and with `--set` ends in `, set <values>`.
//! All are desktop only and use the default tick rate, and `--record` the
//! terrain.
//!
//! `cargo run -p sandbox -- --screenshot chunk` renders the scene `chunk` (the
//! shapes from the start view after a fixed number of ticks, the greedy mesh,
//! chunk borders on) to `target/screenshots/chunk.png` without opening a
//! window, and exits: how agents see what a step draws. The scene `panel` is
//! the same with the debug panel, in a picture of 1280×1360, tall enough for
//! both of the panel's columns, the metrics and the settings; `wireframe` is the same as `chunk` with the
//! edges of every visible triangle drawn over the faces, and `xray` is the
//! naive mesh with the edges of the hidden faces too (the panel's `wireframe`
//! choice, `on` and `x-ray`). The scene `terrain` is the terrain from its start
//! view, borders off. The scene `streaming` is that view with only part of the
//! terrain loaded and meshed, the same part on every machine, under the debug
//! panel and the map of the chunks. The scene `editing` is the shapes from
//! close by after a fixed list of edits, one a tick, with the outline of the
//! targeted block. The scene `mountains` is the terrain with amplitude 400 and
//! wavelength 1024, seen from over it, borders off. The scene `collision` is
//! the shapes with the collision boxes on and borders off: the player's body,
//! left behind on the stairs and pushed against the next step, seen from
//! farther than the reach. Every scene has the crosshair and the cube of the
//! chosen block, as the window does; the views of `editing` and of `rooms`
//! have a block within reach, so an outline, and the others none. The scene `narrow` is
//! `panel` in a picture of 800×960, under the 1000 points at which the panel's
//! columns become the tabs of one; its narrower view leaves only a corner of the
//! cube. The scene `saving` is `panel` with the
//! panel's group `save` and a save that failed. The scene `reload` is `panel`
//! with a failed build of the game's module on the panel's group `game`. The
//! scene `rooms` is the brick room of the rooms from inside after 1 s of ticks,
//! under the panel, in a picture of the size of `panel`, borders off. The
//! scene `blast` is `terrain` after a crater and a ball of brick were ordered
//! on its first tick, before any of the terrain had loaded. The scene `sky`
//! is the terrain under the window's sky, turned to its black hole, borders
//! off; every other scene has a flat background. The scene `biomes` is the
//! world of biomes from its start view, borders off. The scene `biome-map` is
//! that view with the panel, in a picture of the size of `panel`, the map of
//! the chunks folded and that of the biomes under it. The scene `forest` is
//! among the trees of that world, at eye height, borders on. The scene `coast`
//! is that world from a little above a beach, the sea on one side and land on
//! the other, borders off. The scene `islands` is that world from a little below
//! the tops of two of its floating islands, the land under them, borders off.
//! The scene `village` is that world from a little above a village, a road
//! leaving it, borders off.
//! Every scene leaves out the chunks outside its view, as the window does,
//! which does not change the picture.
//! `--screenshot` is desktop only; with `--hosted` after the scene it takes the
//! picture of the game as a module, to `target/screenshots/<scene>-hosted.png`.
//! It takes no other argument but `--set` and `--view`, with either of which
//! the file is `<scene>-changed.png` or `<scene>-hosted-changed.png`.
//!
//! It is layer 6 of `docs/ARCHITECTURE.md`: it may use `hive`, `hive-api` and
//! games, and no engine crate. Its one `cfg` for the platform, here, picks
//! which half is built, `desktop.rs` or `page.rs`; the rest of the work is
//! `hive::run_module`'s, `hive::run_served`'s, `hive::screenshot`'s and
//! `hive::benchmark`'s.

#[cfg(not(target_arch = "wasm32"))]
mod desktop;
// Built in the desktop's tests too, which compare what it writes out with what
// the desktop's half says.
#[cfg(any(target_arch = "wasm32", test))]
mod page;
mod view;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    desktop::run()
}

#[cfg(target_arch = "wasm32")]
fn main() -> Result<(), hive::RunError> {
    page::run()
}
