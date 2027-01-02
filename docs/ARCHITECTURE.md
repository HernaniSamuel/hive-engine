# HIVE architecture

A map, not an atlas. This file says *what exists, where it lives, and which rules
hold between parts*. *How* each part works is in that crate's own `//!` docs;
*why* a decision was made is in [`adr/`](adr/).

What belongs here is what someone must know *before* opening a crate: the
crates and their layers, the contracts between them, and the rules every crate
follows. How one module works, its numbers, its special cases and its panel or
command-line options go in that module's docs, and are not repeated here. A new
feature usually changes a line or two of this file, or none.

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
| 0 Foundation | `hive-noise` | noise and seeds that give the same bits everywhere; a library for games | skeleton |
| 1 Data | `hive-world` | coordinates, block registry, chunk storage, change tracking | skeleton |
| 1 Data | `hive-assets` | decoding textures, their mip levels and texture arrays, and sounds; block models later | skeleton |
| 2 Systems | `hive-worldgen` | terrain, biomes and their sea, structures: the ordered stages that make a chunk, which ask for the land's ground through one door (ADR 0055) | skeleton |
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
(`client/app.rs`).

### Dependency rule

A crate may depend only on crates in **lower** layers. Crates in the same layer
never depend on each other; layer 2 systems talk only through layer 1 data.
This rule is what makes local optimization possible: `hive-mesh` can be
rewritten without `hive-physics` noticing.

A game is two packages (ADR 0035): the game, in layer 5, which uses only
`hive-api` (its tests may use `hive`), and a launcher, the program that opens
the window, in layer 6, which may use `hive`, `hive-api` and games. A game may
also use the *libraries for games*, which it compiles into itself and which need
no engine at run time: today `hive-noise` alone (ADR 0058). `hive-api` depends on
no other HIVE crate and is a dependency only of `hive`, which hosts it, of games
and of launchers.

The test `crates/hive/tests/layers.rs` checks the rule on every workspace
member, for every dependency kind, dev-dependencies included. It also fails
when its crate → layer table and the crate map above disagree, so neither can
change alone. Breaking the rule needs an ADR, never a change to the test's
table alone.

## Contracts

The interfaces that stay stable while implementations behind them change.
Each is defined (in code, with docs) by the milestone listed.

1. **World access** (`hive-world`, M3). `World` reads and writes blocks by
   `WorldPos`, one at a time, in batches, a whole chunk (`replace_chunk`) or a
   whole region (`fill`, ADR 0045). Every change stamps the chunks it touched,
   and the borders it touched, with a version from one counter of the world, so
   a reader learns what changed by comparing versions (ADRs 0013, 0023).
   Chunks are shared without copying, and what was shared never changes. No
   system reads chunk storage directly, so the storage format can change (one
   id or a flat array → palette → octree) freely. Chunks also turn into bytes
   for another copy of the running program (ADR 0043), which is never a file
   format.
2. **Jobs** (`hive-jobs`, M7). Heavy work (generation, meshing, light
   propagation) is submitted as jobs. Systems never spawn threads, so the same
   code runs on native (thread pool) and web (Web Workers and time slices).
   Each system submits through a `JobGroup<T>` of its own. A job is pure and
   short, about 1 ms at most, with no priority and no cancelling (ADR 0020).
   One that is data, a `PortableJob`, can run in a Web Worker (ADR 0043); a
   closure runs on the page's thread there. Workers are never required. Bytes
   that many jobs read are shared once, by number (`Jobs::share`), and a script
   may answer a few of the program's imports in the workers (ADR 0056), as
   `hive-module`'s does to run modules there.
3. **Render graph** (`hive-render`, phase 3; a fixed pass list until then).
   Every visual feature is a pass that declares what it reads and writes. A
   feature can be turned off, replaced or measured on its own.
4. **Quality settings** (each crate, M1). Each feature exposes its levels
   (off/low/medium/high/ultra) and a time budget. One settings struct per crate,
   gathered by `hive`, implements `Settings` of `hive-diagnostics` and lists its
   fields to a `SettingsVisitor`, which the debug panel implements: no crate
   knows the UI. A visitor may write any value, so a struct clamps what it is
   given. A struct knows neither games nor its own reset: `hive` lays over it
   what a game asked for and what the player holds (ADRs 0038, 0047).
