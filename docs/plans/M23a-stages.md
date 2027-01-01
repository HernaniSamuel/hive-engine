# Plan: M23a Stages by games

Status: Approved
ADRs: 0055, 0056, 0057, 0058 (build on 0003, 0019, 0031, 0033 to 0036, 0043, 0049 to 0054)
Implementer model: opus
Base: 1ce596efdd3b9ef71651dedcc697ff0a8bddcba3
Goal: a game writes stages of generation in its own module, which run in the engine's generation
jobs on desktop and web, alone or among the engine's stages, and can ask for the biome and the
ground of a place.

You see:
`cargo run -p sandbox -- --world biomes`, or `?world=biomes` on the page: islands float
over the land and the sea, grass over the plains and snow over the tundra, made by the game's
module. The slider `sandbox:islands` makes them larger or fewer; at 0 the world of M22a is back,
with what was built in it. A world saved by M22a opens with the islands, and so as another terrain,
with what was built in it out of view until the slider is at 0, as M22a did with the sea. Change
the shape in `islands.rs` and save, with the game open: the islands change and a house on the
ground stays. Agents screenshot the new scene `islands` (some islands from a little below their
tops, land under them), also with `--hosted`, and `biomes`, `forest` and `coast`.

Done when:
- With no stage, every committed hash of a chunk is unchanged, `GENERATOR_VERSION` is still 1, and
  the sandbox with `sandbox:islands=0` has the definition and the save record of M22a (tests).
- The `load` benchmarks of `hive-worldgen` stay within 5 % of `Base` (step 2).
- `cargo bench -p hive --bench stages` fills the view of 12 chunks (9171) with the stage of the
  fixture (step 4), at 1 and at 4 threads: `hosted` at most 1.3 times `none`, and at most 1.2 times
  `linked` (the prototype, whose stage also worked out noise, gave 1.21 and 1.31 for the first, and
  0.94 at 1 thread for the second).
- The same world comes out linked, hosted on wasmtime, and hosted inside a worker in Node, where a
  test proves that the stage ran in the worker (steps 4 and 6).
- `cargo run --release -p sandbox -- --benchmark --world biomes`, two runs each, alternated with
  `Base`, all with `sandbox:sea=0.2`: with `sandbox:islands=0`, the 99th percentile of a frame's
  work and `loaded` are no worse than on `Base` beyond the spread of the runs; with the islands,
  the 99th percentile is at most 1.0 ms in all (some 0.7 ms at M22a), and `loaded` at most 1.3
  times that of `Base`.
- `node scripts/web-benchmark.mjs benchmark world=biomes`, three runs each, medians: with
  `set=sandbox:sea=0.2,sandbox:islands=0` no worse than `Base` beyond the spread; with the islands,
  `loaded` at most 1.5 times that, and the page's `jobs` no higher beyond the spread, which shows
  that the stages ran in the workers.
- The scenes `terrain` and `mountains` are pixel by pixel those of `Base`; the reference images and
  the committed save pass unchanged. `scripts/check.sh` passes.
- Manual: the owner flies among the islands on desktop and in a browser, lands on one, builds,
  moves the slider to 0 and back, and changes `islands.rs` with the game open.

Out of scope:
- Region maps, stages that change the ground (which trees and other stages then see), the road
  between two villages, and whether the engine's land leaves the engine: M23b.
- Trees on the islands: a stage's own trees, or M23b's ground. Caves, ores: their own milestones.
- Questions that name no biome (color and height of a place) for distant terrain: level of detail.
- The stages of several mods and their order; a limit on a stage's time: "Mods and entities".
- 3D noise: caves, the first to need it.

Defaults taken without asking:
- The island stage runs after the trees and writes only over air, so a mountain or a tree that
  reaches an island goes through it.
- The debug map of the biomes shows the engine's land without the islands, and is absent with
  `Land::Empty`. The sandbox has no world of code alone: tests cover it.
- The slider goes from 0 to 1 and starts at 1. The scene `biome-map`, and the others of the world of
  biomes, show the islands as the world does.
- A stage that fails pauses the game also while the world first loads: the module started, and what
  failed is a chunk. The screenshots and the benchmark end with an error instead.
- Open issues: none is worth taking first.

## Design

**`hive-noise`** (new, layer 0, no dependencies): `Fractal::new(seed, wavelength, octaves,
roughness)` and `sample(x, z)`, `mix(u64)` and `named_seed(seed, name)`, moved from
`hive-worldgen` (`noise.rs`, and `mix`, `fnv1a` and `stage_seed` of `seed.rs`), with its
`clippy.toml`. Being public, `new` brings its numbers into range (octaves 1..=8, wavelength at least
1, roughness 0..=1, NaN to the minimum), which leaves the engine's as they are.

**`hive-worldgen`** (layer 2). `Land::Empty`, which has no stage of the engine's.

```rust
pub struct Ground { height: i64, biome: Option<usize>, water: Option<i64>, surface: BlockId }
pub trait Stage: Send + Sync {
    fn name(&self) -> &str;
    fn run(&self, context: &StageContext<'_>, blocks: &mut ChunkBlocks) -> Result<(), StageError>;
}
impl StageContext<'_> { // besides position, stage_seed and chunk_seed
    fn ground(&self, x: i64, z: i64) -> Option<Ground>;             // None: Land::Empty
    fn chunk_ground(&self, cx: i64, cz: i64) -> Option<ChunkGround>; // of a chunk column
}
impl ChunkGround { fn at(&self, x: u8, z: u8) -> Ground } // local, both below 32
Generator::with_game_stages(def, before_trees: Vec<Box<dyn Stage>>, after_trees: ...) -> Self
Generator::generate(&self, pos, out) -> Result<(), StageError>  // the stage's name and why
```

