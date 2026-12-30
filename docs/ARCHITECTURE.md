# HIVE architecture

A map, not an atlas. This file says *what exists, where it lives, and which rules
hold between parts*. *How* each part works is in that crate's own `//!` docs;
*why* a decision was made is in [`adr/`](adr/).

If this file and the code disagree, the code wins and this file gets fixed in
the same change.

## Goal

A voxel engine in Rust for native and web (WebAssembly) games, with graphics on
par with top shaderpacks (path-traced GI, PBR, volumetrics) as built-in features.
Every subsystem must be optimizable **in isolation**: changing how lighting or
meshing works must never require changing the rest of the engine.

## Crate map

Status: **planned** (named here, no code yet) · **skeleton** (basic version works) · **optimized**.
A crate is created by the milestone that first needs it, not before.

| Layer | Crate | Owns | Status |
|---|---|---|---|
| 0 Foundation | `hive-diagnostics` | metric names, the stopwatch, per-frame statistics, settings types | skeleton |
| 0 Foundation | `hive-jobs` | background work on threads (native), in Web Workers and time slices (web) | skeleton |
| 0 Foundation | `hive-module` | compiling and running WebAssembly modules that exchange bytes with the engine, with wasmtime on native and the browser's own engine on the web | skeleton |
| 1 Data | `hive-world` | coordinates, block registry, chunk storage, change tracking | skeleton |
| 1 Data | `hive-assets` | decoding textures, their mip levels and texture arrays, and sounds; block models later | skeleton |
| 2 Systems | `hive-worldgen` | terrain, biomes, structures | skeleton |
| 2 Systems | `hive-mesh` | chunk → GPU-ready geometry | optimized |
| 2 Systems | `hive-lighting` | CPU light propagation (block light, skylight) | planned (phase 3) |
| 2 Systems | `hive-physics` | AABB collision, voxel raycast | skeleton |
| 2 Systems | `hive-audio` | mixing sounds placed around a listener, muffled behind blocks, with reverb from the surroundings | skeleton |
| 2 Systems | `hive-persistence` | the versioned save format: edited chunks, parameters and the game's state as files, and back | skeleton |
| 3 Presentation | `hive-platform` | window, events, clipboard, sound output, microphone, time, logging, file access and watching, a page's fetch and reload, its address and report, the storage of saves, native/web differences | skeleton |
| 3 Presentation | `hive-render` | wgpu device, surface, render graph, passes, materials | skeleton |
| 4 Facade | `hive` | app loop, Game API, input actions, wiring; hosts game modules from M12 | skeleton |
| 5 Games | `examples/sandbox-game` | the test game, written against `hive-api` | skeleton |
| 6 Launchers | `examples/sandbox` | the test game's program: command line, screenshot scenes, files; native and web | skeleton |
| Boundary | `hive-api` | the Game API: the only crate game modules see (contract 6): the `Game` trait, `Setup`, `World` over the trait `Host`, and their types, which `hive` re-exports; and `Options`, what a launcher tells the game; and the boundary of game modules (ADR 0033): its bytes (`wire`, `Op`, `dispatch`) and, on `wasm32`, the module's side, which `module!` exports | skeleton |

`hive-assets` turns the bytes of asset files into data: it reads and watches no
file. Shaders are not among them: they and their reload stay in `hive-render`
(`shaders.rs`), since each `.wgsl` depends on the Rust layouts beside it. The
file watcher is in `hive-platform` (`watch.rs`) and the wiring in `hive`
(`client/app.rs`). See "Hot reload" below; textures are reloaded there too.

### Dependency rule

A crate may depend only on crates in **lower** layers. Crates in the same layer
never depend on each other; layer 2 systems talk only through layer 1 data.
This rule is what makes local optimization possible: `hive-mesh` can be
rewritten without `hive-physics` noticing.

A game is two packages (ADR 0035): the game, in layer 5, which uses only
`hive-api` (its tests may use `hive`), and a launcher, the program that opens
the window, in layer 6, which may use `hive`, `hive-api` and games. `hive-api`
depends on no other HIVE crate and is a dependency only of `hive`, which hosts
it, of games and of launchers.

The test `crates/hive/tests/layers.rs` checks the rule on every workspace
member, for every dependency kind, dev-dependencies included. It also fails
when its crate → layer table and the crate map above disagree, so neither can
change alone. Breaking the rule needs an ADR, never a change to the test's
table alone.

## Contracts

The interfaces that stay stable while implementations behind them change.
Each is defined (in code, with docs) by the milestone listed.

1. **World access** (`hive-world`, M3). `World` reads and writes blocks by
   `WorldPos` (one at a time or in batches), or a whole region by an order
   (`World::fill` with a `Fill`: a box or a ball, the block to write and over
   which blocks; M18, ADR 0045): its part in the chunks named is one change
   with one version, and `Fill::apply` writes blocks that are in no world.
   `Chunk` lets a reader get a block
   or iterate all of them, or take its blocks without the versions
   (`Chunk::content`); a whole chunk is written at once from a
   `ChunkBlocks`, the blocks without a version that other crates may fill
   (`World::replace_chunk`, M6: equal blocks are no change, and all air removes
   a chunk that has non-air blocks, while one already emptied stays). Every
   chunk carries a version from one counter of the world, so a reader that kept
   the version it saw learns which chunks changed (ADR 0013; events for single
   blocks come with the first consumer). Each border of a chunk, the layer of
   blocks touching one of its `Face`s, carries the version of its last change
   too (`Chunk::border_version`, M8, ADR 0023): all of a chunk that the mesh of
   the neighbour there reads. Chunks are shared without copying
   (`World::share_chunk`, M7): what was given never changes, since a write to a
   shared chunk goes to a new one. A whole chunk can be taken out
   (`remove_chunk`), a change with a version of its own,
   and `World::version` tells whether anything changed at all. The bytes of all
   the chunks' block arrays are a sum kept as they change (`World::heap_bytes`,
   M17). A chunk of a
   single block is stored as that one id (M8b): `Chunk::uniform` tells which,
   and `ChunkBlocks::compact` makes blocks written one by one take that form, as
   generation does; a write by position of another block expands it and never
   compacts, and equality compares blocks, not forms. A chunk, a whole one or
   one border of it, and a block id turn into bytes and back to reach another
   copy of the program (M16, ADR 0043): bare ids, for one running program,
   never a format. An array of blocks goes as its runs of equal ids in storage
   order (M17), or as every id when it has more than 8 000 runs; a border and a
   chunk of a single block go as they are. No system reads chunk
   storage directly, so the storage format can change (one id or a flat array →
   palette → octree) freely.
2. **Jobs** (`hive-jobs`, M7). Heavy work (generation, meshing, light
   propagation) is submitted as jobs. Systems never spawn threads, so the same
   code runs on native (thread pool) and web (Web Workers and time slices).
   `Jobs` is a
   cloneable handle to a first-in, first-out queue; each system submits through
   a `JobGroup<T>` of its own and takes each result with the time its job took.
   There are no priorities and no cancelling, and a job is pure and short,
   about 1 ms at most (ADR 0020). A job may also be data, a `PortableJob`,
   which turns itself and its output into bytes and back so that it can run
   in another copy of the program (ADR 0043). A group takes it with
   `submit_portable` and a `finish`, which adds to the output what need not
   travel. On native, and in a pool of `Jobs::inline`, it runs as a closure
   does, `finish` after it, and no byte is made. In a pool of `Jobs::new` on
   the web it runs in a Web Worker: a second instance of the page's own
   program, with imports that throw, started by a script embedded in
   `hive-jobs` (`web.rs`, `worker.js`). The first such job makes the workers
   (the logical processors less 2, between 1 and 4); `run_pending` sends them
   up to 16 jobs each, in one buffer a message, and runs on the page's thread
   what none will take: closures, or every job while no worker is ready or
   after `set_workers(false)`, which the panel's `web workers` switch and the
   benchmark's `workers=0` call. `finish` runs on the page. `Jobs::threads` is
   the workers taking jobs, and `take_message_time` what receiving their
   answers cost the page's thread. Workers are never required: one that cannot
   start or fails is dropped and its jobs return to the queue, `wait_next`
   runs here what they hold, and a job that panics in one panics the page,
   with its message, when its result is taken. `hive`'s generation, meshing and
   map of the biomes are such jobs (`GenerateChunk` in `streaming.rs`,
   `MeshChunk` in `client/chunks/streamed.rs`, `Band` in
   `client/biome_map.rs`); the encodings lie with the data they read
   (`hive-world`, `WorldGenDef` in `hive-worldgen`, `ChunkSnapshot` and
   `ChunkMesh` in `hive-mesh`), and the gate `mesh-wasm` meshes from bytes in
   WebAssembly with every import throwing. Decoding a saved edit stays a
   closure. A worker keeps the generator of the job it decoded last, a chunk's
   or a band of the map's, and reuses it while the definition is the same, so
   that the column heights it keeps serve the other chunks of a column.
3. **Render graph** (`hive-render`, phase 3; a fixed pass list until then).
   Every visual feature is a pass that declares what it reads and writes. A
   feature can be turned off, replaced or measured on its own.
4. **Quality settings** (each crate, M1). Each feature exposes its levels
   (off/low/medium/high/ultra) and a time budget. One settings struct per crate,
   gathered by `hive`. The pattern lives in `hive-diagnostics`, the one layer
   every crate sees: a struct implements `Settings` and lists its fields (a
   toggle, a `Quality`, one of a fixed list of options as an index, a time
   budget keyed by the `Metric` it limits, a number in a range described by a
   `Slider`: label, range, default, whether it is logarithmic and whether the
   player holds it) to a
   `SettingsVisitor`, which the debug panel implements, so no crate knows the
   UI. A visitor may write any value: a struct with a choice maps an index out
   of range to its default, and one with a number clamps it to the range and
   takes one that is not finite as the default. A struct does not reset
   itself: whoever holds the values knows their defaults and puts them back
   (`hive`, ADR 0047). A struct knows nothing of games: `hive`
   lays over its sliders what a game asked for and what the player holds (see
   "Simulation and presentation"), and the default it shows is then what the
   game asks for.
5. **Metrics** (`hive-diagnostics`, M1). Every system reports its time per frame
   under a stable name (`mesh`, `render.shadows`, ...): a `Metric` constant,
   checked at compile time, recorded into the `Metrics` that the caller passes
   (no global recorder, ADR 0008), which keeps the mean and maximum over the
   last second. Optimization claims are backed by these numbers or by
   benchmarks. The GPU's times of the renderer's passes are metrics too
   (`gpu.scene`, `gpu.ui`), where the device has timestamp queries (ADR 0041).