5. **Metrics** (`hive-diagnostics`, M1). Every system reports its time per frame
   under a stable name (`mesh`, `render.shadows`, ...): a `Metric` constant,
   checked at compile time, recorded into the `Metrics` that the caller passes
   (no global recorder, ADR 0008). Optimization claims are backed by these
   numbers or by benchmarks. The GPU's times are metrics too, where the device
   has timestamp queries (ADR 0041).
6. **Game API** (`hive-api`, from M0 as `hive::Game`; ADRs 0003, 0035). What
   games may do, shaped so that it can cross a WebAssembly boundary: handles
   instead of references, fixed entry points instead of callbacks, plain data,
   batch calls, and game state kept outside the game's code. The engine owns
   the world and the parameters, and a game gives its own state as bytes to
   `Game::save` and takes it back in `Game::restore`.

   - **`init` declares** content by name: actions, parameters, textures,
     blocks, sounds, biomes, trees and stages of generation (ADRs 0007, 0012,
     0016, 0027, 0049, 0052, 0055). `Setup` checks what is declared; `hive`
     builds the engine's own tables from it, which only a reload replaces.
   - **`tick` changes** the simulation, and is the only place that does. It
     edits blocks, orders whole regions (`World::fill`, completed later where
     the terrain is not loaded, ADR 0045), asks for terrain around a centre
     (`World::stream`, ADR 0025; a land of biomes may have a sea, ADR 0054),
     casts rays and moves boxes (ADRs 0022, 0026),
     plays sounds, and asks for the engine's values (`Setting`, ADR 0038),
     which hold for one tick.
   - **`present` describes** the frame to draw, as plain data, from `&self`.
   - **`Stages` write terrain**: code of the game's that runs in the jobs which
     make chunks, apart from the tick, in a copy for each thread (ADR 0056). A
     `StageChunk` is all it reaches: the chunk's blocks and the land's ground.
     The request lists the stages, among the engine's or over `Land::Empty`, and
     a save tells terrains apart by their names, versions and values (ADR 0057).
     A module's copies are other instances of it, on the web inside the workers.
     After a reload, stages declared the same make their terrain again, but for
     the edited chunks.

   A game runs **linked** into the program or **hosted** as a WebAssembly
   module, from the same source (ADR 0035). `World` is a thin type over the
   trait `Host`: `hive` implements it with `WorldState`, and in a module it is
   the imports, whose bytes `hive_api::wire` defines (ADR 0033); so is
   `StageChunk` over `StageHost`. A change to those bytes raises `wire::ABI`,
   and modules built before it are refused; a new import, or a new `Setting` at
   the end of the list, does not. A module or a stage that fails pauses the game
   and never the engine. `Runner::reload` swaps a module between two ticks and
   keeps the world, ids following names (ADR 0036). On desktop the launcher
   builds the module and sends it to the window (`run_module`); a page fetches it
   and follows its build file (`run_served`, ADR 0037).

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

The old implementation stays as long as it is useful as a reference in tests.
What a mesher makes is what the GPU reads: `ChunkMesh` and its 8-byte `MeshQuad`
are defined by `hive-mesh` and uploaded by `hive-render` as they are (ADRs 0014,
0042).

## Cross-cutting rules

### Coordinates

Each coordinate space is its own type, in `hive-world`: `WorldPos` (block in
the world, any `i64` on each axis), `ChunkPos` (which chunk, a cube of
`CHUNK_SIZE` = 32 blocks) and `LocalPos` (block inside a chunk, `0..32`).
Conversions are explicit functions, negative positions floor, and no conversion
overflows. Mixing spaces is a compile error, not a visual bug.

The Game API has its own `WorldPos`, `ChunkPos` and `LocalPos`, as it has its
own ids, rays, boxes and terrain definition, in `hive-api`, which depends on no
engine crate (ADR 0035). `hive` converts them (`crates/hive/src/convert.rs`) and
checks every id a game gives, which may be any number.

What an `i64` leaves to the code (ADR 0024): a squared distance between chunks
can pass it, so compare each axis first or square in `i128`; terrain is
computed in `f64`, exact up to 2^53 blocks, and loses detail beyond; drawing
still turns positions into `f32` (ADR 0010).