A new `land.rs` holds the land's ground and its kept columns, which the generator now owns. The
stage's own chunk column is kept, as today; another one is read if kept and otherwise worked out
and not kept, as the trees do, so that nothing the view needs is pushed out. `trees.rs` reads only
`land.rs` (ground, bounds) and the biomes' names, never `biomes.rs` or `sea.rs`.
`surface` is the top block of the ground, the bed under water. `Generator::ground` is that of the
context. An error stops the chunk; the engine's stages have none.

**`hive-api`** (the contract; ABI 5), new `stage.rs`:

```rust
pub struct StageDef { pub name: String, pub version: u32, pub values: Vec<String> }
pub struct StageUse { pub stage: StageId, pub place: Place, pub values: Vec<f32> }
pub enum Place { BeforeTrees, AfterTrees }
pub struct WorldGenDef { pub seed: u64, pub land: Land, pub stages: Vec<StageUse> } // no longer Copy
pub enum Land { Hills(TerrainDef), Biomes(BiomeLayout), Empty }

pub trait Stages: Send + 'static {
    fn copy(&self) -> Box<dyn Stages>;
    fn start(&mut self, world: &StageWorld);
    fn run(&mut self, stage: StageId, chunk: &mut StageChunk<'_>);
}
pub struct StageWorld { pub seed: u64, pub biomes: Vec<String>, pub stages: Vec<StageStart> }
pub struct StageStart { pub stage: StageId, pub seed: u64, pub values: Vec<f32> }
impl StageChunk<'_> {
    position(), seed(), uniform() -> Option<BlockId>, get(LocalPos), set(LocalPos, BlockId),
    fill(BlockId), ground(x, z) -> Option<Ground>, chunk_ground(cx, cz) -> Option<ChunkGround>
}
```

- `Game::stages(&self) -> Option<Box<dyn Stages>>` is `None` by default. `Setup::stage` gives the
  `StageId`, in order of declaration; it refuses a bad or repeated name, a value's name that is not
  1 to 64 of `a-z0-9_` or is repeated, and more than 32 stages or 16 values. A game that declares a
  stage and gives no `Stages` does not start (`SetupError::NoStages`).
- `World::stream` refuses with `StreamError::Stage(StageId)` a stage not declared or listed twice, a
  wrong number of values and one that is not finite. The request in force stays.
- `Ground` and `ChunkGround`, with its `at`, are those of `hive-worldgen` with the API's ids;
  `BiomeId` indexes `StageWorld::biomes`, which is sorted by name and empty without biomes.
  `StageStart::seed` is `stage_seed`, `seed()` the chunk's.
- `ground` takes a column in blocks, `chunk_ground` a chunk column in chunks. Both answer `None`
  with `Land::Empty` and for a column outside the world (`WorldPos`'s and `ChunkPos`'s limits),
  never a fault.
- `StageChunk` stands on the trait `StageHost` (blocks, ground, chunk ground), as `World` does on
  `Host`. It holds the chunk as its 65 536 bytes on the wire (ids as little-endian `u16`, x fastest,
  then z, then y), fetched at the first `get` or `set` of a chunk that is not one block; `fill`
  fetches nothing. `uniform`, `get` and the reply see the stage's own writes: `uniform` is the one
  block a chunk was given as or last filled with, and `None` once `set` wrote another.
- **Wire.** `hive_stages(StageWorld)`; `hive_stage(StageId, ChunkPos, seed, Option<BlockId>)`, the
  option being the one block the chunk is made of. Its reply is a tag: 0 untouched, 1 and an id, 2
  and the 65 536 bytes. New imports `stage_blocks`, `stage_ground`, `stage_chunk_ground` (a tag and
  1024 columns, x fastest, then z, each height `i32`, water `i32` or `i32::MIN`, biome `u16` or
  `u16::MAX`, surface `u16`), an enum `StageOp` beside `Op`. They are answered only during
  `hive_stage`, and those of `Op` never there.

**`hive`** (layer 4), new `stages.rs`. A `StageSource` is the game's stages: a number, and either
the linked `Stages` behind a mutex, to copy from, or the module and the bytes its `hive_init` was
given, encoded once. A `GameStage` implements `Stage` for one listed stage. It takes the thread's
copy from a `thread_local` list, by source; one started for another definition is started again,
one whose source is gone is dropped, and one that failed is dropped. It checks every id against the
registry's length and turns bytes into blocks with new functions of `hive-world`
(`ChunkBlocks::from_ids`, `write_ids`).

- *Streaming.* The definition of a request, of an owed order, of a generation job and of the map's
  bands becomes a `Terrain`: `WorldGenDef`, the listed stages and the source. `clamped` orders the
  stages by place, keeping the list's order in each, turns `-0.0` into `0.0`, and makes every place
  `AfterTrees` where there are no trees.
- *Record.* `stage.<name>.` and each of `version`, `order` (from 0), `place` (0 or 1) and
  `value.<value>`: at most 608 more, below the 65 535 of a record.
- *Current or not.* The request has a floor, the lowest revision whose blocks are of its source. A
  chunk, loaded or arriving, is *current* if its terrain is the requested one and it is edited, or
  that terrain lists no stage, or its revision is at least the floor. `wanted`, `leaves` and
  `store` ask this where they compare terrains today. So a chunk the old module made is shown only
  while there is nothing better, and is asked for again, as one of an old definition is today; and
  nothing generated replaces a chunk edited in the requested terrain.