6. **Game API** (`hive::Game`, from M0; `hive-api`, M12, ADR 0035: the trait
   `Game`, `Setup`, `World` over the trait `Host`, and their types, which `hive`
   implements and re-exports). What games may do,
   shaped so it can cross a WebAssembly boundary (ADR 0003): handles instead of
   references, fixed entry points instead of callbacks, plain data, batch calls,
   and game state kept outside the game's code: the engine owns the world and
   the parameters, and a game gives its own state as bytes to `Game::save` and
   takes it back in `Game::restore` (both optional, ADR 0032). These rules hold for everything
   `hive` offers games from M0 on, so that moving games into hot-reloadable
   modules at M12 changes no engine system.

   A game **edits a whole region with one order** (M18, ADR 0045): in `tick`,
   `World::fill` with a `Fill`, a `Shape` (a box of at most 257 blocks a side or
   a ball of radius at most `MAX_FILL_RADIUS`, 128), the block to write and
   `Over` which blocks (any, those listed or all but those); `FillError` for an
   unknown block or a shape too large, and then nothing is written. The order
   does what it would do if all it reaches were loaded: a loaded chunk changes
   at once, and one that is not is *owed* the order, in the terrain asked for,
   and gets it before it is loaded or, out of reach, in the save; until then it
   reads as not loaded. It crosses the module boundary as the import `fill`, a
   new one, so it did not raise `wire::ABI`.

   A game **declares biomes** (M20, ADR 0049) in `init`, as it does blocks:
   `Setup::biome` with a `BiomeDef` (a `namespace:name`, a map color, a
   `Climate`, the `TerrainDef` of its land and, optionally, the `HighGround`
   above a height), at most 256. It refuses a name that is malformed, `hive:` or
   repeated, then a 257th, then a block that is neither air nor declared before.
   The terrain a game asks for in a tick is then `Land::Biomes(BiomeLayout)`, the
   size of the climate's zones and the width of the blend, instead of
   `Land::Hills(TerrainDef)`; with no biome declared it is
   `StreamError::NoBiomes`.

   A game **declares trees** (M21, ADRs 0051 and 0052) in `init` too:
   `Setup::tree` with a `TreeDef` (a `namespace:name`, a trunk block and its
   lowest and highest height, optionally a `Crown` of leaves as a ball or a cone,
   the spacing to other trunks, the surface blocks it stands on and the biomes it
   grows in, each a `Growth` with a density), at most 256. It refuses a name as a
   biome's, then a 257th, then more than 16 surfaces or 64 biomes
   (`TreeTooLarge`), then a trunk, leaves or surface that is not a block declared
   before (air included), then a malformed name of a biome. A biome nobody
   declared is no error: the engine warns in the log and leaves it out. The tick
   scales every density with `BiomeLayout::trees`, 0 to 4. Trees grow only in a
   land of biomes and are part of its terrain, so changing them shows another
   terrain with its own edits. Since the bytes of `init`'s answer and of `stream`
   changed, `wire::ABI` is 3, and a module built before is refused until built
   again.

   A game also **asks for the engine's values** (ADR 0038): in `tick`,
   `World::set_setting` or `set_settings` (a batch, checked whole first) with a
   `Setting` of `hive-api`, which has a name, a range and a default, and
   `World::setting` reads it back. A value out of range is clamped, one that is
   not finite is a `SettingError`. A setting crosses the module boundary as one
   byte, its place in `Setting::ALL`, so a new one goes at the end and leaves
   `wire::ABI` alone. What is the player's alone has no `Setting`. The echo,
   the game's volume and the save interval are seven of them, and the sky
   (ADR 0048) the 21 after them, from `SkyAmount` (0 by default: no sky, only
   the frame's clear color) to `BodyBend`: the colors of the horizon and the
   zenith as three sRGB channels each, the clouds' cover, altitude, cell size
   and brightness, the wind along x and z, and the body's heading and elevation
   (in degrees; together by default where the fixed light comes from), radius,
   color, `hole` and `bend`.

   A game runs **linked** or **hosted** (ADR 0035), from the same source. A
   `hive::Runner` runs a `Program`, which is every `Game` and `ModuleGame`, an
   instance of the game built as a module. A module exports `hive_abi`,
   `hive_buffer` and one function per entry point of `Game` (`hive_init`,
   `hive_tick`, `hive_present`, `hive_save`, `hive_restore`), which
   `hive_api::module!` defines, and imports from the module `hive` one function
   per method of `Host`, and `panic`; the messages are those of
   `hive_api::wire`. `hive` answers the imports with the `WorldState` a linked
   game writes, during `hive_tick` only, declares again what `init` sent in a
   `Setup` of its own, and takes the game's state as it starts and every second
   of ticks. A module that fails (`GameFault`: a panic, bytes that do not
   decode, an address outside its memory) pauses the game (`Runner::fault`,
   ADR 0036): no tick runs, `present` keeps the last picture and `save` gives
   no files. One that fails as it starts stops it from starting.

   `Runner::reload` swaps the module of a hosted game (ADR 0036). The old state
   is saved (or, after a fault, the last one taken is used), the new module's
   `init` is started with the names of the blocks and textures the world has
   (`KnownNames`, part of the request of `hive_init`) and it takes that state
   back; if any of this fails (`ReloadError`) the old module goes on. A known
   name keeps its id, a new one takes the next, a block no longer declared
   turns solid magenta and a texture no longer declared keeps its layer. The
   world gets the new registry, the streaming too, and a number that tells the
   mesh cache to make its `BlockTable` again; chunks, edits and the stream stay.
   Parameters keep their values by name, held buttons and waiting sounds are
   dropped.

   The window takes new modules with `hive::run_module(game, updates, config)`
   (`client/modules.rs`): `run` for a `ModuleGame`, with a channel of
   `ModuleUpdate`s (`Building`, `Ready(Module)`, `Failed`) that whoever builds
   the game sends. Updates are followed at the start of a frame. A swap runs the
   two halves of `reload` with the new textures and sounds decoded between
   them, so that a bad one refuses the module; then the textures are uploaded
   again and the audio takes the new clips, keeping the old ones until no sound
   plays. A texture no longer declared keeps its layer, as solid magenta if the
   declared ones have another size. The panel's group `game`, at the top of its left window, shows
   the last thing that happened (`GameStatus`: running, building, reloaded,
   why a module was not taken, or why the game is paused), and the group `save`
   says that nothing is being saved while it is paused. The log has the same,
   with the time a swap took and that of the whole frame that held it. A first
   module that does not start ends `run_module` with `RunError::Module`
   (`RunError::Setup` for a refused declaration) before any window.

   A page has no files and runs no cargo, so it takes its module from the
   server with `hive::run_served(served, options, config)` (`client/served.rs`,
   ADR 0037), web only: `Served` gives the addresses of the module and of the
   *build file* beside it, text in UTF-8 with the line `hive-build 1`, the
   page's version, the module's version and why the last build failed, if it
   did. The page reads it as it starts and twice a second, and calls
   `run_module` once, with the first module. A changed text with a new page
   version reloads the page; otherwise what it brings is sent to the running game
   as a `ModuleUpdate`: an error as `Failed`, and else the module, fetched, as
   `Ready`. There is no `Building`. A page that finds no build file
   in its first two looks stops looking. A first module that cannot be fetched
   or does not start is shown in the page (`RunError::Fetch`,
   `RunError::Module`), and the next change of the build file reloads the page.

   A game is a module by building its crate for `wasm32-unknown-unknown` with a
   feature that calls `hive_api::module!(create)` (`sandbox-game`'s is
   `module`). Its launcher does that: under `cargo run` it builds the module
   with cargo and watches the game's `src/`, `assets/` and `Cargo.toml`, on a
   thread of its own (not a job of `hive-jobs`: it waits and runs cargo for as
   long as the program lives), sending the updates; elsewhere it loads the file
   beside the program, which `scripts/dist.sh` puts there
   (`examples/sandbox/src/rebuild.rs`). For a page, the module and its build
   file are written by `examples/sandbox/build-module.mjs`, a `post_build`
   hook of Trunk's (`Trunk.toml`, which turns Trunk's own reload off): it
   builds the game with cargo, drops the debug information and, when the build
   fails, keeps the module being served and writes the error. With
   `SANDBOX_DIST=1`, which `dist.sh` sets, a failure fails the build and there
   is no build file. The web program itself does not contain the game.

### Swappable implementations

Inside a crate, algorithms that will be optimized sit behind a trait, with
tests and a benchmark that every implementation shares:

```rust
pub trait Mesher: Send + Sync {
    fn name(&self) -> &'static str;
    fn mesh(&self, view: &ChunkView<'_>, out: &mut ChunkMesh); // clears `out` first
}
// NaiveMesher → CullingMesher → BinaryGreedyMesher: same tests, same benchmark.
```

A `ChunkView` is a chunk, its six face neighbours and a `BlockTable`, borrowed
from the world; a `ChunkSnapshot` holds the same, to be meshed off the main
thread. `ChunkMesh` and `MeshQuad` are defined by `hive-mesh` and uploaded by
`hive-render` as they are (ADR 0014). A `ChunkMesh` is one `MeshQuad` a face, a
rectangle of whole blocks, in 8 bytes (ADR 0042): its lowest block, size and
face, and its `FaceLook`. The `BlockTable` holds each face's `FaceLook`: its
color clamped to 0–1 and rounded to 256 sRGB steps a channel, and its texture
layer. Cubes and meshes are drawn with the rounded color.

The culling mesher reads how a chunk is stored (M8b). Air stored as one block,
and a buried chunk (`ChunkView::is_buried`: it and its six neighbours are each
stored as one opaque block), give an empty mesh at once; of another opaque
chunk stored as one block it visits only the borders. The mesh is the one the
same blocks in an array give.

The binary greedy mesher (M14, ADR 0039), the one the client draws with by
default, makes the culling mesher's faces and
merges the neighbouring ones of one plane that look the same (equal color and
texture on that face, the color as a mesh can hold it) into rectangles, which
stay inside their chunk. It finds the visible faces 32 blocks at a time, in
`u32` rows rearranged for each axis; cut into unit faces its mesh is the culling
one, which the shared tests check.

The old implementation stays as long as it is useful as a reference in tests.

## Cross-cutting rules

### Coordinates

Each coordinate space is its own type, in `hive-world`: `WorldPos` (block in
the world, any `i64` on each axis), `ChunkPos` (which chunk, a cube of
`CHUNK_SIZE` = 32 blocks, ordered by x, then y, then z) and `LocalPos` (block
inside a chunk, `0..32`). Conversions are explicit functions
(`WorldPos::chunk`, `WorldPos::local`, `ChunkPos::origin`,
`ChunkPos::block`); negative positions floor, and `ChunkPos`
only holds the chunks that contain an `i64` block (−2^58 to 2^58 − 1), so no
conversion overflows. Mixing spaces is a compile error, not a visual bug.

The Game API has its own `WorldPos`, `ChunkPos` and `LocalPos`, as it has its
own block and texture ids, rays, boxes and terrain definition, in `hive-api`,
which depends on no engine crate (ADR 0035). `hive` converts them
(`crates/hive/src/convert.rs`) and checks every id a game gives, which may be
any number.

What an `i64` leaves to the code (ADR 0024): a squared distance between chunks
can pass it, so compare each axis first or square in `i128`; terrain is
computed in `f64`, exact up to 2^53 blocks, and loses detail beyond; drawing
still turns positions into `f32` (ADR 0010).

### Native and web

Every milestone builds for `wasm32-unknown-unknown`. On the web there are no
threads by default, no `std::fs`, no `std::time::Instant`, and GPU setup is
async. Code that differs per platform lives in `hive-platform`, `hive-jobs` or
`hive-module`, or in the module's side of `hive-api`, which exists only in
WebAssembly (ADR 0034), behind `cfg(target_arch = "wasm32")`, never scattered
through systems. Outside them there are two exceptions. One is a launcher (ADR
0037): the sandbox's `main.rs` has a `cfg` that picks which half is built, the
desktop's, with the command line and cargo, or the page's. The other is for tests
only: the example that plays the sandbox's module in Node (`play_module` of
`sandbox-game`) is empty on native, and its `wasm-bindgen` is a `wasm32` dev
dependency.

On the web `hive-jobs` runs jobs that are data in Web Workers (contract 2),
which need no shared memory and no header from the server. Code such a job runs
must not call the browser (no clock, no log, no `web-sys`). What only the
browser runs of `hive-jobs` is tested in Node: `tests/web.rs` builds
`examples/job_cases.rs` and dresses Node's worker threads as the browser's
`Worker`, so that the real `worker.js` runs.

### Saves

A world is saved as a set of small files (ADRs 0030, 0031): `world.hive` for
the parameters and the game's own state, and one file per region of 16³ chunks
that has edits, for each terrain. `hive-persistence` turns edits into these
files and back and does no input or output, so a build without a window uses it
as any other does. Every file stands alone, with its format version, the block
names its chunks use and a checksum per record, so any subset of a save's files
opens. Blocks are names on disk, never run-time ids, and released versions of
the format stay readable, which a committed save of each version
(`crates/hive-persistence/tests/saves/`) checks. `hive` keeps the edits of the
chunks that leave the world in a `hive_persistence::Save`.

Storing the files is `hive-platform`'s (`storage`, ADR 0032): a directory per
save under the user's data directory on native, written by a thread of its own,
and an `IndexedDB` database on the web, one transaction a write. One window, tab
or process at a time holds a save. A write does not wait; it replaces each file
whole, in the order given, and what it cannot store is kept for the next one.

In `hive`, `Runner::open` starts a game over the files of a save and
`Runner::save` gives back those that changed, in any build, without storing
them. Opening reads the files, runs `init`,
adds the blocks the save names and the game no longer declares (solid magenta,
under their names, ADR 0030), gives the game its bytes in `Game::restore` when
the save has a `world.hive`, puts the chunks of a world that never streamed into
the world, and sets the parameters still declared, clamped, for the first tick.
Saving happens between ticks: the chunks written since the last one are
encoded, `Game::save` gives the game's bytes, and only files that differ come
out.