World space is right-handed with +Y up; one unit is one block, one metre;
angles are radians. A camera with the identity rotation looks along −Z with +X
to its right (ADR 0010). Depth is reverse-Z with an infinite far plane.

A texture is seen from outside the block: side faces have their top towards +Y,
the top face is seen with −Z up, the bottom one with +Z up. The way `u` (to the
right in the picture) and `v` (down) grow on each face, which `cube.wgsl` and
`mesh.wgsl` compute from the position:

| Face | +X | -X | +Y | -Y | +Z | -Z |
|---|---|---|---|---|---|---|
| u | -z | +z | +x | +x | +x | -x |
| v | -y | -y | +z | -z | -y | -y |

### Native and web

Every milestone builds for `wasm32-unknown-unknown`. On the web there are no
threads by default, no `std::fs`, no `std::time::Instant`, and GPU setup is
async. Code that differs per platform lives in `hive-platform`, `hive-jobs` or
`hive-module`, or in the module's side of `hive-api`, which exists only in
WebAssembly (ADR 0034), behind `cfg(target_arch = "wasm32")`, never scattered
through systems. Outside them there are two exceptions: a launcher, whose
`main.rs` picks the desktop's half or the page's (ADR 0037), and, for tests
only, the examples `play_module` of `sandbox-game` and `worker_cases` of `hive`.

Code that a job runs in a Web Worker must not call the browser: no clock, no
log, no `web-sys`. Only the imports that the pool's script answers may be called
there (contract 2).

### Determinism and names

Simulation code is deterministic where clients must agree: world generation
gives the same result for the same seed on native and web, so it avoids float
math whose result differs between platforms and iteration over randomly ordered
collections (ADR 0019).

Content is named (`sandbox:stone`, declared by the game, ADR 0012), with numeric
ids assigned at run time. A name, of anything declared, is at most 128 bytes, so
that a save can always write it. The namespace `hive` is the engine's.

Data written to disk or network is encoded explicitly, little-endian and
versioned, never as raw memory.

### Saves

A world is saved as a set of small files, each of which stands alone (ADRs 0030,
0031): one for the parameters and the game's own state, and one per region of
chunks that has edits, for each terrain. Blocks are names on disk, never
run-time ids, and released versions of the format stay readable, which a
committed save of each version checks.

Three parts share the work. `hive-persistence` turns edits into files and back,
with no input or output. `hive` (`Runner::open` and `Runner::save`, in any
build) starts a game over a save and gives the files that changed. The window
stores them by itself through `hive-platform`'s `storage`: a directory on
native, `IndexedDB` on the web (ADR 0032).

### Simulation and presentation

Single player is a local server (ADR 0004). The simulation (world, game
logic, physics) advances in fixed ticks and owns the game state; presentation
(rendering, audio) reads it, interpolates between ticks, and never changes it.
Input becomes commands that the simulation applies, one `TickInput` a tick
(ADR 0005).

```text
events → InputCollector → Runner: the ticks FixedClock owes → Game::tick → WorldState
                              └→ Game::present → Frame → client → hive-render, hive-audio
```

- **`hive` without its feature `client`** is the simulation: `Runner` is the
  loop with no window, GPU or clock, for tests and a dedicated server. The gate
  `headless` of `scripts/check.sh` keeps winit and wgpu out of it and lists the
  only crates it may use.
- **The feature `client`** (on by default) is the window's loop, `hive::run`,
  and what shares its code: `run_module`, `run_served`, `screenshot` and
  `benchmark`. A picture and a measurement go through what the window does, so
  they cannot draw or measure something else.
- **Terrain** arrives and leaves by jobs around the centre a game asks for:
  *what* a chunk holds depends only on the request and the edits, *when* it
  arrives depends on the machine (ADR 0025).
- **Meshes** are the client's: a cache turns each chunk into geometry once per
  version, by jobs in a streamed world, and hands it to the renderer with a
  version, which uploads it once (ADRs 0014, 0023, 0046).
- **What a player or a tool changes** goes one way: a parameter reaches the
  game on the next tick (ADR 0007), and a setting is laid over the crates'
  structs by the client's `Tuning` (ADRs 0038, 0047). The debug panel is a
  function of plain data; games never see egui, and `hive-render` only paints
  what it produced (ADR 0006).
- **The microphone** is the player's: a game gets a loudness and never the
  samples (ADR 0029).