- *Reload.* `World::reload`, part of `commit_reload`, does it before the new module's first tick:
  it puts in the new source and forgets the error below. The request in force and each entry of the
  owed orders, of any terrain, whose stages the new module all declares with the same names,
  versions and values' names go over to the new source: their ids are mapped by name, they get a
  new generator and the next revision, which is also the request's floor, and its cursor goes to 0.
  The others keep the old source, the only one that has that version, hold it alive, and keep their
  revision and floor, so that what they make stays current. A request for another definition is
  always of the running source; its floor is the first revision since the last reload, and so
  chunks of that terrain made before the reload are not current.
- *Owed orders* are written only over an edit, or over blocks from the source their entry has now. A
  result of an older one leaves them owed, and the chunk is submitted again.
- *Faults.* A job gives `Result<ChunkBlocks, StageError>`. An error stores nothing.
  - From the running source, streaming keeps the first one, leaves the chunk's orders owed and
    submits nothing more. `Simulation` turns it into `GameFault::Stage { stage, why }` right after
    it takes results: in `step`, which then does not run the tick, and in `finish_loading` and
    `finish_orders`, which return. The screenshot and the benchmark then fail with it (the
    screenshot asks for `Runner::fault` already). A save under way is not written, and the last one
    stands.
  - From an older source it never pauses. It is logged once a source. If the chunk's request or
    orders went over to the new source, it is submitted again from there; if not, the chunk stays
    out until the request changes, and the orders are dropped with a warning, since no code can
    make it.