The window does both for a game that names a save in `Config::save`
(`client/saving.rs`). It opens the storage before the window, on the web in a
task that then starts the rest, and goes through `Runner::open`. After the ticks
of a frame it saves once the interval of the panel's group `save` has passed (5 s
by default, 1 to 60, which a game may ask for, `Setting::SaveInterval`); it saves too when the loop falls asleep or the window is
hidden, and as the loop ends, where native waits for the storage; before these
saves, not the periodic one, it completes the owed orders
(`Runner::finish_orders`). A write that
fails stays on the panel in red and is tried again at the next save. With
nowhere to store saves (`StorageError::Unavailable`) the game runs unsaved and
says so; a save that is held, cannot be read or that the game cannot open ends
`run` with `RunError::Save` and writes nothing. The panel also says when the
terrain in view was edited with another generator version. The metric `save`
is what saving took in a frame that saved. Benchmarks and screenshots open no
save: `Screenshot::save_status` only draws the group with the line it is given,
as `Screenshot::game_status` does with the group `game`.

### Simulation and presentation

Single player is a local server (ADR 0004). The simulation (world, game
logic, physics) advances in fixed ticks and owns the game state; presentation
(rendering, audio) reads it, interpolates between ticks, and never changes it.
Input becomes commands that the simulation applies. The simulation and its
loop build without a window or a GPU.

The default tick rate is 30 Hz (`hive::TickRate`, 1 to 240 Hz). A game
implements `hive::Game`: `tick` advances the simulation and receives the
world as `&mut hive::World`, `present` (which takes `&self` and a
`PresentInput`) describes the current frame, interpolated
by the fraction of a tick that has passed. `hive::FixedClock` turns frame
times into tick counts. `hive::Runner` is the loop without a window: it takes
frame times, button events, mouse motion and the loudness of the player's
voice (`InputCollector` folds them into one `TickInput` per tick), runs the
ticks the clock owes, and fills the `Frame` to draw.

The voice reaches a game as `TickInput::voice`, a `hive::Loudness` from 0 to 1
(ADR 0029), reported with `Runner::input_voice`; a game never gets the samples.
A tick gets the highest loudness reported since the previous tick's input was
taken, or that tick's again when nothing was reported, so the ticks of one
frame agree; losing the focus does not change it.

The samples themselves go only to the mixer. `hive-audio` takes them from the
capture's thread through a ring of atomics that neither side waits on
(`Voices::microphone` gives a `MicrophoneJack`, whose `connect` gives the
`MicrophoneFeed` that writes), reads it at a speed corrected by at most 0.5 %
to join the two devices' clocks, gives it to the reverb and nothing else, and
measures its loudness (`Voices::take_loudness`). `hive-platform` captures the
samples (`microphone::Microphone`: `cpal` on native, `getUserMedia` and an
`AudioWorklet` in a browser).

The client joins them (`hive`, `client/audio.rs`). Before the ticks of each
frame it opens the microphone while the `audio` setting `microphone` is on (off
at every start), the loop is awake and the sound output is open, and reports
the loudness: zero until the open microphone has measured one. Falling asleep
or hidden releases the device at once. A refused or lost microphone (one lost
just before the release included), an output that will never open and an output
lost while the setting is on turn the setting off, so that only the player turns
it on again. The gauge `audio.voice` is the loudness in percent. Screenshots and benchmarks open no microphone.

A game declares **textures** in `init` with `Setup::texture(&TextureDef)` (a
name, the bytes of a PNG and, optionally, the path they came from, ADR 0016;
`hive::texture!(name, path)` embeds a file of the game's crate) and gets a
`TextureId` for each, from 0. `Setup` checks names and count only, and
`Simulation::textures()` gives the definitions. The client decodes them into
one texture array right after `init`, in `run` and `screenshot`, and stops
with `RunError::Texture` or `ScreenshotError::Texture`, naming the texture,
when one cannot be used; a headless build keeps the bytes and never looks at
them. A block shows them when its `BlockDef::textures` (a `BlockTextures`, one
id per face, `None` by default) says so.

A game declares **blocks** in `init` with `Setup::block(&BlockDef)` (a name,
textures or none, a debug color and whether the block is `opaque`, that is,
hides the faces of its neighbours that touch it, true by default and false for
`hive:air`; ADR 0012) and gets a `BlockId` for each, from 1: 0 is `hive:air`,
and the `hive` namespace is the engine's. Blocks and textures each have their
own names, apart from actions and parameters. After `init` the blocks a save
names and the game lacks are added (`Runner::open`, ADR 0030), the registry is
frozen, and `Simulation` builds the world from it (ADR 0013). Only a reload of a
hosted game replaces it, between two ticks (ADR 0036, below). `Setup` only
checks and keeps the declarations (`Declarations`); `hive` builds the registry
of `hive-world` from them. `hive::World`, of `hive-api`, is the Game API's face
of the world: `block`, `set_block` and `set_blocks` (a batch, applied in order,
checked whole first; `EditError` for an unknown block or a position not
loaded) and `fill` (a whole region by an order, contract 6), usable only in
`tick`, and a thin type over the trait `Host`.
`hive::WorldState` implements `Host` over `hive-world`; chunks, registry and
versions stay inside it for engine systems, which `hive` reaches through a
`pub(crate)` accessor. `Simulation::world()` and `Runner::world()` return it,
to be read from outside (`block`, `is_loaded`, `raycast`).

A game declares **sounds** in `init` with `Setup::sound(&SoundDef)` (a name and
the bytes of a WAV file, ADR 0027; `hive::sound!(name, path)` embeds one) and
gets a `SoundId` for each, from 0, at most 1024, with their own names.
`Simulation::sounds()` gives the definitions. In `tick` it asks with
`World::play_sound(&SoundPlay)` for one to be played once at a position, with a
volume (clamped to 0..=4) and a pitch (0.25..=4); `PlayError` for an unknown
sound or a number that is not finite. The call only records the request. Whoever
runs the loop takes them with `Runner::take_sounds`, in any build; they wait
through any number of ticks, at most 256, and further ones are dropped. A game
cannot read them back.

The client decodes the files after the textures and stops with `RunError::Sound`,
naming the sound, when one cannot be used; `screenshot` decodes none, and neither
it nor a benchmark opens a sound output. What is heard is presentation
(`client/audio.rs`): after `present`, each frame takes the requests, casts rays
from the frame's camera for muffling and for the reverb (`hive-physics`) and
gives `hive-audio` (the mixer, ADR 0028) the results as numbers, while
`hive-platform` owns the device the mixer fills. The output opens when the
renderer is ready, on the web at the first press; it is opened again if lost and
paused while the window is minimized or hidden. With no device the game runs in
silence.

A game finds the block a player looks at with `World::raycast(&Ray) ->
Option<RayHit>` (ADR 0022): the first block that is not air, its distance and
the block crossed just before it, where a new block goes. The ray ends, with no
hit, at the first chunk that is not loaded. The walk is `hive-physics`'s.
The outline of that block is not the game's to draw: it sets `Frame::target` (a
reach and a color) and the client casts the same ray from the frame's camera
each frame (`client/target.rs`), in the window and in screenshots, so it does
not trail the view by a tick; the box is the block grown by 0.002 on every
side. `Frame::crosshair` (a color) asks for the cross in the middle. Both are
`None` by default.

The settings a game asked for (`Setting`, contract 6) are held by the
`WorldState`, one `f32` each, for one tick: `Simulation::step` puts back the
defaults before `Game::tick`, as it clears the moves, and keeps the values it
took away, those of the tick before. So a frame that owes no
tick, a paused game, a sleeping window and a reload keep what the last tick left
(after a fault, what the failed tick had set) until a tick runs, and before the
first tick there are the defaults. Nothing saves them. `WorldState::setting`
reads them from outside.