- **Hot reload** (`Config::hot_reload`, desktop, debug builds by default)
  replaces shaders and textures as their files are saved; a bad file leaves the
  old one. The game's code is reloaded by swapping its module (contract 6).

### `unsafe`

Allowed where it buys measured performance. Every block has a `// SAFETY:`
comment; every `unsafe fn` has a `# Safety` doc section; crates with `unsafe`
run their tests under Miri.

## Where to start reading

Each file opens with `//!` docs: read those first, then its code.

**The loop and the Game API**

| To find | Start at |
|---|---|
| what a game implements, declares and asks for | `crates/hive-api/src/game.rs`, `setup.rs`, `world.rs` |
| stages of generation that a game writes | `crates/hive-api/src/stage.rs`, `crates/hive/src/stages.rs` |
| the bytes between the engine and a module | `crates/hive-api/src/wire.rs`, `dispatch.rs`, `guest.rs` |
| the loop without a window | `crates/hive/src/runner.rs`, `simulation.rs` |
| the engine's side of `World` | `crates/hive/src/world.rs`, `convert.rs` |
| terrain that streams, edits, orders | `crates/hive/src/streaming.rs` |
| hosted games and their reload | `crates/hive/src/module_game.rs`, `program.rs`, `simulation/reload.rs` |
| running WebAssembly | `crates/hive-module/src/native.rs`, `web.rs`, `worker.rs` |

**The window** (`crates/hive/src/client/`)

| To find | Start at |
|---|---|
| the window's loop and its events | `app.rs`, and `crates/hive/src/client.rs` |
| the world's chunks as meshes | `chunks.rs`, `chunks/streamed.rs`, `chunks/swap.rs` |
| the debug panel | `panel.rs`, `debug.rs`, `readings.rs`; the maps in `map.rs`, `biome_map.rs` |
| the engine's values: asked for, held, by name, undone | `tuning.rs`, `values.rs`, `edits.rs` |
| sounds and the microphone, as heard | `audio.rs` |
| the sky's settings | `sky.rs` |
| the window's save | `saving.rs` |
| screenshots and benchmarks | `screenshot.rs`, `benchmark.rs` |
| new modules, on desktop and in a page | `modules.rs`, `served.rs` |

**The systems**

| To find | Start at |
|---|---|
| blocks, chunks, versions | `crates/hive-world/src/world.rs`, `chunk.rs`, `fill.rs` |
| background work and web workers | `crates/hive-jobs/src/pool.rs`, `group.rs`, `share.rs`, `web.rs` |
| metrics and settings | `crates/hive-diagnostics/src/metrics.rs`, `settings.rs` |
| meshers and their shared tests | `crates/hive-mesh/src/lib.rs`, `crates/hive-mesh/tests/meshers.rs` |
| stages of generation, the ground they ask for and shape, their maps | `crates/hive-worldgen/src/generator.rs`, `stage.rs`, `land.rs`, `atlas.rs` |
| terrain, biomes, sea, trees | `crates/hive-worldgen/src/terrain.rs`, `biomes.rs`, `sea.rs`, `trees.rs` |
| noise and seeds, which games may use | `crates/hive-noise/src/noise.rs`, `seed.rs` |
| rays and boxes | `crates/hive-physics/src/raycast.rs`, `boxes.rs` |
| the renderer and its passes | `crates/hive-render/src/renderer.rs`, `frame.rs`, `mesh.rs`, `cube.rs`, `sky.rs` |
| shaders and their reload | `crates/hive-render/src/shaders.rs` |
| textures, from PNG to the GPU | `crates/hive-assets/src/image.rs`, `array.rs`, `crates/hive-render/src/textures.rs` |
| the mixer and the reverb | `crates/hive-audio/src/voices.rs`, `mixer.rs`, `room.rs` |
| the save format | `crates/hive-persistence/src/save.rs`, `format.rs` |
| the platform: storage, sound devices, file watching | `crates/hive-platform/src/storage.rs`, `audio.rs`, `microphone.rs`, `watch.rs` |

**The sandbox**: the game, and the model for the next ones, is
`examples/sandbox-game/src/lib.rs` (a stage of generation of its own:
`islands.rs`); its launcher, with the command line and the screenshot scenes, is
`examples/sandbox/src/main.rs`, with `desktop.rs`, `page.rs` and `rebuild.rs`.