**The web** (steps 5 and 6). `hive-jobs`: `Jobs::share(bytes) -> Shared` numbers bytes that every
worker gets once, before any later job, and forgets when the last `Shared` drops; in a job,
`hive_jobs::shared(number)` gives them back, on native from a table of the process. A worker takes
them through a fifth export, `hive_job_share`. `Jobs::with_worker_script(&'static str)` adds a
script to the workers' own: it gives functions by name, and `worker.js` answers with them the
imports called `__wbg_<name>_<hash>`, while all others still throw. Such an import takes and
returns only numbers (bytes as an address and a length in the program's memory), since a worker has
none of `wasm-bindgen`'s code for other types. `hive-module`, new `worker.rs` and
`worker_modules.js`: instances inside a worker, over three such imports (new, call, drop) and
exports of its own that answer the module's imports, with the checks and errors of `web.rs`. No
borrow is held while a module runs, since its imports come back in. Its `Module` becomes a number
into a table of the page's thread, so that jobs can hold it. On native the script is empty.
`GenerateChunk` is portable if its stages are hosted, sending the source's shared number and the
listed stages; a linked game's is a closure. `jobs` with the workers off runs on the page as today.

**The sandbox**, new `islands.rs`, the stage `sandbox:islands`, version 1, value `amount`. At 0 the
game leaves the stage out of `WorldGenDef::stages`, as it leaves out the sea. Else, with `v` the
slider and each noise seeded by `named_seed(stage seed, name)`, the names `mask`, `middle` and
`rough` in the order below: `m = Fractal(260, 4, 0.5) - (0.6 - 0.38 v)`; no island where `m <= 0`.
Else the middle is `232 + 14 * Fractal(900, 2, 0.5)`, the top `min(24 m, 8)` above it and the
bottom `min(150 m, 44) + 80 min(m, 0.1) (1 + Fractal(40, 3, 0.6))` below it. The top block is the
surface of the column's biome (over the mountains, stone), the rest stone. The spans of a chunk
column are kept in the copy, at most 1024 columns, the oldest leaving first. The implementer may
tune the numbers by pictures. No island may stand over `BIOMES_LANDING`, or a player would land on
it: if one does, the stage's name or numbers change, not the landing.

Native and web run the same code; no y limit is assumed. **Main risk:** the bridge inside a worker,
tried in Node and not yet in a browser. Step 5 tries it there first; if it fails, the step stops and
the owner decides, with steps 1 to 4 already of use.

Dependencies: none external. `hive-worldgen` and `sandbox-game` gain `hive-noise`.

## 1. feat(noise): a crate of noise that games may use
- Status: done
- Changes: `hive-noise`; `hive-worldgen` uses it; `crates/hive/tests/layers.rs` (the list of
  libraries for games); ARCHITECTURE.md (crate map, dependency rule).
- Tests: committed hashes of a grid of values, on native and in the gate `worldgen-wasm`; the
  noise's tests move with it; `new` with numbers out of range; the layer test lets a game use
  `hive-noise` and still refuses `hive-world`; every hash of a chunk is unchanged.
- Decisions:
  - `chunk_seed` stays in `hive-worldgen` (`seed.rs`), over `hive_noise::mix`: it takes a
    `ChunkPos`, and `hive-noise` knows no chunks. `fnv1a` stays private: `named_seed` is its use.
  - `stage_seed` is renamed `named_seed` in the engine too, with no alias, since it also seeds the
    noise of biomes, the sea and trees. `StageContext::stage_seed` keeps its name.
  - `Fractal::new` clamps with a function of its own, NaN to the lower end, as `hive-worldgen`'s
    `clamp` for `f32` does, and not with `f64::max`, which does not fix the sign of a zero. The
    wavelength has no upper limit, as the plan gives none: an infinite one gives one value
    everywhere. The engine's definitions were already inside these ranges.
  - A coordinate that is infinite or NaN gives NaN, which the docs of `sample` say: a check in each
    sample would cost the engine time for a case no block column has.
  - `Fractal` is `Clone` and `Debug`: it is public now, and a game's stages are copied for each
    thread (ADR 0056).
  - `clippy.toml` is copied, not moved: `hive-worldgen` still computes in floats, and Clippy reads
    only the nearest file.
  - What a sample goes through is `#[inline]`, and so is `mix`. Without it the move to another crate
    made the `load` benchmarks 3 to 6 % slower, also with only `sample` and `mix` inline; with it
    they are within 1.1 % of `Base` (ms, before and after: hills 74.1 and 74.7, biomes 164.3 and
    164.4, trees 191.0 and 192.2, trees-many 334.2 and 335.6, sea-inland 215.0 and 216.0, sea-coast
    193.3 and 195.3).
  - The committed hashes are of six grids of 64 by 64 values: the sandbox's hills, one octave alone,
    every octave with numbers not exact in binary and between blocks, the shortest wavelength, far
    out at 2^52, and the world's end, where a cell passes an `i64`. Each case's seed is the
    `named_seed` of its name, so the hashes cover the seeds too. The code of `Base`, run apart on the
    same grids, gave the same six hashes.
  - The gate `worldgen-wasm` runs a second module, the example `noise_fingerprint` of `hive-noise`,
    with the same script (`scripts/check.sh`, `scripts/wasm-fingerprint.mjs`), not listed in the
    changes above. A name of its own, since examples of all crates are built into one directory.
  - A launcher may not use the libraries for games: ADR 0058 gives them to games alone, and a test
    says so. ARCHITECTURE.md also names the new crate under "Where to start reading".

## 2. refactor(worldgen): let stages ask for the ground
- Status: done
- Changes: `land.rs`, `stage.rs`, `generator.rs`, `biomes.rs`, `trees.rs`, `columns.rs`;
  `Land::Empty`; callers in `hive`; ARCHITECTURE.md. The commit body has the `load` benchmarks
  before and after.
- Tests: hashes unchanged; `ground` and `chunk_ground` of a context equal `Generator::ground` in
  the hills, inland, on a coast and at sea, for its own and far columns, at negative positions and
  at the world's edge; a far column asked for is not kept; `Land::Empty` is air, has no ground and
  round-trips; stages before and after the trees see what they should; an error stops the chunk and
  names the stage.
- Decisions:
  - `land.rs` holds `Survey`: the hills or the biomes' field, and the kept columns. The generator and
    the stage that lays the land share one. `Ground` moved there. The noise of the hills is a type
    `Hills` in `terrain.rs`, built once: the stage built it again for each chunk column.
  - The trees ask `StageContext::chunk_ground`, the same call a game has, so there is one door. They
    use three things a game does not get: `height` and `lowest` of a `ChunkGround`, which skip what
    they do not need in the loop over blocks, and `Bounds`, given when the stage is built.
  - A `ChunkGround` that is not kept works out a block column when asked and remembers it, as the
    trees did, since they read few of the 1024 and most columns around a chunk are not kept yet. It
    remembers in `Cell`s, so it is not `Sync`; each job has its own.
  - `Bounds::sea_level` is there because `Ground::water` is `None` over the bed of a sea whose water is
    air, where no tree grows today. By `water` alone such a world would have got trees, which no
    committed hash covers; a new test does.
  - `trees.rs` still names the type `Biomes`, in the signature of `Trees::new`, and uses only
    `Biomes::index_of`, which was its own function, and the number of biomes.
  - `ground` in the chunk's own column works the whole column out and keeps it, also in a chunk of sky.
    `ground` of a far one works out that block column alone. `Generator::ground` gives the same and
    still neither reads nor fills what is kept, since the map asks it for thousands.
  - `chunk_ground` outside the world is `None` here too, since its blocks would pass an `i64`. Every
    `i64` is a block column of the world, so `ground` has no such case. `ChunkGround::at` panics on a
    local position of 32 or more, which would read another column.
  - `StageError` has public `stage` and `why`, for `hive` to send it between copies of the program
    (step 6), and `StageContext::error(why)` makes one with the stage's name. After an error `out` is
    half a chunk, which the docs say not to use.
  - Names are checked over the whole list, the engine's stages included. Without trees the two lists of
    `with_game_stages` run one after the other.
  - `Generator::with_stages` stays, as `with_game_stages` over `Land::Empty`: the tests of stages use it.
  - `hive` cannot give a generator a stage before step 3, so its job expects no error. The record of
    `Land::Empty` has no settings, which no other land's has; no game can ask for it before step 3.
  - `Scripted`, a stage that runs a closure, is in `stage.rs` for the tests of three modules.
  - The `load` benchmarks are within 3 % of `Base` (ms, medians of two runs each, alternated; `Base`,
    step 1, step 2): hills 73.9, 74.0, 73.6; biomes 164.1, 163.5, 166.2; trees 190.5, 189.5, 192.8;
    trees-many 332.9, 332.0, 339.4; sea-inland 214.7, 214.1, 220.7; sea-coast 193.4, 193.1, 199.1.
    `#[inline]` on the field's functions did not change the sea's 3 %, and was left out.

## 3. feat(api): let a linked game write stages of generation
- Status: done
- Changes: `hive-api` (`stage.rs`, `setup.rs`, `terrain.rs`, `game.rs`, the wire, `dispatch.rs`,
  `guest.rs`, `module!`, ABI 5); `hive-world` (`from_ids`, `write_ids`); `hive` (`stages.rs`,
  `convert.rs`, `streaming.rs`, `simulation.rs`, the record, the fault); ARCHITECTURE.md, contract
  6. A module that declares a stage is refused at its start until step 4.
- Tests: each refusal of `Setup::stage` and `stream`; the encodings, and `StageChunk` over both
  sides joined; a stage alone over `Land::Empty`, before and after the trees, one that reads, one
  that fills, one that touches nothing; the same world with 1 and 8 threads and in another order of
  chunks; edits come back when a stage, its version or a value changes and changes back; the record
  without stages is that of `Base`; an unknown id pauses the game, `finish_loading` returns and no
  owed order is lost.
- Decisions:
  - Only what a linked game needs is here. A linked game has no reload, so the floor, *current*, the
    swap of sources and the errors of older ones wait for step 4. `StageSource` has the linked form
    alone and no number: it is known by the address of its `Arc`. Steps 4 and 6 need the number.
  - `StageId` is a `u8` (32 stages) and `BiomeId` a `u16` (256 biomes, and 65 535 is none on the wire).
  - `StageChunk::get` takes `&mut self`, since the first one may fetch the blocks. A `set` of the block
    that is already there, and a `fill` with what the chunk is made of, change nothing, so the reply
    stays "untouched" and the engine does no work for it.
  - `ChunkGround` is made by `ChunkGround::new` from a closure, public so that a game can test a stage
    over ground of its own. It holds the 12 bytes a column has on the wire; heights beyond an `i32`
    are brought to the nearest, which no ground of the engine's reaches.
  - `StageHost::blocks` replaces what the buffer held. `StageReply` is public, as the reply the host
    gets, and prints no blocks. A linked stage gives it too, so what it wrote is checked as a
    module's will be.
  - `SetupError` has `TooManyStages`, `TooManyValues` and `InvalidValue`, the last two with the name of
    the stage, and `NoStages`. `Game::stages` is asked only of a game that declared a stage: in
    `Run::stage_code`, which a hosted game answers with none, or, in a module, in `hive_init`, which
    keeps the code for `hive_stages` and `hive_stage`.
  - `World::stream` checks the land, then the stages, then the radius; the first that is wrong is the
    error.
  - `WorldGenDef::stage_seed` is new in `hive-worldgen`, not listed above: `StageStart::seed` must be
    known before the first chunk, and `hive` may not use `hive-noise` (gate `headless`).
  - `ChunkBlocks::from_ids` takes how many blocks are known and gives the first id that is not one, in
    one pass over the bytes. The source keeps the length of the registry it was made with.
  - A copy is started for each generator, not for each `StageWorld` that differs: two definitions with
    another land have the same one, and a copy may keep what it asked of the ground. It is out of the
    thread's list while it runs, so one that fails or panics is gone without more code.
  - `Terrain` holds the listed stages in an `Arc`, since each job has a terrain, and its `encode` sends
    the land alone: jobs with stages do not travel, and the map's bands read only the ground. A
    terrain that lists no stage has no source, so it is equal to that of a game that declares none.
  - The map of the biomes is worked out again when the land changes, not when a stage does.
  - `GenerateChunk` gives a `Result` with an encoding, though no job that travels can fail yet: the
    type is that of step 6. A chunk that failed counts neither in `chunks_generated` nor in the time
    of the jobs.
  - After the first error nothing is submitted, results in flight are still taken, and the failed chunk
    is not loaded, so it is still wanted. What it was owed is in the running game only: a paused game
    saves nothing, as with any fault.
  - A tick before which an error is found does not run and is not counted, so `Runner::frame` counts by
    `Runner::tick`.
  - The engine offers the three `StageOp` imports already, since every module built with `module!`
    asks for them, and refuses them with "a chunk can only be reached while a stage runs". A module
    that declares a stage is refused with `GameFault::Stage`, which says why with the stage's name.
  - `client/app.rs`, not listed above, logs the fault of a linked game once: the panel has a line for
    a hosted one alone, and the window would stop with nothing to say why.
  - `WorldGenDef` is no longer `Copy`, so the callers that build one, in `hive` and in the sandbox, got
    `stages: Vec::new()` and two test helpers of the sandbox borrow.
  - The tests use a `Stages` that runs a closure and logs what it is started for (`stages/tests.rs`).
    The world of 8 threads is made by 8 threads that share a generator, where a test can count the
    copies, and once more by the pool. The tests of the record are in `streaming.rs`, beside those of
    the land, with the one of `Land::Empty` that step 2 left.

## 4. feat(hive): run the stages of hosted games
- Status: done
- Changes: `stages.rs`, `module_game.rs`, `program.rs`, `simulation/reload.rs`, `streaming.rs`; a
  stage in the fixture `module_fixture`; the bench `stages`, over the biomes, sea and trees of the
  sandbox's land as the `load` benchmarks have them; `client/benchmark.rs`, which fails on a fault;
  ARCHITECTURE.md. The fixture is an example of `hive-api`, which depends on no crate of HIVE, so
  its stage has no noise: a ball of one block, of radius 40, in each cell of 8 by 8 chunk columns,
  its middle at height 232 and at a place in the cell drawn from the stage's seed by integers. It
  writes only over air, block by block, and asks `chunk_ground` for each chunk column a ball is in.
  A test counts that it touches at least 100 chunks of that view. What noise costs in a module is
  seen in step 7. On the web the stages run on the page's thread until step 6.
- Tests: linked and hosted worlds are equal; a panic in a stage, a reply that does not decode and
  an import of the wrong kind each pause the game with the stage's name, and a mended module goes
  on; after a reload of the same version, edits stay, also one made while the new chunks are on
  their way, and land follows the new code in every chunk no one edited, also with jobs of the old
  module in flight at the reload; an error of the old module that arrives after the reload does not
  pause; a stage fault, then a mended module whose first tick makes no request, or one that is
  refused, and the failed chunk loads with its owed orders; a version raised and then no request,
  or one refused, where `finish_loading` ends and the chunks of the old module stay, and then a
  request, which replaces them; the screenshot and the benchmark fail on a stage fault; with
  another version the edits are out of view and stored; a reload that changes no stage leaves every
  chunk's version; orders owed in the requested and in another terrain survive a reload, over the
  land of the new module, and of the old one if the version differs; no copy outlives its source by
  more than the next job of its thread.
- Decisions:
  - Code of a hosted game runs in a wasmtime store, whose imports are `'static`, so what answers them
    owns what it reads. `LentChunk` (`stages.rs`) is the chunk handed to the instance and back: the
    blocks move, none are copied. `hive-worldgen` gained `LandView`, by `StageContext::land`, the same
    answers about the ground without the context's borrows. The plan does not list that crate.
  - On the web `Module` is already a number into a table of the page's thread, which the plan has in
    step 6: a source holds the module, sources are in jobs, and jobs are `Send`. An entry goes with its
    last clone.
  - `StageCode` is the code of a game, linked or hosted, and `CodeCopy` a thread's copy of it. A source
    has a number from a counter of the process, by which copies and results are told apart. The bytes
    of `hive_init` are kept by `ModuleGame::start`, only for a module that declared a stage.
  - A new instance runs `hive_init` with the same bytes, and only whether it succeeded is looked at:
    what it declares is known. Whatever fails as it starts is the stage's error, with its name.
  - Which imports are answered follows from what is lent, in one `Answers`: the world during a tick, the
    chunk during `hive_stage`. Each refuses the other's with the message it had.
  - `WorldState::set_stages` is apart from `WorldState::reload`, which many tests call for blocks,
    biomes and trees alone; `commit_reload` calls one after the other.
  - Revisions count over the whole `Streaming`, not in each request, so that "the first revision since
    the last reload" holds for a request made later. Terrains that list no stage never go over: nothing
    of theirs changed.
  - Values go over by name too, as the ids do: a module may declare them in another order. One generator
    is made for each terrain, which the request and the owed chunks share, as before.
  - A result of an older source for a chunk that is owed orders is neither stored nor shown, though it
    could be shown until the next: a loaded chunk is owed nothing in its terrain, and the code stands
    on that. A chunk read back from the save is taken whoever asked for it.
  - `unmakeable` has the chunks that no code can make, until the request changes, so that the walk does
    not ask for them for ever and `finish_loading` ends. `failed_sources` has the sources logged.
  - `drop_unused_copies` runs first in each job that makes or decodes a chunk, not only when a stage
    runs: the new game may have no stages. Copies are then started in the same job.
  - The biome map forgets its generator after each run of the panel: hidden, it held the old module
    alive. From the review: a test counts who holds the generator after a run that drew the map.
  - `ScreenshotError::Module` is now `Fault`, "the game failed": a linked game has no module to blame.
    `RunError::Fault` is its like for the benchmark, whose `BenchmarkRun::game_ran` is asked before each
    frame. `client/app.rs`, not listed above, calls it. A panic of a module's tick ends the run too,
    which before never ended. A fault after the last measured frame does not lose the report.
  - `Jobs::with_threads` is public and `Runner::with_threads` new, for the bench to have 1 and 4 threads.
  - The fixture's stage is in `module_fixture/ball.rs` and the land of the `load` benchmarks in
    `module_fixture/load.rs`, a copy, since a module sees no crate of HIVE. A ball's middle keeps 40
    blocks from the sides of its cell, so a chunk asks about one ball. The draw is SplitMix64's. The
    options choose the version, radius and block of the ball, the view, and where it fails; the block is
    no value of the stage, so that another one is new code under the same declaration.
  - The bench times the first tick and the load, without the start and the end of the game, and with the
    start of each thread's copy, which a player waits for too. Medians in ms at 1 and 4 threads: `none`
    164.2 and 50.0; `linked` 186.5 and 55.2; `hosted` 202.7 and 62.4. `hosted` is 1.23 and 1.25 times
    `none`, and 1.09 and 1.13 times `linked`, within the limits.
  - What a reload does to chunks and orders is tested in `stages/tests/reload.rs` with linked closures,
    where a test says what each code writes and when each job runs; `module_game/tests/stages.rs` has
    the same paths through real modules, and modules in the text format for what a built one cannot do.
    A test of random reloads, requests, edits and orders checks each view against a model. Four faults
    put into `streaming.rs` by hand (no floor, late results taken for owed chunks, no first revision, old
    errors kept) each failed at least one test.

## 5. feat(jobs): give the workers bytes and imports
- Status: done
- Changes: `hive-jobs` (`web.rs`, `worker.js`, `pool.rs`); the example `job_cases`; ARCHITECTURE.md,
  contract 2.
- By hand, before the rest: a throwaway page whose worker calls one scripted import, run once in the
  browser `scripts/web-benchmark.mjs` finds. The commit body says what came of it.
- Tests, in Node: a job reads shared bytes; bytes shared before and after the workers start;
  forgotten ones are gone; a job whose worker is lost runs elsewhere with them; an import the
  script gives answers and any other still throws; natively, shared bytes and their end.
- Decisions:
  - By hand, first, in Brave (Chrome 159) without a window: a page with a program of `wasm-bindgen`
    0.2.130, whose copy in a worker of a `blob:` called one scripted import. It compiled and ran a small
    module from the copy's memory, whose own import came back into the copy, and compiled the sandbox's
    module (897 KB) in under 1 ms; two other imports threw. After the step, every case of `job_cases` ran
    in that browser too, over its real `Worker`.
  - `with_worker_script` is a constructor, as `with_threads` is, and `Jobs::new` is it with no script: the
    workers start once, so a script set later could come too late.
  - The script is put after `worker.js` in the same `Blob`, in a function of its own, so that it is not
    evaluated from a string, which a page's policy may forbid, and its names clash with none. It has two
    names to use: `answerImports(functions)`, and `program()` for the copy's exports. A syntax error in it
    stops the workers, and the jobs run on the page.
  - The functions are in a `Map`: in a plain object an import called `toString`, as `js-sys` has, would
    find the one every object has. The test uses that name for the import that is not given.
  - An import's name is matched whole, `__wbg_<name>_` and 16 hexadecimal digits, as 0.2.130 writes it. The
    name is the `js_name` if there is one.
  - The table of shared bytes and the handle are in `share.rs`, not listed above, since native, the page and
    the workers all use them. The table is of the program, so the page and an inline pool read from it too,
    and `shared` gives `Option<Arc<[u8]>>`: nothing is copied, and a job may keep what it read.
  - Numbers are `u32`, from a counter of the program: JavaScript holds them exactly, and two pools never
    use the same one.
  - `Shared` does not touch the pool when it drops, or jobs that hold one could not be `Send`, as the web's
    pool has values of JavaScript. The pool has weak handles, and each time it may send jobs it first
    compares them with what each ready worker has. So a worker forgets at the next `run_pending` or answer,
    also when there are no jobs or the workers are off.
  - `hive_job_share(number, len, keep)` both keeps and forgets, so that the plan's fifth export is enough.
    Forgetting is not "no bytes": empty bytes may be shared.
  - A worker that cannot be sent the bytes, or has no memory for them, is dropped as a lost one is. In a
    browser it goes on getting messages until the page knows, and a job without its bytes would answer with
    a panic, which ends the page; so it gives up its program and answers nothing. Node ends the thread
    instead, so only the run in the browser showed this.
  - A worker that refused a message of jobs was dropped with the older jobs it had not answered, whose
    results then never came. `Crew::dismiss`, which every way of losing a worker now uses, puts them back;
    a case tests it.
  - The pool's private `Shared` is now `Common`: the plan gives the name to the public type.

## 6. feat(module): run modules inside Web Workers
- Status: done
- Changes: `hive-module` (`worker.rs`, `worker_modules.js`, `web.rs`); `hive` (`GenerateChunk`, the
  map's bands, the pool's script); ARCHITECTURE.md.
- Tests, in Node: the cases of `hive-module`'s web tests inside a worker; a stage run in a worker
  gives the chunks of native, with a count that shows it ran there; its panic pauses the game with
  its message; a reload during loading; the jobs' bytes round-trip.
- Decisions:
  - One `Module` and one `Instance` serve the page and a worker, told apart by how the module was made:
    `Module::for_worker(bytes)` is for a job that was decoded, since step 5 found that only such a job
    is sure to be in a worker. On native it is `compile`. In a worker the module is its bytes, compiled
    for each instance: a worker makes one a source, and compiling took under 1 ms (step 5). Bytes that
    are no module are then found as an instance is made.
  - `Module` keeps its bytes, on native too, so that nothing above it needs to: some 1 MB more in the
    page, and as much again in each worker.
  - The three imports are `hive_module_new`, `hive_module_call` and `hive_module_drop`, names no other
    import has, since step 5 matches an import by its name alone. The first two answer with a float: a
    result from 0 on, or below it the code of an error, whose texts the script leaves in the program.
  - Four exports for the script: `hive_module_ask` (the checks, and where the request goes),
    `hive_module_answer` (the operation), `hive_module_reply` and `hive_module_leave`. Two halves, since
    only JavaScript can copy between the two memories. `web.rs` uses the same two (`State::ask` and
    `answer`), so the checks and the errors are one code. `Held` is the cell that an overflow cuts.
  - The script gets the address of the instance's state, not a number: a table would stay borrowed when
    a stack overflow goes through the program in the middle of a look-up. This is the crate's first
    `unsafe` code on the web. The script marks when an import began and ended, never uses the address
    after one that did not end, and says so, and then the state is made again as on the page.
  - `StageSource` is shared as two `Shared`, the module and the request of `hive_init`, not one: as one,
    the module would be copied after the request, and a worker would need a slice of it. The bytes of a
    job name both numbers, and have the source's own number and its count of blocks.
  - A worker finds its source by that number (`StageSource::sent`), held weakly, so that terrains of one
    source share an instance, and the source goes with the last generator of it.
  - `Terrain::encode` has the stages and the source, in the encodings of `hive-api`. The map's bands send
    it too, so that they and the chunks share a generator in a worker. With a linked game, whose code
    cannot travel, the bytes are the land alone, which is all a band reads.
  - `set_stages` and `with_stages` of `WorldState` take the pool, to share with. `stages::game_jobs` is
    the pool with the script, for `Simulation`, `Runner` and the screenshot.
  - The tests in Node are the example `worker_cases` of `hive`, run by `tests/web_workers.rs`: also the
    cases of `hive-module`, which may not use `hive-jobs`, a crate of its layer. The cases for the web
    alone moved to `tests/cases/web.rs` of that crate, for both examples to include.
  - What shows that the stages ran in the workers: the page makes no instance but the game's own, whose
    stages never run, and the workers were sent at least as many jobs as there are chunks.
  - The worlds made there are compared, as a hash of each block, with those of wasmtime. The reload is
    between two small modules in the text format, which differ in the block their stage fills with, since
    only tests inside the crate can change a running game's options. Two faults put in by hand (a source
    found whatever its number, jobs with stages kept on the page) each failed the test.
  - `node_example.rs` has a field for the default features, which `hive` is built without here, and
    `worker_shim.js` says how many workers are ready, before which the page would run the jobs itself.
    `criterion` and `cargo_metadata` are dev-dependencies of `hive` on native alone, as its example is
    built for the web; it gains `wat` and the crates of `wasm-bindgen`, all in the workspace already.
    The gate `clippy-wasm` names the example.
  - By hand, in Brave (Chrome 159) without a window: every case of `worker_cases` over its real `Worker`
    gave the same text, and the sandbox's page loaded the world of biomes with 4 workers.
  - From the review of step 5: `with_worker_script` says that an import is matched by its name alone, and
    what a broken script does.