The window and screenshots apply them (`client/tuning.rs`). `Tuning` takes the
values from the world after the ticks of each frame: for the settings of the
sky, those in the panel's group `sky`, the value the clock's `alpha` of the way
from the tick before to the latest, the body's heading and elevation the short
way round (ADR 0048), and for the others the latest. It keeps those the player
holds, which do not glide: one edited on the panel stays until it is put back to not changed (its
dot, its group's `reset` or `reset all`) or the end of the program, over a
reload too. It lays both over the crates' settings
structs, which know neither: `Tuning::over` gives a `Settings` whose sliders
that have a `Setting` show the held value or the game's, and `Tuning::settle`
writes them into the structs before the save and the sound read them, with the
panel hidden too.

The sky is the client's `SkySettings` (`client/sky.rs`), which says what the
scene's `SceneSky` and `SceneLight` are: colors to linear, angles to a direction
(heading 0 is -Z, positive turns left), and no sky at an amount of 0. The light
goes from the fixed direction to the body's by the amount, and its strength is
1 while the body's elevation has a sine over 0.1, 0 under -0.1 and smooth
between, in the same measure. `CloudDrift`, beside it, adds once a frame the
wind in force over the cloud size times the simulation's time since the last
call, `(tick + alpha) / rate`, in cells: presentation, which nothing saves and
no tick reads. While no tick runs the clouds stand still. A screenshot adds the
wind of its ticks once.

**Changed values** (ADR 0047). `Tuning` is also the one place that knows which
values differ from their default. Its creation visits a default of every
settings struct, which gives the defaults of toggles, qualities, choices and
budgets; a slider says its own (the game's, for one with a `Setting`), and a
parameter's is as declared. `Tuning::read` gives each value's state (not
changed, or what it is) and default, in the panel's order, from the structs
as the panel is given them, so that a held value is changed even if equal to
the game's. `Tuning::reset` puts back one value, a group or all of them: it
writes to the structs themselves, lets go of what is held, and gives a
parameter its default through `Runner::input_param`. The microphone is turned
off by it and never on. `Tuning::write` writes one state into the value of a
name the same way, and passes over a name that nothing has.

**Undo and redo** (`client/edits.rs`). A run of the panel reads the states
before it draws and again after, and what differs is an edit (name, before,
after); a reset's edits are read by the window around it. An edit joins the
last step only if that one is of the same value and still open: a step stays
open while the primary button is down or the field it started in has the
keyboard (the search field is none), so a drag or a typed number is one step
and two clicks are two. A reset is one step. A new edit empties redo, 100
steps are kept, and undo and redo write by name, so a parameter gone after a
reload is passed over. The microphone is in no step. Values given at the start
are none either. `DebugPanel` keeps the steps; the window takes from them.

**Values by name** (ADR 0047). Every value has one name: a parameter its own, a
field `<group>.<label>`, as the panel draws it, without a unit
(`audio.muffled_cutoff`, `frame.frame_budget`); no crate declares it.
`hive::Values` is the list `name=value,...` (`client/values.rs`, which also
reads and writes each kind of value), held as texts since parameters are known
only after `init`. `Config::values`, `Benchmark::values` and
`Screenshot::values` are written by `Tuning::set` before the first tick, over
what the benchmark or the screenshot states and what a save restored: into the
structs themselves, a setting with a `Setting` held, and parameters through
`Runner::input_param`. Every struct is searched, shown on the panel or not. A
wrong name or value, or the microphone, ends the run (`RunError::Value`,
`ScreenshotError::Value`) before any window; only a drawing the world cannot
draw is found later, after the first tick. The sandbox takes the list from
`--set` on desktop (the window, `--screenshot`, whose file then ends in
`-changed`, and `--benchmark`) and from the word `set` of a page's address, read
as written, with nothing percent-decoded. `--view <x,y,z,yaw,pitch>`, and the
page's word `view` without `benchmark`, are the sandbox's own: its launcher
refuses a wrong one and hands the text to the game as its option `view`
(`examples/sandbox/src/view.rs`), so the engine knows nothing of it.

With `collision boxes` on (the panel's `physics` settings group,
`PhysicsSettings`, the app's like `chunks`; off by default, ADR 0026) the
client also outlines, in the scene (what is in front hides them), each box
`World::move_box` moved in the
latest tick, in yellow, `alpha` of the way along its move (the clock's, the one
`present` got, so a camera interpolated the same way does not tremble against
it), and each block that stopped one, in red, grown like the target's box, which
is drawn last (`client/bodies.rs`, one function for the window and for
screenshots, where it is `Screenshot::collision_boxes`).

A game moves a player, or any upright box, with `World::move_box(&BoxMove) ->
Moved` (ADR 0026): the box goes along y, x and z until a block or a chunk that
is not loaded stops it, and the result says which axes were stopped, whether it
stands on a block and how it started; one that does not start free does not
move. The walk through the blocks is `hive-physics`'s; gravity, speeds and the
body's state are the game's. The world keeps the moves of the latest tick
(where each box was and ended, and its size; none for an invalid request) and
the blocks that stopped them, for the engine's debug view; `Simulation::step`
clears them before `Game::tick`.

A game gets **terrain** by asking for it in `tick` (ADR 0025):
`World::stream(&WorldGenDef, &StreamArea)`, where the definition is the seed and
the land (ADR 0049), either the hills' settings, blocks included, or the layout of
the biomes, and the area a centre and a radius in chunks, at most 16. The world
state keeps the engine's copy of the declared biomes, sorted by name, with their
map colors, and of the trees, built after them since a tree's undeclared biomes
are left out, and joins both to the layout; a reload replaces them, and equal
ones regenerate nothing, since the colors are no part of the definition. Two biomes of
one climate are logged as a warning, where there is a client to log it. The unit
is the **chunk**, and the shape a sphere. The call only records the request (`streaming.rs`), and `Simulation::step` does the rest
around `Game::tick`: before it, the chunks whose jobs are done come into the
world (`World::replace_chunk`), until 64 of them are stored as an array of
blocks (a single-block one, air included, costs almost nothing and does not
count); after it, a share of the chunks beyond `radius + 2` of the centre's, in a
straight line in all three axes, leaves and the nearest missing ones within `radius + 1`
are submitted to `hive-jobs`, one job a chunk and at most 256 in flight. So
every chunk within `radius` gets its six neighbours; one past the edge of the
world counts as loaded. The nearest missing are found by a walk over the offsets
from the centre, nearest first, that goes on from where it stopped. The chunks
that are too far, the stale ones beyond `radius + 1` included, wait in a
first-in, first-out queue, filled when the request changes (after a move alone,
from the chunks the move may have put out of reach; after a new radius or
definition, from all the loaded ones), and a tick unloads 64 of them, or an
eighth of the queue if that is more (ADR 0044). One that waits is loaded like
any other, can be read, written and saved, and stays if the centre comes back
before its turn. In the walk, when the
centre moves, it steps back only past what the move may have brought into reach.
A new definition, or a result made for an old one and still wanted, starts it
over. *What* a chunk holds depends only on the request; *when*
it arrives depends on the machine. `World::is_loaded` says whether a position's
chunk is there, which says nothing of the chunks above or below it: reading
elsewhere gives air and writing there is refused. Edits are kept per terrain,
that is per seed and settings after clamping (ADR 0031). A chunk the game wrote
to is encoded into the world's `Save`, under the terrain it was loaded with,
when it leaves or is replaced and when the world is saved, and when it is
wanted again its job decodes it
instead of generating it. A different definition
regenerates everything from the centre outwards, the old chunks staying until
replaced; a write to one of them belongs to the old terrain, and asking for that
definition again brings its edits back. The generator that is replaced forgets
the column heights it kept, since the orders still owed to its terrain keep it
alive. An order (contract 6) that reaches
chunks that are not loaded leaves each owed it, under the requested terrain,
with the definition it was given under (M18, ADR 0045). Before the walk, the
owed chunks get jobs, at most 128 in flight, half of the 256, one a position
whatever the terrain; wanted or not. A result whose terrain and chunk are owed
gets the orders, oldest first: if they changed it, it comes into the world,
edited and unsaved, when its terrain is still the one asked for and it is
wanted, and otherwise goes into the `Save` and never into the world; if they
did not, it comes into the world only when its terrain is still the one asked
for, and is not saved. It counts
as 4 of the 64 mixed chunks a tick takes. No chunk loaded with a terrain is
owed an order in it. A request is refused, leaving the previous
one, when it names an unknown block, asks for biomes without any or its radius is
above 16 (`StreamError`). A
world that never calls `stream` is loaded everywhere. `Runner::run_jobs` runs
the jobs where there are no threads (the window calls it each frame), on the
web after sending the workers those that can leave, and
`Runner::finish_loading` waits for all of them, owed chunks included, and
unloads all that waits (screenshots, tests); `Runner::finish_orders` waits
for the owed ones alone, and is for the last save, since owed orders are not
saved. The client
shows the gauge `worldgen.chunks`, the chunks of the results taken in the frame,
once there are any, and the timing `worldgen`, the time their jobs ran (not time
of the frame); a chunk decoded from a saved edit counts in both.

A game also declares **parameters** in `init` (`Setup::param(name, min..=max,
default)`, ADR 0007): `f32` values that tools, such as the debug panel, change
while it runs. A change is clamped to the range and reaches the game as
`TickInput::param(id)` on the next tick, never in the middle of one; the first
tick carries every parameter. Names are shared with actions. `Runner::step`
runs exactly one tick with the collector's input and leaves the clock alone,
for callers that need a tick count regardless of the tick rate (screenshots).

`hive` has a Cargo feature `client`, on by default: it adds `hive::run`, which
opens the window (`hive-platform`), starts the renderer (`hive-render`) and
runs a `Runner` frame by frame, for desktop and web alike. Without it `hive`
depends on glam (ADR 0010), `hive-api` (ADR 0035), `hive-jobs` (ADR 0020),
`hive-module` (ADR 0034), `hive-persistence` (ADR 0030), `hive-physics` (ADR
0022, 0026), `hive-world` (ADR 0013) and `hive-worldgen` (ADR 0025) and no
other crate, so a dedicated server can use the simulation and `Runner`. The gate `headless` in
`scripts/check.sh` builds `hive` that way and fails if winit or wgpu show up in
its dependency tree, or if its direct normal dependencies are anything but
those eight.

**Space conventions** (ADR 0010). World space is right-handed with +Y up; one
unit is one block, one metre; angles are radians. A camera with the identity
rotation looks along −Z with +X to its right. The Game API uses glam types
(`Vec2`, `Vec3`, `Quat`), which `hive` re-exports as `hive::math`. A game
fills `hive::Frame` each frame with a `Camera` (position, rotation, vertical
field of view; `Camera::look_at` builds one), a list of `Cube`s, a `Target` and
a crosshair color (both optional);
`Runner::present` calls `Frame::reset` first, which restores the defaults and
keeps the cubes' allocation (it is built from `Frame::default()`, so a new
field is reset without being listed). `view_projection` sanitises the camera
it is given (a broken rotation is the identity, a non-finite position the
origin, the field of view clamped to 1–179 degrees), so a bad camera gives a
plausible picture rather than a blank frame. The app turns the `Frame` into a
`hive_render::Scene` (a `SceneCamera`, a slice of `CubeInstance`, the clear
color, the target's box, the crosshair, and the light and the sky that the
client's `SkySettings` say, `client/sky.rs`), reusing one
`Vec<CubeInstance>` between frames; `hive::screenshot` does the same.

**The frame's passes** (`hive-render`, a fixed list until the render graph of
phase 3). The *scene* pass clears the target to the scene's color and the depth
buffer to 0, then draws the cubes: instanced, 36 vertices each generated from
`vertex_index` in `cube.wgsl` (no vertex buffer), counter-clockwise front faces
with back faces culled, lit with flat per-face normals by ambient light and the
scene's one directional light (`Scene::light`, a `SceneLight`: the unit
direction towards it and a strength of 0 to 1, which multiplies the part that
depends on the angle; the shares of the two parts are constants in the shader). Depth is `Depth32Float`, reverse-Z with an infinite
far plane (ADR 0010): the projection is `view_projection`, the test is
`Greater`, the near plane is 0.05 m. The depth buffer is the target's size and
is made again when it changes. The camera uniform is 96 bytes: the matrix, then
a `vec4<f32>` whose `x` is the size of a pixel at distance 1,
`2 * tan(fov_y / 2) / height`, from the field of view the matrix takes, then a
`vec4<f32>` with the direction towards the light and, in `w`, its strength,
sanitised as `SceneLight` says (not finite: the default, towards (0.3, 1, 0.5)
at full strength, which `hive` gives every scene).
`mesh.wgsl` and `cube.wgsl` use it to draw **every face 1/32 of a pixel wider**
(`WIDEN`, ADR 0040): each corner is moved outwards along the face's `across`
and `up` axes (in `mesh.wgsl` found from the record's face and
`vertex_index % 4`), in
clip space after its own transform, by that fraction of a pixel at its
distance, and not at all behind the camera. Merged faces meet in T-junctions,
where rounding would otherwise leave single pixels of sky between them; a GPU
test counts those holes in the greedy mesh against the culling one, near the
origin and 9984 blocks from it. The meshes keep their whole-number positions.
`lines.wgsl` reads only the matrix. Once the fill of the cubes and the meshes is
done comes the sky (below). After the loose cubes the scene pass draws the
scene's *chunks* (`SceneChunk`: an origin, a size, a version and a
`ChunkGeometry`, which is either a list of cubes or a `ChunkMesh`). Cubes go
through the same pipeline: the renderer keeps one instance buffer per origin,
uploads a chunk's cubes only when its version differs from the stored one, and
frees the buffer of an origin the scene no longer has. A mesh goes through the
mesh pipeline (`mesh.wgsl`, the same light and the same winding and culling): the
renderer keeps a storage buffer per origin with the mesh's records, and the bind
group that reads it (group 2 of the mesh pipelines, made again whenever the
buffer is replaced), grown when too small and reused for a smaller mesh, with
the same upload rule. A mesh has no vertex buffer and no indices: `mesh.wgsl`
reads record `vertex_index / 4` and computes the corner `vertex_index % 4` of
it, the position and the color, decoded from sRGB by the curve `FaceLook` uses;
one index buffer serves every chunk, with the triangles `0 1 2  0 2 3` of each
quad, 64 KiB at first (2 730 quads), grown to the next power of two when an
uploaded mesh has more quads and filled for all it holds, and never shrunk; a
chunk draws its first 6 indices a quad. The records are `hive_mesh::MeshQuad` as
they are (`hive-render` depends on `hive-mesh` for it, ADR 0014, and on
`hive-assets` for the block textures, below; `hive-world` only as a
dev-dependency, to build meshes in tests), with chunk-local coordinates, so each
chunk drawn is one instance of a small buffer of origins, the pipelines' only
vertex buffer, rewritten every frame, picked by `first_instance`. A chunk that
changes kind of geometry at one origin is uploaded by one painter and freed by
the other. The gauge `render.chunk_uploads` is the number of uploads in the
frame (of either kind) and `render.triangles` the triangles the scene pass's
fill draws (12 a cube, 2 a quad of a mesh). A chunk's buffers grow to the next
power of two when what they hold outgrows them; a mesh that needs less than half
of one gets a new one of its size, and an empty mesh drops its buffer. The gauge
`render.chunks_kib` is what was asked of the device for every chunk's buffers,
drawn or not, and for the shared index buffer.
With `RenderSettings::frustum_culling` `On` (the default; a choice of the panel,
not one of the settings a game asks for) the chunks, of cubes or of meshes,
whose box is wholly outside the camera's view are not drawn (`culling.rs`): a
`SceneChunk` promises that its geometry lies inside the box of `size` blocks at
`origin`. The box is tested against the left, right, bottom, top and near planes
(there is no far one) of the same matrix the shaders get, computed once a frame,
with a slack of 2^-20 of the terms' absolute sum, so that rounding never leaves
out something the GPU would show; a box outside the view but outside no single
plane, near a corner, is drawn. A chunk left out keeps its buffers and is still
uploaded when it changes, so turning uploads nothing. The draw order does not
change, so the picture is the same to the byte. `Frozen`, the third choice, is
a debug view: it goes on culling with the frustum of the last frame drawn `On`
or `Off` (of its own first frame if there was none), so flying out of that view
shows what was left out; choosing `On` or `Off` lets go of it. Loose cubes,
boxes, the crosshair and the chunk borders are not culled. The gauges
`render.chunks` and `render.chunks_culled` count the chunks with something to draw that were drawn
and left out (an empty one is in neither), and `render.triangles` what is
drawn.
`hive`'s client feeds it from the world: `ChunkCache` (`client/chunks.rs`) keeps
each chunk's geometry in the mode of `ChunkDrawing` (`client/drawing.rs`):
`Cubes` (one instance per non-air block, M3), `NaiveMesh`, `CullingMesh` or
`GreedyMesh` (the mesh of `hive-mesh`'s mesher of that name; the default is the
greedy one). It
builds a chunk only when it has to: the chunk's version changed (the world's),
the mode changed, `remesh every frame` is on, or (in the mesh modes, which read
the six face neighbours) the version of a neighbour's border that touches it
changed, a neighbour appearing or disappearing with blocks there included (ADR
0023). So one block rebuilds at most 4 chunks in the mesh modes, its own and,
in a corner, three neighbours. In a world of more than
`MAX_DEBUG_DRAWING_CHUNKS` (8) chunks, and
in a streamed one, `cubes` and `naive` are not offered, since those two draw
every face and a large world would not fit in memory, and a streamed one has no
`remesh every frame`. The loop and a screenshot tell `ChunkSettings` each frame
what the world can draw (`ChunkSettings::offer`, `WorldKind`): the panel lists
only that, and a pick no longer offered is replaced for good, `cubes` and
`naive` by `greedy` and the remeshing by off. A value of
`Config::values`, `Benchmark::values` or `Screenshot::values` that the world
does not offer is held against it after the first tick (`drawing::check_given`)
and ends the run with `RunError::Value` or `ScreenshotError::Value`; `off` for
the remeshing is accepted. A world that grows large later only replaces the
pick. The cache still builds `cubes` and `naive` of a large world as `greedy`
(`ChunkDrawing::in_large_world`), whoever hands it the settings. A chunk
built in another mode than before starts from an empty mesh, so that the old
one's memory goes.
All of that is the *in place* way, on the frame's thread, for a world that does
not stream. A streamed one (`client/chunks/streamed.rs`) is drawn as culling or
greedy meshes, by the same rule, and `remesh every frame` does not apply to it. When the drawing changes, every chunk is listed again, as
after a changed look (ADR 0036), and drawn with its old mesh until the new one
arrives; a chunk no longer surrounded keeps the old one until it is again. A job
carries its drawing, and the result of another is dropped and its chunk looked
at again; an edit meshed in the frame uses the current one. Its chunks are
meshed by jobs of the simulation's pool (except those a game's write put out of
date, below), from a `ChunkSnapshot`, once they and their six neighbours are
loaded (one past the world's edge counts as loaded).
The stream keeps two logs of chunks, each numbered: one of those that arrived
or left, the last 32 768 (more than are loaded at view distance 16, so a jump
does not overrun a reader that falls behind), and one of those the game wrote
(one entry a chunk for a batch), the last 8192. The cache keeps the number it
has read of each, so nobody clears them and any number of ticks a frame loses
nothing. A frame reads the writes and the outdated results whole, and the other
log in parts of 64 entries: in the window (the cache has a limit of time of
1 ms; a test or a screenshot has none and reads everything, with no clock),
until it has read an eighth of what was unread and 1 ms has passed (ADR 0044),
so a chunk that left keeps its mesh until its entry is read. It rechecks each
changed chunk and its six neighbours: it drops the entries of those the world
no longer holds, and lists, nearest first, those that are surrounded and out of
date. A listed chunk is asked again whether it is surrounded before it is
meshed, by a job or in the frame, since a neighbour may have left unread; its
return lists the chunk again. The cache looks at every chunk only the first
time and when a log no longer reaches back that far (the first `stream` resets
both, having emptied the world). A buried chunk
(`ChunkView::is_buried`) gets its empty mesh during the recheck, unless a
game's write is what buried it, which waits for the other chunks of that write
(below): it takes no job and does not count in `mesh.chunks`. The renderer is given no empty mesh of a
streamed world, so such a chunk has no border lines either. At most 64 jobs are
in flight, one a chunk, and a chunk that changed meanwhile is submitted again
after its result, the older mesh being drawn until then (the jobs of a swap,
below, are not among them). A late result
is dropped when the mesh drawn already shows the world as it is, which a
neighbour that came and went can leave. Before submitting, the frame takes off
the list the chunks a game's write put out of date: a chunk with a mesh, if some version differs from the one it shows and is
above the world's version when the chunk it comes from arrived
(`WorldState::arrived`, inside `hive`); one without, only if its own is. A job in
flight for such a chunk does not hold it back, and its result is dropped. If
at most 8 of them need meshing (buried ones do not), the frame meshes them on
its own thread, nearest first, so that an edit is drawn by the first frame
after its tick (ADR 0023). More become a **swap** (ADR 0046,
`client/chunks/swap.rs`): the frame takes a snapshot of them all and submits a
job for each, with no limit, before the other chunks' (air and buried ones have
none, their empty mesh being ready), the old meshes are drawn, and the frame
that takes the last result replaces them all, leaving out chunks the world no
longer holds. There is one swap at a time, and its results do not count towards
the bytes a frame takes. While it runs, a write waits if one of the 7 chunks it
can put out of date is in the swap or among the 7 of a write that waits, and so
do writes elsewhere that together need more than 8 meshes. The chunks of the
swap and those around a waiting write are not looked at, and are taken off the
list (a job already in flight for one that a late write holds is dropped): they
are looked at when the swap
ends, with the writes that waited, which may start the next one. A reload that
changes no look drops the swap and reads its writes again, in the same frame; a
changed look, a changed drawing or a log overrun forgets the swap and what
waits. `finish` goes on until no swap is left. The other chunks go to the jobs,
what streaming brought included. A frame takes
results until their records reach 3 MiB (always at least one), so
uploading does not make a frame late; the meshes it made itself do not count.
In this way `mesh.chunks` is the meshes that came in the frame, `mesh` the time
the jobs of those taken ran and `mesh.edits` the time the frame spent meshing,
in the frames that did, and `mesh.swap` the time from the frame that started a
swap to the one that ended it, in the latter. In both ways `chunks` is
the time the cache's update took, and in the streamed one the gauge
`jobs.in_flight` counts the generation and meshing jobs, a swap's included, not
yet taken and
`chunks.waiting` the chunks that wait to be unloaded and those owed an order,
plus the entries of the
log of arrived and left chunks the cache has not read. The
window then runs `Runner::run_jobs` for 4 ms, the timing `jobs`, which does
something only without threads. The web workers' answers arrive between
frames; what receiving them took is the timing `jobs.messages` of the next
frame, in those that had any, and in no other timing.
The version it hands the renderer is its own counter's, taken at each build, so
an origin never gets one twice. It records `mesh.chunks` (the chunks built in
the frame, every frame) and `mesh` (the time of a frame that built any), in the
window and in screenshots alike. It also sets two gauges of memory, counting
what the engine asked for and not what the allocator rounds it to:
`memory.blocks_kib`, the block arrays of the world's chunks
(`Chunk::heap_bytes`: none for a chunk stored as one block; the edits kept for
chunks that left are not in it), and `memory.meshes_kib`, the capacity of the
geometry it holds on the CPU. Both are sums kept as things change
(`World::heap_bytes` in `hive-world`, and the cache's own over its entries), so
that a frame reads them without walking the chunks.
The mode and `remesh every frame` are the
panel's `chunks` settings group (`ChunkSettings`, next to `render`); the group
is the app's, not the renderer's, since what a mesher does is not the
renderer's. The camera uniform is written for every scene, with cubes or
without. With `RenderSettings::wireframe` `On` (default `Off`, in every profile)
the cubes and the meshes are drawn by a second pipeline of the same state whose
fragment entry point, `fs_wireframe`, mixes black into the lit color where the
fragment is near an edge of its quad: each vertex has its corner's
coordinate in the quad (`cube.wgsl`: from the corner the vertex shader already
computes; `mesh.wgsl`: `vertex_index % 4`, which relies on the shared indices'
quads of 4 consecutive vertices and a draw's base vertex staying a multiple of
4), and
the edge test, copied in both shaders, measures the distance to the four sides
and the diagonal in pixels with `fwidthFine`, about 1 px for a silhouette and 2
px for an edge two faces share; the four sides are measured 1/32 of a pixel
further in, as far as the widening moved them, the diagonal is not. It adds no
draw and no depth change, so faces keep the depth they have with the wireframe
off. With `XRay` the edged fill is
followed, in the same pass, by a third pipeline per shader (`fs_xray`) that
draws the same buffers again for the edges of the faces behind others, in grey:
depth `Less` against the fill's (a face is hidden where it is farther;
reverse-Z), no depth write, no back-face culling (the far side of a shape is
geometry the mesher made), alpha blending of the edge's coverage, and a small
slope-scaled bias towards the camera so that a hidden face's edge lying on a
visible one loses the test and the black stays black. The cube painter and the
mesh painter each walk their chunks with one function for both draws, and
`render.triangles` stays the fill's count. The three pipelines of a shader are
built together, so a reload of `cube` or `mesh` swaps all or none. After the
x-ray edges come the scene's *boxes* (`SceneBox`: two corners and a color): the
twelve edges of each, 1 px lines in its color, uploaded every frame, tested
against the depth (`GreaterEqual`) without writing it, so what is in front hides
them; WebGPU allows no depth bias on lines, so the caller makes a box around a
block a little larger than the block. Then the chunks' *borders* when
`RenderSettings::chunk_borders` is on (default: in a debug build): the
twelve edges of each scene chunk's box, empty chunks too, 1 px lines
(`LineList`) in one color (`lines.wgsl`), with no depth test so they show
through the cubes, using the camera uniform and bind group of the cubes. The
corners are `f32` from `origin` and `size`, uploaded every frame (288 bytes a
chunk). The boxes and the borders are two pipelines of `lines.wgsl`, which a
reload swaps both or none. The scene pass ends with the *crosshair*, when
`Scene::crosshair` has a color: a plus in the middle of the target with a 1 px
dark edge, over everything in the scene and under the debug UI. A pure function
(`crosshair.rs`) gives its rectangles in whole pixels from the target's size
(for a height `h`, thickness `max(1, round(h / 540))` and length the larger of 5
thicknesses and `round(h / 54)`, each 1 px larger where its parity differs from
that of the side it is centred on), drawn by `crosshair.wgsl`. The *ui* pass
follows (below). Both `Renderer` and `Offscreen` encode them through one
function and build the cube, mesh, sky, line and crosshair pipelines through one
constructor each, so they cannot draw differently;
`Offscreen::apply_settings` takes the same `RenderSettings` (only
`chunk_borders`, `wireframe` and `textures` mean anything there). The scene
pass's CPU time (uploading the camera, the cubes, the meshes and the changed
chunks, encoding) is the metric `render.scene`.

