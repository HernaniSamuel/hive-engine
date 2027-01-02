//! `hive`, the facade of the engine: what a game uses, and the loop that runs
//! it.
//!
//! This crate implements contract 6 of `docs/ARCHITECTURE.md` (the Game API)
//! and the simulation half of "Simulation and presentation" (ADR 0004).
//!
//! # What it does
//!
//! - The types of the Game API come from `hive-api` (ADR 0035) and are
//!   re-exported here. This crate implements the trait [`Host`] behind
//!   [`World`] with [`WorldState`], converting the API's types to the engine
//!   crates' and checking every id a game gives.
//! - The **Game API**: the [`Game`] trait, [`Setup`] (where a game declares its
//!   actions, parameters, textures, blocks and sounds), [`World`] (the blocks,
//!   which the engine owns and a game reads and writes in [`Game::tick`], ADR
//!   0013),
//!   with the coordinate and handle types it uses ([`WorldPos`], [`ChunkPos`],
//!   [`LocalPos`], [`BlockId`], [`CHUNK_SIZE`]), [`TickInput`] (what the
//!   simulation receives each tick, ADR 0005, 0007; its [`Look`] is the mouse
//!   motion, ADR 0009, and its [`Loudness`] the player's voice, ADR 0029),
//!   [`Ray`] and [`RayHit`] (the block a ray meets,
//!   [`World::raycast`], ADR 0022), [`BoxMove`], [`Moved`] and [`MoveStart`]
//!   (an upright box moved as far as the blocks let it, [`World::move_box`],
//!   ADR 0026), [`PresentInput`] (what [`Game::present`] receives: the
//!   interpolation factor and the motion still pending), [`Frame`] with its
//!   [`Camera`], [`Cube`]s, [`Color`], the [`Target`] to outline and the
//!   crosshair (what a game hands to presentation),
//!   [`math`], the glam types the API uses (ADR 0010), and [`Options`], what a
//!   launcher tells the game it starts.
//! - The **fixed-tick simulation**: [`TickRate`], [`FixedClock`] (turns elapsed
//!   time into a number of ticks, and the interpolation factor between ticks)
//!   and [`Simulation`] (a game plus its tick counter).
//! - **Input as commands**: [`InputCollector`] folds button events, mouse
//!   motion, the loudness of the voice and parameter changes into one
//!   [`TickInput`] per tick, and [`Runner`] is the loop without a window: it
//!   takes frame times, button events, mouse motion, loudness and parameter
//!   changes, runs the ticks they owe (or exactly one, with
//!   [`Runner::step`]), and produces the [`Frame`] to draw.
//! - **Hosted games** (ADR 0033, 0035): a [`Runner`] runs a [`Program`], which
//!   is a [`Game`] linked into the program or a [`ModuleGame`], the same game
//!   built as a WebAssembly [`Module`] and run by `hive-module`, made from the
//!   launcher's [`Options`]. The engine answers its imports with the same
//!   [`WorldState`], checks what it declares with a [`Setup`] of its own and
//!   takes its state every second of ticks. A module that fails pauses the
//!   game ([`Runner::fault`], a [`GameFault`]): no tick runs, the last picture
//!   stays and nothing is saved (ADR 0036). One that fails as it starts stops
//!   it from starting. Every build hosts modules, with wasmtime on native and
//!   the browser's own engine on the web (ADR 0034).
//! - **Reload** (ADR 0036): [`Runner::reload`] swaps a hosted game's module
//!   between two ticks and keeps the world, giving the new game the old one's
//!   state, or the last one taken if it failed. Blocks and textures keep their
//!   ids by name and parameters their values; a [`ReloadError`] leaves the old
//!   module as it was.
//! - **Blocks** (ADR 0012): the engine ships none except `hive:air`; a game
//!   declares each with [`Setup::block`] and a [`BlockDef`] (name, debug color
//!   and textures) in [`Game::init`], gets its [`BlockId`], and after `init` the
//!   registry is frozen until a reload replaces it. [`Simulation`] makes the
//!   [`WorldState`] from it and passes a [`World`] over it to every
//!   [`Game::tick`]; [`Simulation::world`] and [`Runner::world`] read it back.
//! - **Biomes** (ADR 0049, 0050): a game declares each with [`Setup::biome`] and
//!   a [`BiomeDef`] (name, map color, [`Climate`], land and [`HighGround`]) in
//!   [`Game::init`], and asks for them with [`Land::Biomes`] and a
//!   [`BiomeLayout`], which may have a sea ([`SeaDef`], ADR 0053, 0054);
//!   [`StreamError::NoBiomes`] if it declared none. A reload
//!   replaces them, and the world regenerates only if one changed.
//! - **Trees** (ADR 0051, 0052): a game declares each with [`Setup::tree`] and
//!   a [`TreeDef`] (name, trunk, [`Crown`], spacing, surfaces and the biomes it
//!   grows in, each a [`Growth`]) in [`Game::init`]; [`BiomeLayout::trees`]
//!   scales them all. They grow only in a land of biomes, and are part of the
//!   terrain: changing them shows another one, with its own edits. A biome no
//!   module declared is a warning in the log.
//! - **Stages of generation** (ADR 0055, 0056, 0057, 0059, 0060): a game
//!   declares each with [`Setup::stage`] and a [`StageDef`] (name, version and
//!   the names of its values), lists the ones it wants, each a [`StageUse`] with
//!   its [`Place`], in [`WorldGenDef::stages`], over the engine's land or over
//!   [`Land::Empty`], and gives the code as a [`Stages`] by [`Game::stages`].
//!   The threads that make chunks have copies of it, up to three each, and one
//!   is given one [`StageChunk`] at a time and may ask for the [`Ground`] of any
//!   column ([`ChunkGround`] for 32×32 of them): a copy of a hosted game is
//!   another instance of its module. On the web those run in the pool's Web
//!   Workers, and the stages of a linked game on the page's thread. Every block
//!   a stage writes is checked. A stage that fails pauses the game with its name
//!   ([`GameFault::Stage`]), also while a world first loads. The listed stages
//!   are part of the terrain: its edits are its own. After a reload that
//!   declares them the same, the new code makes every chunk again but the edited
//!   ones; a new version is another terrain.
//! - **Maps and the shape of the ground** (ADR 0059, 0060): a stage that declares
//!   a [`StageDef::map`] plans it a [`MapRegion`] at a time, over the engine's
//!   land, and reads it in the chunks; one that declares a [`StageDef::ground`]
//!   moves the ground of each [`ShapeColumn`] before the land is laid on it, and
//!   every question about the ground is then answered with that. A hosted game
//!   that declares either does not start yet.
//! - **Terrain** (ADR 0025): in a tick a game asks with [`World::stream`] for
//!   the terrain around the centre of a [`StreamArea`], described by a
//!   [`WorldGenDef`] (a seed and a [`Land`]: the hills of a [`TerrainDef`],
//!   which names the game's blocks, or the biomes). The chunks near the centre,
//!   in all three axes, are generated by jobs (`hive-jobs`, ADR 0020) with
//!   `hive-worldgen`, come into the world at the start of a tick and leave when
//!   the centre moves away; the chunks the game wrote to are kept, for each
//!   terrain its own (ADR 0031), in the encoding of `hive-persistence`. [`World::is_loaded`] says what is there,
//!   [`StreamError`] why a request was refused and [`EditError`] why a write
//!   was. [`Runner::run_jobs`] runs the jobs where there are no threads, and
//!   [`Runner::finish_loading`] waits for all of them. A tick unloads only a
//!   share of the chunks that are too far (ADR 0044), and
//!   [`Runner::finish_loading`] all of them.
//! - **Orders** (ADR 0045): [`World::fill`] writes a whole region. What it
//!   reaches that is not loaded is owed the order, which a job applies before
//!   the chunk comes in or goes into the save. Owed orders are not saved:
//!   [`Runner::finish_orders`] completes them before a last
//!   [`Runner::save`].
//! - **Saves** (ADR 0030, 0031, 0032): [`Runner::open`] starts a game over
//!   the files of a save and [`Runner::save`] gives the ones that changed
//!   ([`SaveFile`]); storing them is the caller's, or the window's: a game
//!   that names a save ([`SaveName`], `Config::save`) has it opened and written
//!   by itself, and the panel says how that went ([`SaveStatus`]). The engine
//!   keeps the edited chunks and the parameters, and the
//!   game its own state, as bytes, with [`Game::save`] and [`Game::restore`]
//!   ([`RestoreError`]). A block the game no longer declares stays, magenta,
//!   under its name. [`OpenError`] says why a save did not open
//!   ([`SaveError`] for its files).
//! - **Textures** (ADR 0016): a game declares each with [`Setup::texture`] and
//!   a [`TextureDef`] (name and PNG bytes, built by [`texture!`]), gets its
//!   [`TextureId`] and names it per face in [`BlockDef::textures`]
//!   ([`BlockTextures`]). [`Simulation::textures`] gives the definitions. Only
//!   the client decodes them.
//! - **Sounds** (ADR 0027): a game declares each with [`Setup::sound`] and a
//!   [`SoundDef`] (name and WAV bytes, built by [`sound!`]), gets its
//!   [`SoundId`] and, in a tick, asks with [`World::play_sound`] and a
//!   [`SoundPlay`] for it to be played somewhere ([`PlayError`] says why not).
//!   The requests wait until [`Runner::take_sounds`] takes them;
//!   [`Simulation::sounds`] gives the definitions. Only the client decodes
//!   them, and it plays them as heard from the frame's camera: placed left and
//!   right, fainter with distance, muffled behind blocks, with reverb from the
//!   surroundings (`hive-audio`, ADR 0028).
//! - **Settings** (ADR 0038): in a tick a game asks with [`World::set_setting`]
//!   or [`World::set_settings`] for values of the engine ([`Setting`]: the echo,
//!   muffling, the game's volume, the save interval and the sky: its colors,
//!   clouds, wind and sun or black hole, ADR 0048), clamped to their ranges
//!   ([`SettingError`] for one that is not finite). A request holds for one
//!   tick; [`WorldState::setting`] reads it. The client, its window and its
//!   screenshots, applies it, gliding those of the sky between the two latest
//!   ticks; a value the player holds on the debug panel wins over the game's.
//!   A headless build applies nothing.
//! - **Parameters** (ADR 0007): `f32` values with a range that a game declares
//!   with [`Setup::param`] and tools change; a change reaches the game as
//!   [`TickInput::param`] on the next tick.
//! - With the feature `client` (on by default): [`run`] opens a window on
//!   desktop or in the browser, starts the renderer, and drives a [`Runner`]
//!   with the window's keyboard and mouse events, configured by [`Config`], and
//!   draws a debug panel over the game (frame rate, timings, settings, the
//!   game's parameters as sliders); and [`screenshot`] runs a game for a number
//!   of ticks and renders it to an [`Image`], with or without the panel, with
//!   no window (desktop only). Both draw the world's chunks as `hive-mesh`'s
//!   greedy mesh by default; the panel's `chunks` group switches live to the
//!   face-culling mesh and, in a world that can draw them (below), to the naive
//!   mesh or M3's instanced cubes
//!   ([`ChunkDrawing`]). A [`Screenshot`] states that choice too, as it does
//!   the [`Wireframe`] of the renderer's debug view and the [`FrustumCulling`]
//!   that leaves out the chunks outside the camera's view; a [`Benchmark`]
//!   states the drawing and the culling. The panel's `physics` group outlines the boxes
//!   [`World::move_box`] moved and the blocks that stopped them
//!   ([`Screenshot::collision_boxes`] in a picture). A world of more than 8
//!   chunks and one that streams cannot draw the cubes or the naive mesh: the
//!   panel does not offer them there, a choice of them in a [`Screenshot`] or a
//!   [`Benchmark`] is drawn as greedy, and naming one in their `values` or in
//!   [`Config::values`] is an error after the first tick, as is remeshing every
//!   frame in a streamed world, which has no such setting. A streamed world's
//!   meshes are made by jobs a few frames after
//!   streaming changes a chunk, nearest first; the chunks a write of the game's
//!   put out of date are meshed in the next frame instead, at most 8 a frame,
//!   and the ones beyond those by the jobs (ADR 0023). Both decode the game's
//!   textures right after `init` and fail with the name of one that cannot be
//!   used ([`TextureError`]). [`benchmark`](benchmark()) (desktop only) is
//!   `run` measured: it closes by itself and returns the frame times, the
//!   frames' work and the world's loading time in a
//!   [`BenchmarkReport`]. [`run_module`] is `run` for a [`ModuleGame`]: it
//!   takes the [`ModuleUpdate`]s of whoever builds the module and swaps it
//!   between two ticks with its textures and sounds (ADR 0036), saying what
//!   happened on the panel's group `game` ([`GameStatus`]); [`screenshot`]
//!   runs a hosted game too. [`run_served`] (web only) is `run_module` for a
//!   page: it fetches the module from the addresses of a [`Served`], and
//!   follows the build file beside it, which announces new builds (ADR 0037).
//!   [`benchmark_served`] (web only) is `benchmark` for such a page: it fetches
//!   the module, plays it measured and writes the report in the page;
//!   [`page_query`] reads the words of the page's address that ask for it, and
//!   [`show_fatal_error`] tells the user what a launcher refuses of them.
//!
//! # What it deliberately does not do
//!
//! Everything except `client` has no window, no GPU and no clock access: time
//! comes in as [`std::time::Duration`]s, so every test is exact and the
//! simulation can run on a dedicated server (ADR 0004). Built with
//! `--no-default-features`, this crate depends on glam (ADR 0010), `hive-api`
//! (the Game API's types, ADR 0035), `hive-jobs` (background work, ADR 0020),
//! `hive-module` (the runtime of game modules, ADR 0034), `hive-persistence`
//! (the save format, ADR 0030), `hive-physics` (the raycast and the moving of
//! boxes, ADR 0022, 0026), `hive-world` (the world, ADR 0013) and
//! `hive-worldgen` (its terrain, ADR 0025) and no other crate; the gate
//! `headless` of `scripts/check.sh` checks that winit and wgpu stay out and
//! that these are its only direct dependencies.
//!
//! # Invariants
//!
//! - Rules 1 to 4 of ADR 0003 hold for everything a game sees: handles
//!   ([`ActionId`], [`ParamId`]) instead of references, fixed entry points
//!   ([`Game`]) instead of callbacks, plain data, and one [`TickInput`] per
//!   tick.
//! - [`Game::tick`] is the only place game state changes; [`Game::present`]
//!   takes `&self`. The world is changed only through the `&mut World` that
//!   [`Game::tick`] receives and the stream it asks for there, whose chunks
//!   come and go in [`Simulation::step`] (and [`Runner::finish_loading`]), so
//!   every change goes through `hive-world` and is versioned (ADR 0013, ADR
//!   0004 rule 4). Where the world is loaded, the same inputs give the same
//!   blocks; when a chunk arrives depends on the machine (ADR 0025).
//! - World space is right-handed with +Y up, one unit a metre, angles in
//!   radians; a camera with the identity rotation looks along −Z (ADR 0010).
//! - A game has at most 256 actions and 32 parameters, all declared in
//!   [`Game::init`]; actions and parameters share one namespace of names,
//!   blocks, textures and sounds each have their own, with the `hive`
//!   namespace reserved for the engine (ADR 0012). At most 1024 sounds.