## 7. feat(sandbox): floating islands
- Status: done
- Changes: `sandbox-game` (`islands.rs`, `terrain.rs`, `lib.rs`); the launcher (the scene
  `islands`); README, CLAUDE.md (the scenes). The commit body has the desktop and web benchmarks.
- Tests: `sandbox:islands` at 0 gives the definition of M22a, and a save of M22a has its brick in
  view there; islands are whole across the borders of chunks, block by block against a slow
  version; no island writes over land or a tree; the top follows the biome; none over the landing;
  the scene linked and hosted.
- Decisions:
  - The mask's wavelength is 320, not 260, chosen by pictures: at 260 an island hung right under the
    start of the scene `biomes` and hid the beach, the desert and the pines it is there to show. At 320
    the land that scene, `coast` and `forest` are there to show is all in view, and the nearest island
    to the landing is some 90 blocks away. The other numbers, the stage's name and those of its noises
    are the plan's.
  - `terrain.rs` declares the stage, beside its slider and so in the world of biomes alone, unlike the
    blocks, biomes and trees, which every world declares. A declared stage gives the engine the
    module's code to hold and, on the web, to send to each worker, which the other worlds do without.
  - The slider comes after the sea's. Like the sea's, it leaves its part out at 0, so the definition is
    that of M22a. `Place::AfterTrees`, as the plan's defaults say.
  - The top block goes by the biome's name, in `islands.rs`, as `trees.rs` names biomes, and a test
    compares it with the surface each biome declares. It is not `Ground::surface`, which is a beach, snow
    or the bed of the sea. "Snow over the tundra" is the block `frost`, the surface of that biome.
  - What is kept of a block column is its bottom and top, as `i16`, and its top block: 6 KiB a chunk
    column with islands, and nothing for one without. So the ground is asked for once a chunk column, and
    only where there is an island. A `BTreeMap` finds them and a queue has their order of arrival.
    1024 columns hold the some 900 of the largest view distance.
  - A chunk beyond the heights an island can have, worked out from the numbers, is left before anything
    else, and so is one of a single block that is not air.
  - The formula is compared with one written again in the tests, with the numbers as literals, block by
    block: over a land of narrow strips of biomes, in two orders of chunks, and in the sandbox's world.
    The place where a mountain and its pines reach into an island, (-2752, 6688), was found by a search:
    pines stop under the snow, at 170, and few islands hang so low.
  - Tests of older worlds set `sandbox:islands` to 0 where they compare blocks or a definition. The test
    of the landing reads the sea under the islands, which hang far above its line of sight. The game of
    M21 in the tests of saves became one of M21 or M22a (`BeforeIslands`), which differ in the sea.
  - The scene `islands` looks from y = 232 at an island of grass and one of stone, over the plains, a
    mountain, a beach, the desert and the sea.
  - From the review of step 1: README.md and, with the owner's word, CLAUDE.md say that
    `worldgen-wasm` runs the noise too.
    ARCHITECTURE.md names `islands.rs` as the model of a game's stage.
  - Desktop (RTX 3060, 1920x1080, `sandbox:sea=0.2`), two runs each, alternated; work's 99th percentile
    in ms, then `loaded` in s: `Base` 0.70, 0.70 and 1.18, 1.18; islands at 0: 0.70, 0.70 and 1.18, 1.19;
    with the islands: 0.71, 0.67 and 1.19, 1.19. Within the limits. `worldgen` a frame goes from 0.021 ms
    to 0.027, and the blocks in memory from 52 MiB to 66.
  - Web (Brave, 4 workers), three runs each, alternated. `loaded` in s: `Base` 0.96, 0.97, 1.03; islands
    at 0: 1.11, 1.02, 0.98; with the islands: 1.06, 0.97, 0.98. Work's 99th percentile in ms: 2.5, 2.4,
    2.6; 2.6, 2.4, 2.6; 2.7, 2.8, 2.8. `jobs` a frame in ms: 0.0143, 0.0147, 0.0155; 0.0165, 0.0161,
    0.0184; 0.0192, 0.0194, 0.0205.
  - So `jobs` misses its limit: medians 0.0147, 0.0165 and 0.0194, each step beyond the spread. Three more
    runs each say the same (0.0137, 0.0136, 0.0159; 0.0154, 0.0181, 0.0189; 0.0200, 0.0196, 0.0210). It is
    2 and then 3 µs a frame, some 5 in all. The stages did run in the workers: with `workers=0` they take `jobs` from
    0.254 ms to 0.362. Likely causes, not measured apart: the 935 KB of the module sent once to each
    worker, also with the islands at 0, and the islands' own chunks to mesh (0.85 a frame against 0.75).
    The owner accepted the miss: some 5 µs of a frame, and `workers=0` shows what the limit was for.
  - The scenes `terrain` and `mountains` are byte for byte the files `Base` writes.