**The sky** (`sky.rs`, `sky.wgsl`; ADR 0048). `Scene::sky` is an
`Option<SceneSky>`, plain data, so that each view can have its own: an `amount`
of 0 to 1 over the clear color, the colors of the horizon and the zenith
(linear), a `SceneClouds` (a flat layer of clouds: cover, altitude, size of a
cell, grey and drift in cells) and a `SceneBody` (the
direction towards it, its radius as an angle, its color, `hole` from a sun at 0
to a black hole at 1, and `bend`). With `None`, or an amount of 0, nothing is
drawn. A sky with a number that is not finite is `None`, the others are clamped
and the direction normalized (straight up if shorter than 1e-3). It is part of
the scene pass, not a pass of its own, which would have to keep the depth buffer
between passes: one triangle over the whole target at depth 0 (infinity), tested
`GreaterEqual` and writing no depth, drawn right after the fill of the cubes and
the meshes, so that it costs only the pixels no block covers and the x-ray
edges, the boxes, the chunks' borders and the crosshair stay over it. Its
uniform (144 bytes, its own) holds the camera's axes, scaled by the field of
view and the aspect (the camera sanitised by the function `view_projection`
uses), the size of a pixel at distance 1 and the sky. For each pixel's direction
the shader bends it around the body as a point mass would (the angle from the
body `t` becomes `t - (bend * radius)² / t`, fading out before the opposite
point, with `t` at least a pixel's angle, so that the middle pixel does as its
neighbours), takes the gradient there from the horizon's color (also everywhere
below) to the zenith's, and draws the sun (a disc with an edge one pixel soft
and a glow) or the hole (a black disc and a bright ring) where the body is seen.
The clouds come between the two, so that they pass in front of a sun and behind
a hole's disc and ring: where the bent ray meets the plane at their altitude,
from below or above, five octaves of value noise (hashed with `u32` arithmetic,
period 256 cells) give a cloud where they pass a threshold set by the cover. An
octave fades to its mean as a pixel's footprint on the plane, stretched by the
bend, reaches its cell, and the clouds fade with the distance and where the
plane is seen edge-on. The camera's place in the pattern, its x and z over the
cells' size less the drift, is taken modulo 256 in `f64` on the CPU, so that no
detail is lost far from the origin or after hours of wind. They are behind every
block, so from above the layer they do not hide the ground.