#[cfg(feature = "client")]
mod client;
mod clock;
mod collector;
mod convert;
mod module_game;
mod program;
mod runner;
mod settings;
mod simulation;
mod sound;
mod stages;
mod streaming;
mod world;

#[cfg(feature = "client")]
pub use client::{
    Benchmark, BenchmarkReport, ChunkDrawing, Config, FrustumCulling, GameStatus, GpuAverage,
    Image, LongestTime, ModuleUpdate, RunError, SaveStatus, Screenshot, ScreenshotError, Served,
    SlowFrame, TimeSpread, Values, ValuesError, Wireframe, benchmark, benchmark_served, page_query,
    run, run_module, run_served, screenshot, show_fatal_error,
};
pub use clock::FixedClock;
pub use collector::InputCollector;
pub use hive_api::{
    ActionDef, ActionId, ActionSet, BiomeDef, BiomeId, BiomeLayout, BlockDef, BlockId,
    BlockTextures, BoxMove, Button, CHUNK_SIZE, Camera, ChunkGround, ChunkPos, Climate, Color,
    Crown, CrownShape, Cube, EditError, Fill, FillError, Frame, Game, Grid, Ground, Growth,
    HighGround, Host, Land, LocalPos, Look, Loudness, MapRegion, MoveStart, Moved, Options, Over,
    ParamChanges, ParamDef, ParamId, Place, PlayError, PresentInput, Ray, RayHit, RestoreError,
    SeaDef, Setting, SettingError, Setup, SetupError, Shape, ShapeColumn, SoundDef, SoundId,
    SoundPlay, StageChunk, StageDef, StageId, StageStart, StageUse, StageWorld, Stages, StreamArea,
    StreamError, Target, TerrainDef, TextureDef, TextureId, Tick, TickInput, TickRate, TreeDef,
    World, WorldGenDef, WorldPos, math, sound, texture,
};
#[cfg(feature = "client")]
pub use hive_assets::{SoundError, TextureError};
pub use hive_module::{Module, ModuleError};
pub use hive_persistence::{SaveError, SaveFile};
#[cfg(feature = "client")]
pub use hive_platform::storage::{SaveName, SaveNameError};
pub use module_game::{GameFault, ModuleGame};
pub use program::Program;
pub use runner::{OpenError, Runner};
pub use simulation::{ReloadError, Simulation};
pub use world::WorldState;

// The API says its chunks are the engine's.
const _: () = assert!(CHUNK_SIZE == hive_world::CHUNK_SIZE);