**GPU times** (ADR 0041; `gpu_timer.rs`). The device is asked for
`TIMESTAMP_QUERY` where the adapter offers it, the only optional feature, and
drawing does not depend on it. Each pass writes a timestamp at its start and its
end (a query set of 4: *scene*, then *ui*); after the passes the ones encoded are
resolved and copied to a free buffer of a ring of 8, which is mapped after the
submit. A frame with no free buffer is not measured. Each frame records at most
one earlier frame's times, the oldest that has arrived, as `gpu.scene` and
`gpu.ui`; a pair whose end is before its start is dropped. In a window nothing
polls or waits: the submit runs the callbacks on native, the browser on the web.
`Offscreen::render` first waits for the work of the render before, so that a
screenshot with the panel, which renders four times, lists them: its first
render has no egui pass (egui only lays the new panel out), so `gpu.ui` is first
there for the fourth. Without the
feature the two metrics are absent.

**Block textures.** `Renderer::set_block_textures` (and the same on `Offscreen`)
uploads a `hive_assets::TextureArray`, every mip level, as one
`Rgba8UnormSrgb` array texture, bound as group 1 of the cube and mesh pipelines
with its sampler (nearest when magnified, nearest within a mip level and linear
between levels when minified, repeating) and a 16-byte uniform with the number
of layers in use (`textures.rs`). Each face names a layer: a mesh record in its
12 bits for it (4095 is none), a `CubeInstance` in its six `textures`. `fs_main`
and `fs_wireframe` show the texel where the number is below the count, else the
face's color; the count is 0 with `RenderSettings::textures` off, with no array
and with an empty one, so there is one pipeline shape. `fs_xray` does not
sample. The vertex shader computes `(u, v)` from the position, `u` to the right
and `v` down in the picture as seen from outside the block (side faces have
their top towards +Y, the top face is seen with -Z up, the bottom one with +Z
up):

| Face | +X | -X | +Y | -Y | +Z | -Z |
|---|---|---|---|---|---|---|
| u | -z | +z | +x | +x | +x | -x |
| v | -y | -y | +z | -z | -y | -y |

`mesh.wgsl` uses the chunk-local position, so a quad over several blocks
repeats its picture with no new data; `cube.wgsl` uses the corner in the
unit cell. Both add the widening of the corner, so texels stay in place. The
quad coordinate of the wireframe is separate.

**Look conventions** (ADR 0009). Mouse motion is summed between ticks:
`TickInput::look` is the sum since the previous tick's input was taken (`x` to
the right, `y` downwards, in the platform's raw motion units, which differ by
platform and mouse, so a game applies its own sensitivity), and zero while the
engine has not captured the cursor. `PresentInput { alpha, look }` gives
`present` the same motion before the tick that will receive it
(`InputCollector::pending_look`): the game shows its view as the orientation of
its latest tick plus that motion, through the same function the tick uses
(clamps included), and does not interpolate orientation, so the view turns on
the frame the mouse moves at any tick rate. Position is still interpolated.
Losing the focus drops the pending motion. `Look` stores its two `f32` as bits
so that `TickInput` stays `Eq`.

**Mouse capture.** In the window, a left click that egui does not take (outside
the panel, or with the panel hidden) captures the cursor: it is locked
(`CursorGrabMode::Locked`, else `Confined`) and hidden, and mouse motion
(`DeviceEvent::MouseMotion`, which winit's web backend sends for every pointer
move, locked or not) reaches `Runner::input_look` only while captured. The
capturing click and the Escape that releases are the engine's: neither reaches
the game. Losing the focus releases. On the web the browser leaves pointer lock
by itself on Escape, and refuses a request it does not like, and winit reports
neither, so `hive_platform::window::pointer_lock_lost()` (the document's
`pointerlockchange` and `pointerlockerror`; its `cfg` lives in `hive-platform`)
is
asked each frame and event, and a loss releases the capture: the engine is never
"captured" without a lock. Toggling the panel does not release. While captured
the panel gets no pointer events, except button releases, so that egui does not
keep a button it saw go down. The rules are `CursorCapture`
(`crates/hive/src/client/capture.rs`), a state machine with no window that
`app.rs` applies to the window. If the window refuses both grab modes the click
does nothing and the log says so once.

**Browser keys.** winit calls `preventDefault` on every key event of the
canvas, which would make the browser's own shortcuts unreachable while the
game has focus. So `hive_platform::run_event_loop` installs, on the web, a
capture-phase listener on the page's `window` that stops F12, F5, Ctrl/Cmd+R
and Ctrl+Shift/Cmd+Option with I, J or C before they reach the canvas: the
browser acts on them, and the game never sees them.

**Screenshots.** `hive::screenshot(game, &Screenshot)` (`client` feature,
desktop only) runs a `Program`, linked or hosted (a hosted one that fails is a
`ScreenshotError::Module`, not a picture), for exactly `ticks` ticks (`Runner::step`, so the
count does not depend on the tick rate), presents it with `alpha` 0 and no look,
renders it into a `hive_render::Offscreen` (a device with no window) and returns
an `Image` (RGBA8, sRGB, rows top to bottom; `to_png()` encodes it). It blocks
on the GPU through `hive_platform::window::block_on`, which does not run futures
on the web, where `screenshot` returns `ScreenshotError::Unsupported`. Tests
with no display, and the sandbox's `--screenshot`, use it. A machine without a
GPU needs a software adapter (`Offscreen` falls back to one). With
`Screenshot::debug_panel` the debug panel (below) is drawn over the picture,
listing the real timings of the screenshot's own frames: every tick is recorded
as a frame of the loop, and the picture is rendered four times, the last one
kept, so that egui has sized the panel and it lists the `ui`, `render.*` and
`gpu.*` timings of the earlier renders. The world's chunks are drawn too, from the world
the game's ticks wrote (`client/chunks.rs`, the same cache as the window's, so
the two pictures are drawn alike), `Screenshot::chunk_borders` says whether
their borders are on: the screenshot applies it to its `Offscreen`, so a picture
does not depend on the build profile, and `Screenshot::chunk_drawing` is the
`ChunkDrawing` the chunks are built in (`cubes` and `naive` as `greedy` in a
world of more than 8 chunks, as in the window). `Screenshot::collision_boxes`
draws the collision boxes of the last tick (above), each where its move started,
since `alpha` is 0. `Screenshot::save_status` adds the panel's group `save`
with that line under it, and `Screenshot::game_status` the group `game` with
that line. `Screenshot::frustum_culling` (`FrustumCulling`, re-exported by
`hive`) says whether the chunks outside the view are left out, which does not
change the picture. `Screenshot::wireframe` (`Wireframe`,
re-exported by `hive`) is applied the same way, so the edges of the triangles
(`on`) and the hidden ones (`x-ray`) are in a picture only when the spec says.
A test renders one world in the cubes, naive and culling modes and finds the
pictures equal within a stated tolerance, with the wireframe off and on, and
with `x-ray` for the cubes and the naive mesh; another finds the greedy mesh's
picture that of the culling mesh with the wireframe off (with it on, merged
faces have fewer edges). A world that streams
is loaded whole (`Runner::finish_loading`) and then every chunk the window would
mesh is meshed, with no per-frame budget. The cache meshes
in the first of a panel scene's four renders and not in the later three, so the
panel lists `mesh.chunks` with a maximum of 1. With
`Screenshot::jobs_per_tick` at `Some(n)` a streamed world is instead left
partly loaded: the game gets a pool with no threads, each tick is followed by
`n` jobs and one update of the cache, and nothing more is done after the last
tick, so the picture is the same on every machine.

**Debug UI.** The debug panel is egui (ADR 0006). `hive-render` does not run
egui; it only paints what egui produced: `hive_render::UiFrame` (meshes,
texture changes, scale) goes to `Renderer::render` or `Offscreen::render`, which
draw it in a second pass over the scene, with a painter of our own
instead of `egui-wgpu` (which pins the wgpu version). egui is designed for
blending in gamma space, so that pass draws through the plain (non-sRGB) view
of the frame's texture while the 3D pass keeps its sRGB view; the surface lists
both forms in its `view_formats`, and where that is refused the pass falls back
to the sRGB view and logs it. egui sends each texture change once, so every
`render` call applies them, even for a frame it skips. A `UiFrame` marked
`unchanged` (same meshes and scale as the one given before) is drawn from the
buffers already uploaded, as long as they were made for this target size. Games
never see egui:
what they show on the panel they declare as plain data (parameters, ADR 0007).

`hive` owns the egui context and the panel (`crates/hive/src/client/panel.rs`,
with `panel/metrics.rs`, `panel/settings.rs` and `panel/graph.rs`): a function
of egui, plain data (the rows of the metrics with their histories, the map of
a streamed world, the settings structs of the crates, the game's parameters and
their values, the state of every value) and what the panel remembers
(`PanelState`: the tab, the search, whether only the changed values are
listed, the chosen metric, what is frozen), shared by the window and by
`screenshot`. It draws two windows of a fixed width, the metrics at the left
(330 points) and the settings at the right (332), each as tall as its content up
to the screen: what is on top stays (frames per second, tick, the button
`freeze`, the large graph of the chosen metric, its three worst values and the
line of the picked frame; the settings' search field, its `clear` and the
buttons `undo`, `redo`, `A`, `B`, `drop`, `changed` and `reset all`, in two
rows, grey when they have nothing to do, the set in force selected) and the
rest scrolls under it. The settings are the groups in their
order (`render`, `chunks`, `frame`, `physics`, `audio`, `sky` and, on the web,
`jobs`), then `parameters` (the game's), then `save`, each a header that folds,
open at the start but `sky`, whose 21 sliders would push the rest off the
screen. While the search has text, a field is drawn only if the text
of its label or its group's name holds it, whatever the case (a budget's text is
`frame budget`); the groups with such a field are open, under ids of their own,
so that what was folded is folded again once the search is emptied; the lines
under `save` show whenever its group does. A field that is not drawn is never
written. Every field has a gutter of 12 points at its left, where a changed one
has a dot, a button that puts it back and whose tooltip says the default; a
group's header has at its right the number of its changed values and `reset`,
drawn over the header so that nothing moves. While `changed` is pressed only
the changed fields are listed, and the one being dragged or typed into even as
its value passes through the default, as a search lists its own, and while either
filters the groups have no `reset`; `reset all` always means every value. A
press does not write: `panel::show` returns an `Action`, which the window
carries out after the run (a screenshot, with no input, gets none). Under 1000 points of width
there is one window at the left with the two as tabs, the metrics open at the
start. What failed and the state of the game's module are at the top of the left
window, over the tabs, at most 160 points tall with a scroll of their own. The
rows are `Readings`
(`client/readings.rs`), which `FrameTimer::end` feeds with the `Metrics` of
each frame it closes: one row per metric, with the numbers read every 250 ms
(`REFRESH`; the screenshot reads them before each run of the panel), and a row,
once there, stays. Every metric the engine's crates declare has its row from
the start (the table `KNOWN`; `jobs.messages` on the web alone), so that the
first save, edit or sound moves nothing; one missing from the table gets a row
when a frame first records it. A row that no frame of the
window of `Metrics` (the last second, or the last 1024 frames) recorded is grey,
with its last numbers, or `-`. The rows are grouped by the first segment of
the names, `frame` first and the rest by name: the metric of the group's own
name is its head, the parts are indented under it by their last segment, and
a group without one (`gpu`, `memory`) has a head without numbers. Times are in
milliseconds.

The values can be kept in two sets, A and B, to compare them
(`client/edits.rs`). A is in force at the start and B is empty. A press on an
empty set makes it a copy of the values in force; `drop` forgets the one not in
force, which is then empty again. A change of set keeps the states of every
value by name (but the microphone's, ADR 0047) and writes the other's, and each
set has its own steps of undo. It keeps the metrics' first column (mean or last)
of the live readings, frozen or not, if they were read more than a second (the
window of `Metrics`) after the set came into force, and those it had otherwise;
an idle row, whose numbers are older than the window, keeps none. While there is
another set, the second column is its numbers under its name instead of `max`,
`-` where it has none; a picked frame leaves it empty.

The panel's `copy state` copies what it shows as text (`client/state_text.rs`, a
function of plain data): the build, its size and scale, `Config::start` (what
the launcher says it opened), the tick, the frame's camera as
`x,y,z,yaw,pitch`, the changed values of the set in force and of the other one
(with `render.chunk_borders` changed or not, so that no line is empty, ADR 0047),
as `--set` reads them, and a line per metric ever read, with the frozen or picked
numbers the panel shows. The app gives the text to `hive-platform`'s
`Clipboard`; the button then says for two seconds `copied`, or `in the log`,
where the text of a refused copy goes.

Each row has a small graph of the metric's last 240 frames (`HISTORY`), 60 bars
of a point each, the largest of 4 frames grouped by the frame's number; a click
on the row makes it the large one, of 240 bars, with the mean of the last second
and the budget, if it has one, as lines. `take` writes each frame into the
histories under its number, NaN where a metric was not recorded, and `frame` one
place back, since a frame records the time of the one before it. The top of a
graph is the least of 0.01, 0.02, 0.05, 0.1, ... ms (1, 2, 5, ... for a gauge)
that held the history when the numbers were last read; `frame` keeps 33.4 ms, or
its budget if longer. A bar over the budget by more than 1 ms is red. Each graph
is one `egui::Mesh` of rectangles (`panel/graph.rs`), and one out of view makes
none.

Every run keeps a copy of what the metrics' side and the map showed (the rows
and their histories, the tick and the map). `freeze` holds that copy, which the
panel shows while the live data goes on, and `resume` drops it. A press on a bar
of the large graph, or on a worst value, picks a frame by its number and
freezes; it is looked up in the copy, that is, in the bars that were on the
screen. The columns then show that frame's values, `-` for what it did not
record. The GPU's times (`gpu.*`) arrive some frames late (ADR 0041): their
graphs pick nothing and a picked frame has no value for them. The settings are
never frozen.

Laying it out costs far more than painting
it, so `DebugPanel` (`client/debug.rs`) keeps what it last drew and the window
paints that again until the panel is due (`DebugPanel::due`): it was touched,
the time egui asked for has passed, or 100 ms (`REDRAW`) have. What touches it
is a pointer event egui is given (so none while the cursor is captured), a key
or text while a text field has the focus, a change of the window's size, scale
or focus, the panel being shown, and the cursor being captured or let go, not
`egui_winit`'s `repaint`, which is true for every redraw request. Texture
changes are applied by the first render alone. The metric `ui` is recorded only
in frames that ran the panel, so its mean is the cost of a run; the screenshot
runs it in every render. In the window, every event goes to
`egui_winit::State` first while the panel is shown; what egui consumes does not
reach the game, except button releases (the collector ignores those of buttons
not held) and keys while no text field has the focus. Tab and the toggle key
(`Backquote`, the key left of `1`) never reach egui, nor does a key's press
while no text field has the focus (egui asks for another run after any event,
so a held key would lay the panel out every frame), and the toggle key never
reaches the game. Grabbing the cursor takes the focus from a text field: egui
lets one go on a click, whose release it is not given once the cursor is
captured. The settings structs it is given are under `Tuning`
(`client/tuning.rs`), which lays the game's values and the player's over them.
A changed parameter reaches the game through
`Runner::input_param` on the next tick; a changed setting is applied with
`Renderer::apply_settings`. The frame budget is that of the metric `frame`,
16.7 ms by default, in the settings group `frame` (`FrameSettings`,
`client/history.rs`); the margin of a millisecond over it before a bar is red is
because vsync at 60 Hz varies around the budget itself. On the web alone there is the
settings group `jobs` (`client/jobs.rs`, `JobSettings`), whose toggle
`web workers` is applied with `Jobs::set_workers` before the frame's jobs are
run; it is no `Setting` of the Game API. For a streamed world a third window,
left of the settings (at the right edge under 1000 points), folded by its title
and at first under 1200 points of width, and shown and hidden with the panel,
maps the chunks within `radius + 2`
of the centre on two planes through it, one above the other: seen from above (x
and z) and from the side (x and y, from the south, up is up) (`client/map.rs`,
`ChunkMap`). Each chunk is waiting, generating, loaded and not meshed, drawn,
or has nothing to draw (air, which the world does not hold, or an empty mesh),
with a dot on those that hold edits and an outline on the centre's. The panel
reads it while it runs, so its cost counts in `ui`. In a world of biomes that
window has under it a header `Biomes` (`client/biome_map.rs`), the chunks' map
then starting folded and the window scrolling when taller than the screen: a
map of 128×128 samples, north up, one every 8, 16, 32 (at first) or 64 blocks,
each the color of its biome, shaded by the slope to the next samples, with a
mark on the centre of the stream, a circle at the view distance and the names.
It is far wider than what is loaded, so it is worked out with
`Generator::ground` by 8 portable jobs of 16 rows on the world's pool, only
while unfolded, and drawn as one egui texture. It is made again when the
definition, a biome's color or the scale changes, or when the centre is 8
samples from the picture's middle; until all 8 jobs are in, the old picture
stays, shifted, and those of an older request are dropped. A screenshot with
the panel waits for them after its first run of the panel. The loop
records its own metrics (`frame`,
`frame.work`, `sim`, `sim.ticks`, `worldgen.chunks`, `worldgen`, `chunks`,
`jobs`, `jobs.in_flight`, `chunks.waiting`, `jobs.threads`, `jobs.messages`, `present`, `ui`,
`render`, `save`)
with `hive_diagnostics::Metrics`, and a screenshot records its ticks the same
way.

**Benchmark.** `hive::benchmark(game, &Benchmark)` (`client` feature, desktop
only; `client/benchmark.rs`) is the window loop of `run` with vsync and hot
reload off, the debug panel shown only with `Benchmark::panel` (to measure what
it costs) and no keyboard, mouse or touch input to the game or the panel, with
the frustum culling of `Benchmark::frustum_culling` (`Off` gives the run to measure the
culling against) and the chunks drawn as `Benchmark::chunk_drawing`
(`CullingMesh` gives the run to measure the greedy mesher against) and the web's
workers on or off as `Benchmark::workers` (nothing on native), in a window
without decorations of `size` physical pixels. It closes by itself after
`skip_ticks + ticks` ticks and returns a `BenchmarkReport` of the frames drawn
after the skipped ticks (a frame's time is the gap to the next redraw): mean,
median, 99th percentile, maximum, the frames over `budget`, the frames' work
(`frame.work`: what the loop did, without the wait for the next frame) as mean,
median, 95th and 99th percentile and maximum (`TimeSpread`; a frame without it
counts as zero), the page's time (`BenchmarkReport::page`, the same figures of
each frame's `frame.work` plus `jobs.messages`: what the thread that draws
spent, since a web page also receives the workers' answers between frames; on
native it equals the work), how long the world took to load
(`BenchmarkReport::loaded`: from the start of the first frame drawn, skipped
ones included, to that of the first with `jobs.in_flight` and `chunks.waiting`
zero after one with a job in flight; absent if none had one or the run ended
loading), the average per frame of every timing and gauge recorded (a frame
without one counts as zero; `frame` itself is left out), the longest each
timing got and in how many counted frames it was recorded (`LongestTime`, for
what is rare, as a large edit's times are) and the five slowest
with their tick and the timing metrics recorded in them. The GPU's times
(`gpu.*`) are in neither of the two: they arrive some frames late, so
`BenchmarkReport::gpu` gives the mean of each over the counted frames that
recorded it (`GpuAverage`). Its `Display` is the report as text. A window that
does not have the size when the skipped ticks end is `RunError::WindowSize`; one
closed before the end, or hidden or resized while frames are measured, is
`RunError::Interrupted`; on the web the call is `RunError::Unsupported`.

A page is measured with `hive::benchmark_served(served, options, &Benchmark)`
(web only; `client/served.rs`). It fetches the module of `served` as
`run_served` does, without following the build file, and plays it with the same
`BenchmarkRun`. `size` is asked of the canvas, whatever the page's, and checked
as above. It returns at once; when the run ends the report goes to the log and
to a `<pre id="hive-report">`, and failures are shown in the page. A launcher
reads what to measure from the address with `hive::page_query(name)` (`None` on
desktop), and shows what it refuses of it with `hive::show_fatal_error(message)`.
The sandbox's page does it for `?benchmark` (with `blasts`, `heavy`,
`panel`, `ticks=<n>` and `workers=0`), and `scripts/web-benchmark.mjs` serves
the built page, opens it in a Chromium browser without a window and prints the report. It is no gate: it
needs a GPU, a browser and Node 22.

**Hot reload** (desktop, debug builds by default). The engine's shaders are
embedded in the binary with `include_str!`, so a build needs no file at run time
and the web has the same sources. `hive_render::SHADER_FILES` also lists each
shader's name (`cube`, `mesh`, `lines`, `sky`, `crosshair`, `ui`) and, in a build with
`debug_assertions`, its source path at compile time (`CARGO_MANIFEST_DIR`).
`hive::texture!` does the same with a texture's path. A release build carries
neither, so it does not show the directories of the machine that built it, and
has nothing to reload: asking for it is logged. With `hive::Config::hot_reload`
(default
`cfg!(debug_assertions)`; never on the web) the app watches those files with
`hive_platform::watch::FileWatcher`, which polls `std::fs::metadata` at most
every 250 ms and reports a file once, after its modification time and size
stayed the same for one check (so an editor that deletes and recreates the file,
or one that is still writing, does not trigger a half-written read). A path that
does not exist (a binary run away from the source tree) is logged once and not
watched. On a change the app reads the file and calls
`Renderer::reload_shader(name, source)` through
`hive_platform::window::block_on` (wgpu's error scopes belong to one thread, so
the push and the pop stay on the loop's). `reload_shader` builds the new module
and its pipeline inside a validation error scope and swaps them in only if the
scope pops with no error; otherwise it returns `ShaderError` (the compiler's
`line:column: message`, one per error) and the old shader keeps drawing. For
`ui` the module is validated with a pipeline for the format the egui pass draws
in, and the painter's per-format pipeline cache is cleared, which `prepare`
refills. `Offscreen::reload_shader` is the same function, which the GPU tests
use. The app logs each outcome and keeps the last error of each shader for the
panel, which lists it in red under "Shaders" until that shader loads again.
`cargo test` also validates every `.wgsl` file with naga and checks that
`SHADER_FILES` lists every shader file of `hive-render`, so a shader error or a
forgotten entry fails the gate, not the window.

The same switch watches, with a second `FileWatcher`, the file of each texture
whose `TextureDef::path` exists at start. A saved one is read with
`hive_platform::watch::read_bytes`, decoded, put in its layer of the client's
`TextureArray` (`TextureArray::replace`) and the whole array is uploaded again
with `set_block_textures`. A file that cannot be read, is not a usable PNG or
has another size leaves the old picture, is logged, and is listed on the panel
under "Textures" until that texture loads again. Game code is reloaded by
swapping the game's module (contract 6, ADR 0036): on desktop the sandbox's
launcher builds it again when a file of the game is saved, and in the browser
Trunk's hook does and the page follows the build file (ADR 0037).
`Config::hot_reload` does not decide this: the launcher does, by sending updates
or not, or by naming a build file or not.

Simulation code is deterministic where clients must agree: world generation
gives the same result for the same seed on native and web, so it avoids float
math whose result differs between platforms and iteration over randomly ordered
collections. Content is named (`sandbox:stone`, declared by the game, ADR 0012),
with numeric ids assigned at run time. A name, of anything declared, is at most
128 bytes, so that a save can always write it. Data written to disk or network is
encoded explicitly, little-endian and versioned, never as raw memory.

### `unsafe`

Allowed where it buys measured performance. Every block has a `// SAFETY:`
comment; every `unsafe fn` has a `# Safety` doc section; crates with `unsafe`
run their tests under Miri.

## Where to start reading

- `hive::run` (`crates/hive/src/client.rs`): opens the window, starts the
  renderer and drives the loop; native and web alike.
- `hive::benchmark` (`crates/hive/src/client/benchmark.rs`): a game run in a
  window and reported frame by frame, for performance numbers.
- `hive::Game` (`crates/hive-api/src/game.rs`): what a game implements, with
  `Setup`, `World`, `TickInput` and `Frame` (contract 6). A biome it declares
  is `biome.rs` beside it and a tree `tree.rs`, and `convert.rs` of `hive` makes
  the engine's.
- `crates/hive-api/src/wire.rs`: the bytes that cross between the engine and a
  game module, with their ABI number; `dispatch.rs` beside it answers a
  module's imports with a `Host` (ADR 0033), and `guest.rs` is the module's
  side.
- `hive::ModuleGame` (`crates/hive/src/module_game.rs`): a game hosted as a
  module; `program.rs` beside it is what a `Runner` calls, linked or hosted.
  `simulation/reload.rs` is the swap of one module for another, and
  `client/modules.rs` the window's side of it (`hive::run_module`).
  `crates/hive-api/examples/module_fixture.rs` is a module for their tests and
  for the benchmark `cargo bench -p hive --bench module`. That the engine and
  the sandbox's module play in Node as on wasmtime, bit for bit, is
  `examples/sandbox/src/hosted_tests.rs`, over the script of
  `examples/sandbox-game/tests/script` and the example `play_module`;
  `cargo test -p sandbox -- --ignored --nocapture node_times` times them there.
- `hive_module::Instance` (`crates/hive-module/src/native.rs` over wasmtime,
  `web.rs` over the browser's `WebAssembly`): one running copy of a `Module`,
  whose exports it calls and whose imports an `Imports` answers, all as bytes
  (ADR 0034). `tests/cases` are what both do, run on wasmtime and in Node.
- `crates/hive/src/world.rs`: the engine's side of `World`, `WorldState`.
- `hive::Runner` (`crates/hive/src/runner.rs`): the loop without a window,
  which tests and a dedicated server drive; `open` and `save` are a game over
  the files of a save.
- `crates/hive/src/client/saving.rs`: the window's save, from opening it to
  the last write; when it is written, and what the panel says of it.
- `crates/hive/src/client/tuning.rs`: how what a game asks of the engine's
  settings, and what the player holds, reach the crates' settings structs, and
  how a value given by name does; `values.rs` beside it is the text of values.
- `crates/hive/src/client/sky.rs`: the sky's settings, the scene's sky and
  light they say, and how far the clouds drifted.
- The debug panel (`crates/hive/src/client/panel.rs`, run by `debug.rs`): what
  the window and `hive::screenshot` show of `hive_diagnostics::Metrics`, the
  crates' settings and the game's parameters. The rows of the metrics and their
  histories are `client/readings.rs`.
- `hive_diagnostics::Metrics` (`crates/hive-diagnostics/src/metrics.rs`): how a
  crate reports its time per frame (contract 5).
- `hive_jobs::Jobs` (`crates/hive-jobs/src/pool.rs`): the pool that runs
  background work, and its `JobGroup` (`group.rs`), through which a system
  submits jobs and takes their results (contract 2). `web.rs` beside them,
  with `worker.js`, is the web's workers (ADR 0043).
- `hive_persistence::Save` (`crates/hive-persistence/src/save.rs`): a world's
  edits in memory and the files it writes and opens; the format is in the
  crate's docs, and `cargo bench -p hive-persistence` times it.
- `hive_platform::storage::Storage` (`crates/hive-platform/src/storage.rs`,
  feature `storage`): a save held open, by its `SaveName`: it gives the files
  read, takes those to replace and says how each write went.
- `hive::screenshot` (`crates/hive/src/client/screenshot.rs`): a game rendered
  to an image, with or without the panel; how agents see a step's result.
- `hive_render::Renderer::reload_shader` and `SHADER_FILES`
  (`crates/hive-render/src/shaders.rs`), driven by the app
  (`crates/hive/src/client/app.rs`, `reload_shaders`): shader hot reload; the
  textures' is `reload_textures` there.
- Block textures: `hive_assets::TextureImage::from_png`
  (`crates/hive-assets/src/image.rs`) decodes one, `TextureArray` (`array.rs`)
  holds them with their mip levels, and
  `hive_render::Renderer::set_block_textures`
  uploads them.
- `hive_mesh::Mesher` (`crates/hive-mesh/src/lib.rs`): turns a `ChunkView`
  (a chunk, its six neighbours and a `BlockTable`) into a `ChunkMesh`;
  `NaiveMesher`, `CullingMesher` and `BinaryGreedyMesher` implement it, and
  the shared test suite
  is `crates/hive-mesh/tests/meshers.rs`. The gate `mesh-wasm`
  (`scripts/wasm-mesh-cases.mjs`, `examples/mesh_cases.rs`) runs them from
  bytes in WebAssembly.
- `hive_worldgen::Generator` (`crates/hive-worldgen/src/generator.rs`): runs
  named `Stage`s over one chunk, each with seeds of its own (ADR 0019).
  `Generator::new` takes a `WorldGenDef` (ADR 0025), a seed and a `Land`, and
  runs the stage for it: `hive:terrain`, the hills (`src/terrain.rs`, noise in
  `src/noise.rs`), or `hive:biomes`, which places biomes by climate and blends
  their heights (`src/biomes.rs`, ADRs 0049 and 0050), followed, where the
  definition has trees, by `hive:trees`, which grows them whole across the
  borders of chunks (`src/trees.rs`, ADRs 0051 and 0052): each chunk finds the
  trees of the 3×3 chunk columns around it from the definition alone and
  writes its own part, over air. A game declares trees with
  `Setup::tree` (`crates/hive-api/src/tree.rs`). `Generator::ground` says the height and biome of one column without
  its chunk. It keeps the heights and biomes of the last 1024 chunk columns it
  worked out (about 5 MB), which the chunks stacked over one another share,
  and the candidates and trees of up to 2048 columns (at most 17 MB), which
  those near share (`src/columns.rs`); none changes a block.
  `cargo bench -p hive-worldgen` times a chunk and, in the `load` group, the
  9171 within 13 chunks of one, of hills, biomes and trees. `hive` drives it from
  `crates/hive/src/streaming.rs` (`World::stream`), which also names each
  setting of a land in the save's terrain record. That native and web generate
  the same chunks is checked against hashes of fixed cases
  (`crates/hive-worldgen/tests/fingerprint/mod.rs`), by
  `tests/determinism.rs` and by the gate `worldgen-wasm`
  (`scripts/wasm-fingerprint.mjs`).
- `hive_audio::channel` (`crates/hive-audio/src/voices.rs`): the two halves of
  the mixer (ADR 0028), `Voices` on the main thread, which starts sounds and
  says how each is heard, and `Mixer::render` (`mixer.rs`), which fills the
  device's buffers without locking or allocating. The reverb is a feedback
  delay network (`reverb.rs`), and `Room` (`room.rs`) gives its wet level and
  decay time from rays the caller casts and the echo settings of `AudioSettings`.
  The player's voice comes in by `microphone.rs` (ADR 0029): the ring, the
  capture's end and the mixer's reader of it; `cargo bench -p hive-audio` times a
  buffer. `hive` drives it from `crates/hive/src/client/audio.rs`, which also
  says when a sound is behind blocks (`occluded`).
- `hive_platform::audio::AudioOutput` (`crates/hive-platform/src/audio.rs`,
  feature `audio`): the default sound device, which asks a callback for
  interleaved `f32` samples, on native and web (ADR 0028), and says when it is
  lost. A default device that cannot be activated (cpal issue 1402, on Windows)
  is opened by its id from the host's list, and the output then watches the
  default itself. `hive`'s `client/audio.rs` opens it.
- `hive_platform::microphone::Microphone`
  (`crates/hive-platform/src/microphone.rs`, feature `audio`): the capture from
  the default microphone as mono samples, on native and web (ADR 0029), opened
  by id in the same case, and then not following the default but checking that
  its device is still there. Its
  state says whether it is opening, open or failed; dropping it releases the
  device. On the web it runs `microphone.js`, an `AudioWorklet` processor.
- `hive_physics::raycast` (`crates/hive-physics/src/raycast.rs`): the first
  block a ray meets, up to the first chunk the caller says is not loaded (ADR
  0022), which games call as `World::raycast` (`crates/hive-api/src/world.rs`);
  `cargo bench -p hive-physics` times it.
- `hive_physics::move_box` (`crates/hive-physics/src/boxes.rs`): an upright
  box moved along y, x and z as far as the blocks and the loaded chunks let it,
  never into one (ADR 0026), which games call as `World::move_box`
  (`crates/hive-api/src/world.rs`); gravity and walking are the game's. The same
  `cargo bench` times it.
- `examples/sandbox-game` (`examples/sandbox-game/src/lib.rs`): the smallest
  game, and the model for the next ones, made from the launcher's `Options` by
  `create`; it declares thirteen blocks and their eighteen textures
  (`examples/sandbox-game/assets/textures/`), five biomes over them
  (`biomes.rs`, ADR 0049) and three kinds of tree, oaks, pines and cacti
  (`trees.rs`, ADR 0051), and has four worlds. Two are generated by the
  engine, asked for by `terrain.rs`: the default, hills streamed around the
  camera, shaped by five sliders (`--screenshot terrain`, and `mountains` with
  tall ones), and `--world biomes`, the five biomes and their trees, shaped by
  the seed, the size of the climate's zones, the width of the blend and the
  factor over the trees' densities (`--screenshot biomes`, `biome-map`, and
  `forest` among the trees); `--world shapes` writes one chunk
  of test shapes itself, `shapes.rs` (`--screenshot chunk`, `panel`,
  `wireframe`, `xray`; `collision` shows the player's collision box against
  the stairs); `--world rooms` writes two closed rooms, of brick and of dirt,
  joined by a corridor, `rooms.rs` (`--screenshot rooms`).
  `editing.rs` breaks and places blocks in every world:
  the buttons and their repeat, the shout that breaks (`TickInput::voice`), the chosen block, the outline, crosshair and
  cube a frame gets, and the fixed edits of `--screenshot editing`; its B and
  N give the large edits, a crater and a ball as orders of `World::fill`
  (`--screenshot blast`, the terrain with both ordered before it loaded).
  `sounds.rs` declares its sounds (`assets/sounds/`, made from
  recordings, `assets/CREDITS.md`) and asks for them: the steps and landings of the
  walking player, the blocks broken and placed, the blast of B, and the beacon
  of T.
  `echo.rs` casts six rays from the camera on every tick and asks for the echo
  by the material they hit (`World::set_settings`, ADR 0038).
  `sky.rs` asks on every tick, in the window and in `--screenshot sky`, for the
  sky, a wind and a black hole (ADR 0048), and for nothing while a flight is
  recorded.
  `player.rs` walks and jumps the player's body with `World::move_box`
  (`walk`, a function of the body, the input and the tick), lands it on the
  ground and brings it to the camera; the window's terrain and biomes start by landing,
  and G switches between walking and flying.
  `saving.rs` is what the game itself saves (`Game::save` and `restore`: where
  the player is and how it looks, the body, the hue, the pause, the
  interpolation, the chosen block and whether the shapes or the rooms were
  written).
  With the option `view` the camera starts there, flying, after the opening and
  again on tick 0, over what a save restored.
  `flight.rs` plays, records and reads camera flights;
  the one in `assets/flights/default.flight` is what F plays and `--benchmark`
  flies, the engine's frame-time benchmark, and `--benchmark vertical` flies
  one computed there, down through the ground and up into the sky; `--no-culling`
  after either measures the same flight with every chunk drawn, and
  `--mesher culling`, last, with the culling mesher instead of the greedy one;
  `--world biomes`, in any place, flies over the biomes.
  `--benchmark blasts` flies the recorded flight with the game's option
  `blasts`, under which it orders a ball of air every 2 s (`blasts.rs`, ADR
  0045): what large edits cost the frames.
- `examples/sandbox` (`examples/sandbox/src/main.rs`): its launcher, the
  program, which plays the game as a module. `main.rs` picks `desktop.rs` or,
  on the web, `page.rs`, which fetches the module beside the page
  (`hive::run_served`, or `hive::benchmark_served` at `?benchmark`); `build-module.mjs`, tested by `hook_tests.rs`, writes
  it and its build file under Trunk. On desktop `rebuild.rs` builds the module
  and watches the game's files, and `desktop.rs` reads the command line,
  renders the screenshot scenes
  (the `--screenshot` names above, `reload` being the panel with a failed
  build, and `--hosted` taking any of them of the game as a module), names the
  window's save (`terrain`, `biomes`, `shapes` or `rooms`,
  the same with `-<name>` after it with `--save <name>`, and none with
  `--no-save`) and writes what `--record` recorded.

This section lists more entry points as code appears.
