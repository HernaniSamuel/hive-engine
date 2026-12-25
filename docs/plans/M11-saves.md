# Plan: M11 Saves

Status: Approved
ADRs: 0030, 0031, 0032 (build on 0003, 0004, 0007, 0013, 0019, 0024, 0025)
Implementer model: sonnet
Base: 1e66a5af4170216e8263a9ad51703bd37b1f59de
Goal: `hive-persistence`: a versioned format, every field encoded explicitly, little-endian, with the block names; edits, the player and the sliders still there after a restart, on desktop and web.

You see (`cargo run -p sandbox`, and in a browser):
- Build something, walk away, close the window, open it again: you stand where you
  were, looking the same way, with the game's sliders as you left them and the building there.
- Move a terrain slider: new hills, without your building. Move it back: it returns.
- The panel's group `save` has a slider, `interval (s)`, and a line: when the last save
  was, or in red why it failed.
- `--save castle` opens or creates another world; `--no-save` plays without one.
- The agents look at a new scene, `saving`: `sound` with the group `save` and a failed
  save on the panel. No other scene changes.

Done when:
- The gate passes, with the reference images unchanged, and `headless` allows
  `hive-persistence`.
- A test runs the sandbox, edits in two terrains, saves, opens the files in a second
  `Runner`, and finds the same blocks, player and parameters.
- A committed save of format version 1 opens in `cargo test`, and so does every subset of
  its files.
- `cargo bench -p hive-persistence`, development machine: encoding a surface chunk under
  40 µs and decoding it under 60 µs (prototype: 20 and 32); `save/100_chunks` (100 edited
  chunks encoded and their files listed) under 5 ms; `open/10000_chunks` under 500 ms.
- `--benchmark`, in release, before step 3 and at the end: the 99th percentile no more
  than 5 % worse, since streaming changes. Both numbers go in the commit body.
- Manual, by the owner, on desktop and in a browser: everything in "You see"; ending the
  process from the task manager loses at most about 5 s; a second window, or tab, on the
  same save is refused with a message; no hitch is seen when it saves.

Out of scope:
- Reading regions on demand (ADR 0030): when a world needs it.
- `World::save()` for checkpoints, and a menu of worlds: no milestone yet.
- A game setting the interval: M12, with the rest of the API.
- Dimensions: the format's place for them is in ADR 0030; the milestone that builds them.
- Saving the engine's settings (graphics, audio): no milestone yet.
- Moving encoding to jobs: when the metric `save` shows a need.
- `f32` positions: the game's bytes are its own, so larger positions change no format.

Defaults taken without asking:
- Directory: `%APPDATA%\HIVE\saves\<game>\<save>` on Windows, `$XDG_DATA_HOME` or
  `~/.local/share`, then `hive/saves/...`, on Linux, `~/Library/Application
  Support/HIVE/saves/...` on macOS, from environment variables, with no new crate.
- Names of games and saves: 1 to 64 of `a-z`, `0-9`, `-`, `_`, and none of Windows'
  reserved names (`con`, `nul`, `com1`, ...).
- `--save castle` in the terrain is the save `terrain-castle`, in the shapes
  `shapes-castle`, so a save is never opened by the other world.
- The tick counter starts at 0 in each run. A parameter no longer declared is forgotten.
- The beacon, a playing flight and the mouse capture are not saved.
- The web does not ask the browser for persistent storage, which some show as a prompt.
- After a panic nothing more is written: the state may be wrong.

## Design

**`hive-persistence`** (layer 2; depends on `hive-world` only; no I/O, clock or `unsafe`).

```rust
pub struct SaveFile { pub name: String, pub parts: Vec<Arc<[u8]>> } // content: the parts in order
pub struct TerrainRecord { pub generator: u32, pub seed: u64, pub settings: Vec<(String, Setting)> }
pub enum Setting { F32(f32), U32(u32), Block(String) }
pub struct TerrainId(u32);              // WRITTEN, 0: a world that never streamed; no record
pub struct EncodedChunk { /* Arc<[u8]>, Arc of the names */ } // Send + Sync
impl EncodedChunk { pub fn decode(&self, registry: &BlockRegistry) -> ChunkBlocks; } // compacted
impl Save {
    pub fn new() -> Self;
    pub fn open(files: Vec<(String, Vec<u8>)>) -> Result<Self, SaveError>;
    pub fn block_names(&self) -> BTreeSet<&str>;
    pub fn terrain(&mut self, record: TerrainRecord) -> TerrainId; // the equal one, or a new one; never 0
    pub fn generator(&self, id: TerrainId) -> Option<u32>;
    pub fn set_chunk(&mut self, id: TerrainId, pos: ChunkPos, chunk: Option<&Chunk>, registry: &BlockRegistry); // None: air
    pub fn chunk(&self, id: TerrainId, pos: ChunkPos) -> Option<EncodedChunk>;
    pub fn chunks(&self, id: TerrainId) -> impl Iterator<Item = (ChunkPos, EncodedChunk)>;
    pub fn set_state(&mut self, game: Vec<u8>, params: Vec<(String, f32)>);
    pub fn state(&self) -> (&[u8], &[(String, f32)]);
    pub fn take_changes(&mut self) -> Vec<SaveFile>;   // world.hive last
}
pub enum SaveError { Damaged { file: String, reason: String }, TooNew { file: String, version: u16 }, TooManyBlocks }
```

Two terrains are equal when the seed and the settings are, as lists sorted by name; a name
only one of them has makes them differ, so the milestone that adds a setting has to give old
records its value. `generator` is not compared and keeps the value of the first edit. New ids
are above every one in the files. `open` with no files is `new`; without `world.hive` it has
the regions, an empty state and no parameters. It checks everything, so `decode` cannot
fail; it never panics, nor allocates by a length it has not checked against the file.
*Damage*, besides checksums: an unknown tag or kind, records out of the order below, bytes
after `END` or left in a payload, a block or parameter name that is not `namespace:name`, a
block in the namespace `hive` other than `hive:air`, a repeated name, parameter, setting or chunk, an index or position out of range,
runs that do not add up to 32 768, a region whose name disagrees with its content, and two
regions of one terrain id whose records differ.

*Format, version 1.* All integers little-endian; a string is a `u16` length and UTF-8; a
varint is LEB128 of a `u32`. A file is `HIVE`, a kind (`u8`: 0 world, 1 region), the version
(`u16`), then records: tag `u8`, length `u32`, CRC-32 (IEEE) of tag and payload `u32`,
payload. The last is `END` (0) with the number of records before it (`u32`), which shows a
cut file.

| File | Record | Payload |
|---|---|---|
| world | `STATE` 1 | the game's bytes; exactly one, first |
| world | `PARAM` 2 | name, `f32`; in name order |
| region | `REGION` 16 | terrain `u32`, x, y, z `i64` (chunk coordinates divided by 16, floored); first |
| region | `TERRAIN` 19 | generator `u32`, seed `u64`, count `u16`, then for each setting, in name order, its name, kind `u8` (0 `f32`, 1 `u32`, 2 block name) and value; second, and absent for terrain 0 |
| region | `NAMES` 17 | count `u16`, strings; next |
| region | `CHUNK` 18 | index in the region `u16` (x + 16 z + 256 y), palette count `u16`, that many `u16` into `NAMES`, then runs: palette index varint, length varint, at least 1; in index order |

Blocks run x fastest, then z, then y: fixed here, whatever `Chunk::blocks` does. Files are
`world.hive` and `region.<terrain>.<x>.<y>.<z>.hive`. In
memory a region is a `BTreeMap<u16, Arc<[u8]>>` of whole `CHUNK` records and its names,
which only grow, so a saved file is a few pointers and writing one block encodes one chunk.

**`hive-worldgen`.** `pub const GENERATOR_VERSION: u32 = 1`, beside a note that a change of
a committed hash must raise it, and another beside the hashes. The test holds the version
its hashes are of; it cannot force the raise, so the reviewer checks it.

**`hive`, streaming.** `World` owns the `Save`. `Streaming::kept` goes. A `Request` and a
`Loaded` gain their `terrain: TerrainId`; the `revision` stays, to order results.
- The record of a `WorldGenDef` has the seed and these settings, which are part of the format:
  `terrain.amplitude`, `terrain.base_height`, `terrain.roughness`, `terrain.wavelength`
  (`f32`), `terrain.octaves`, `terrain.soil_depth` (`u32`), `terrain.rock`, `terrain.soil`,
  `terrain.surface` (blocks).
- A chunk is *wanted* when it is not loaded with the request's terrain. A result is stored
  if its chunk is wanted and it is of the request's terrain, or of a newer revision than
  what is loaded, or nothing is.
- `submit` asks `Save::chunk`: with an edited chunk the job decodes it (32 µs) instead of
  generating (110 µs). The jobs share an `Arc` of the registry, cloned once when the
  world is made. A decoded chunk cannot go stale: a chunk is edited in a terrain only while
  loaded with it, and there is one job a chunk.
- A game's write puts the chunk in a set of *unsaved* chunks. One of these is encoded into
  the `Save`, under the terrain it was loaded with, when it unloads, when a result replaces
  it, and when the world is saved. So `Runner::save` costs about 20 µs a chunk edited since
  the last one.
- Without a request every write is under `TerrainId::WRITTEN`; on opening, those chunks go
  into the world before the first tick. The first `stream` empties the world and the
  unsaved set, and leaves the `Save` alone.
- `World::restore_chunk` of `hive-world` has no more users and is removed; decoded chunks go
  in with `replace_chunk`. The map's dot for edits reads `Loaded` and the `Save`.

**`hive`, Game API** (headless too). `Game::save` and `Game::restore` of ADR 0032;
`pub struct RestoreError(pub String)`.

```rust
impl<G: Game> Runner<G> {
    pub fn open(game: G, rate: TickRate, files: Vec<(String, Vec<u8>)>) -> Result<Self, OpenError>;
    pub fn save(&mut self) -> Vec<SaveFile>;          // changed since the last call; keep them until stored
}
pub enum OpenError { Setup(SetupError), Save(SaveError), Game(RestoreError) }
```

`open`: `Save::open`; `init`; the registry, with a block added after the game's for each
saved name it lacks (in name order, `opaque`, magenta, no texture; past the limit,
`TooManyBlocks`); the parameters still declared, clamped, through the collector;
`restore`, if there was a `world.hive`; the `WRITTEN` chunks. `Runner::new` is `open`
with no files. A game sees an added block's id from `World::block` and `raycast` and may
write it. `hive` re-exports `SaveFile`, `SaveError` and, with `client`, `SaveName`.

**`hive-platform`, `storage.rs`** (feature `storage`).

```rust
pub struct SaveName { /* game, name: checked */ }
impl Storage {
    pub async fn open(name: &SaveName) -> Result<(Self, Vec<(String, Vec<u8>)>), StorageError>;
    pub fn write(&self, files: Vec<(String, Vec<Arc<[u8]>>)>);   // returns at once
    pub fn poll(&self) -> Option<Result<(), StorageError>>;      // one per `write`, in order
    pub fn finish(self) -> Vec<Result<(), StorageError>>;        // native waits; the web cannot
}
pub enum StorageError { InUse, Unavailable(String), Failed(String) }
```

- *Native.* One thread, owned by `Storage`: it writes blocking I/O, not jobs (ADR 0020 wants
  those pure and short). A batch writes each file as `<name>.tmp` and syncs it, then renames
  all, in the order given. 6 MB took 70 ms and 300 bytes 3 ms here. A leftover `.tmp` is
  removed on opening; files not ending in `.hive` are ignored. `std::fs::File::try_lock` on
  `.lock`, held while open, gives `InUse`; the system releases it if the process dies.
- *What failed is kept.* A batch stops at its first failure, and what was not stored waits in
  `Storage`, in order, and goes before the next batch. A file that is in both is written once,
  the newer, in its place in the newer batch, so `world.hive` stays last. One batch is written
  at a time: on the web a transaction starts only after the one before has ended. So a player's
  state never overtakes the regions it was saved with. `write` with no files tries again, and
  `finish` tries once more what is still kept.
- *Errors.* `Unavailable` (the game runs unsaved): no variable names a data directory, the
  save's directory does not exist and cannot be made, or the browser has no IndexedDB, refuses
  it, or has no Web Locks. Once the directory or database is there, whatever fails is
  `Failed`. Web Locks needs a secure page, and so does WebGPU, so nothing is lost by it.
- *Web.* A database `hive/<game>/<save>` with one object store, `files`: name to
  `Uint8Array`. A batch is one read-write transaction, done at `complete`, failed at `abort`.
  The lock is the Web Locks API, waited for 2 s, since a reload may still hold it. `web-sys`
  has it only as unstable, so its one function is declared here by hand. The transaction is
  whole or nothing.

**`hive`, `client/saving.rs`.** `Config` gains `save: Option<SaveName>` (`None` by default).
Native opens the storage with `block_on` before the window. On the web `run` spawns the
opening and the rest of the start and returns `Ok`, as it does now for later failures.
`Unavailable` runs the game unsaved, with the reason on the panel and in the log. `InUse`,
`Failed` and an `OpenError` end in `RunError::Save(String)` (`Setup` stays `RunError::Setup`)
and write nothing.
- `Saving::frame(now, &mut Runner)`, after the ticks, saves once the interval has passed, and
  polls: a failure stays in red until a save succeeds, and makes the next save
  call `write` even with nothing new. It drives a private trait with `write`, `poll` and `finish`, which `Storage`
  implements and the tests fake.
- It saves too when the loop falls asleep or the window becomes hidden, once each time, and
  in `ApplicationHandler::exiting`, which on native waits with `finish`; if that last write
  fails, `run` returns `RunError::Save`.
- `SaveSettings { interval: f32 }`: 1 to 60, default 5. The group `save` and its line show
  only with a save, or in a screenshot that asks: `Screenshot::save_status:
  Option<SaveStatus>`, with `SaveStatus::{Saved(Duration), Failed(String)}`, the line's data. The metric
  `save` is the time of a frame that saved. A terrain of another generator version is one line in the log and on the panel.

**Sandbox.** `saving.rs`: a version byte, the world's kind, the mode, position, yaw, pitch,
the body, the hue as a fraction of a turn (its ticks depend on the tick rate),
`paused`, `interpolate`, the chosen block's name (stone if it is not one of the four) and the shapes' `filled`. `restore` refuses an unknown version, another world, a
cut or too long input, and numbers that are not finite. `--save <name>` and `--no-save` go
with `--world` and `--tick-rate`; without them the save is `terrain` or `shapes`.

**Which values a game may set** (ROADMAP): the interval, from M12. Not the storage's place
or the save's name.

Dependencies: no new crate. `web-sys`: the features `IdbDatabase`, `IdbFactory`,
`IdbObjectStore`, `IdbOpenDbRequest`, `IdbRequest`, `IdbTransaction`, `IdbTransactionMode`,
`AbortSignal`, `DomException`, `Event`, `EventTarget`, `Navigator`, `Window`. These calls
and the declared lock were compiled for `wasm32-unknown-unknown` while planning, not run.

## 1. feat(persistence): add the save format
- Status: done
- Changes: `crates/hive-persistence` (new, with its benchmark), `Cargo.toml`;
  ARCHITECTURE.md, crate map, "Cross-cutting rules" and "Where to start reading".
- Tests: chunks of one block, terrain, random blocks and air come back equal and compact;
  negative regions and the ends of `ChunkPos`; names map to other ids; only changed files
  are listed, `world.hive` last; terrains compare as said. Every prefix of a
  file, and every byte of a small one changed, gives an error and no panic; every subset of
  a save's files opens; each kind of damage listed is refused. The save
  committed in `tests/saves/v1/`, with a region of terrain 0 and one of another, opens with
  the content expected, and is written again byte for byte.
- Decisions:
  - Modules of the crate: `format` (header, records, CRC, primitives), `chunk` (`CHUNK` record,
    `EncodedChunk`), `terrain`, `save` (memory and writing), `load` (reading and checks),
    `error`. CRC-32 is a table of the crate's own: no new dependency, and no file needs more.
  - Root `Cargo.toml` is unchanged (path crates are not listed there, `crates/*` is a member);
    only `Cargo.lock` changes. `.gitattributes` marks `*.hive` binary, so the committed save is
    never converted.
  - `Save::open` reads files in name order, so the error of a bad save does not depend on the
    listing. A `.hive` file with another name, a name twice, or a `world.hive` under a region's
    name is `Damaged` (the name disagrees with the content). Version 0 is `Damaged`.
  - Also `Damaged`, as the plan's list does not say: a region outside the range of `ChunkPos`, a
    run of length 0 or past 32 768, a palette index outside the palette or `NAMES`, a varint
    that does not fit 32 bits. Accepted, being harmless and never written: a region with no
    chunks, a palette naming one block twice, adjacent runs of one block, a longer varint.
  - Setting and parameter values are compared by bits, so `NaN` equals itself (else two equal
    terrain records would "differ"). `-0.0` and `0.0` are therefore two terrains; clamped
    slider values do not give `-0.0`. Non-finite parameters are kept: clamping is `hive`'s.
  - Regions of one terrain id must agree in generator too, since it is kept from the first edit.
  - Two ids with equal records (only a hand-made save) give the lower one. A file holding id
    `u32::MAX` makes `terrain` take the lowest free id instead of overflowing.
  - `block_names` is the union of the regions' `NAMES`, not the block settings of terrain
    records: no chunk is made of those, so `hive` need not add a magenta block for them.
  - `set_state`: the first call always marks `world.hive`, so a game with no bytes and no
    parameters still gets one; later calls only on a difference. `set_chunk` marks a region
    only when the record's bytes differ.
  - Caller errors panic, documented: a chunk block or a `decode` name the registry lacks (as
    `World::restore_chunk` does), an unknown `TerrainId`, repeated or invalid names given to
    `terrain` or `set_state`, and lengths past the format's `u16` and `u32`.
  - `set_chunk` reads `Chunk::blocks` by each `LocalPos` into the file's order, so it does not
    rely on the iterator's order; a uniform chunk or `None` is one run without the array.
  - `decode` fills with the block of the longest run, writes the others and compacts.
  - Tests build bad files with a second writer of the format written from the plan's table
    (`tests/common`), which also checks the crate's bytes against the layout. The committed
    save is checked by writing it from the same calls and, in a unit test that marks every
    file changed, by opening it and writing it again.
  - Benchmark chunks (`hive-worldgen` is the same layer): surface is stone, 3 of dirt and 1 of
    grass under a height of two triangle waves (periods 62 and 46), about 1.9 KB a region of one
    chunk; random is four kinds by xorshift. Development machine: encode 27 us, decode 25 us,
    `save/100_chunks` 2.5 ms, `open/10000_chunks` 46 ms; random 228 and 167 us.

## 2. feat(worldgen): give the generator a version
- Status: done
- Changes: `hive-worldgen` (`lib.rs`, `tests/fingerprint/mod.rs`, `tests/determinism.rs`).
- Tests: the hashes' version is `GENERATOR_VERSION`.
- Decisions:
  - The test's number is `HASHES_VERSION` in `tests/fingerprint/mod.rs`, beside the cases, so a
    diff that changes a hash shows it next to the change. It has `allow(dead_code)`, as `Case`
    has, since the WebAssembly build includes the file and reads hashes only.
  - The message of the failing hash test says to raise both numbers: it is what whoever changes
    the output reads.
  - The version covers the engine's stages, not a game's own `Stage`s, which the engine cannot
    know have changed. A new case or an equal output does not raise it.
  - ARCHITECTURE.md is unchanged: no status, contract or entry point changes.

## 3. feat(hive): keep edits per terrain
- Status: done
- Changes: `hive` (`streaming.rs`, `world.rs`, `Cargo.toml`), `hive-world` (`restore_chunk`
  removed), `scripts/check.sh`; ARCHITECTURE.md, contract 1, "Simulation and presentation"
  and the list of headless dependencies. `--benchmark` before and after in the body.
- Tests: an edit survives its chunk leaving, and a change of definition and back, also when
  made while the old terrain was still in view and when A, B, A are asked before any job is
  done; another terrain starts without edits; the
  record of a definition equals a literal one, names included; a chunk dug to air stays air; the existing
  streaming tests, changed only where they expected edits to be discarded.
- Decisions:
  - `--benchmark` before and after this step: `cargo build --release -p sandbox`, then
    `target/release/sandbox.exe --benchmark`, three runs each, on the development machine
    (Ryzen 7 5700, RTX 3060, Vulkan, 100 Hz display, Windows 10). The 99th percentile before
    (commit abc5498) was 1.15, 1.15 and 1.17 ms; after, 1.17, 1.16 and 1.16 ms (middle values
    1.15 and 1.16 ms, under 1 % apart). Median 0.88 to 0.89 ms in both, no frame over 16.7 ms.
  - Real chunks, measured once in release with throwaway code: the 939 mixed chunks of the
    sandbox's default terrain (x and z in -12..12, y in -1..5) encode in 23 µs on average (24
    at worst round, p99 38 to 47, worst 60) and decode in 15 µs (p99 31 to 32, worst 45), 1425
    bytes a chunk with its region's share. Both averages meet the targets of 40 and 60 µs.
  - `World` owns the `Save` and lends it to `Streaming`'s methods, as it lends the
    `hive_world::World`. `Streaming` holds the `Arc` of the registry, being what submits jobs.
  - `terrain_record` is in `streaming.rs`, the one place that needs it. It takes `TerrainDef`
    apart whole, so a new setting does not compile until it is named. It writes `-0.0` as
    `0.0`: the save compares bits, `WorldGenDef` does not, so a game that gave one and later
    the other would otherwise lose sight of its edits.
  - A write without a request also goes into the unsaved set. Nothing encodes those yet: the
    encoding "when the world is saved" comes with `Runner::save` in step 4, as the method
    would have no caller here.
  - What is stale is now told by the terrain, also in `unload`: after A, B, A a chunk of A
    still loaded is current, and is not generated again. `Loaded::revision` keeps the value it
    arrived with.
  - A write that changes no block still marks its chunk unsaved, as it marked it edited
    before, so such a chunk is saved as an edit.
  - A chunk dug to air comes back as no chunk, not as an emptied one as `restore_chunk` gave:
    `replace_chunk` holds air as no chunk. The test asserts that.
  - `chunks_generated`, and so `worldgen.chunks` and the timing `worldgen`, count decoded
    chunks too: they measure what the jobs that bring chunks in do.
  - The map's dot is `Loaded::edited`, which a decoded chunk has from the start, or an edit
    of the requested terrain in the `Save`; a stale chunk can show the first without the
    second.
  - The tests of `restore_chunk` in `hive-world` went with it. In `streaming.rs` the two tests
    that expected edits to be discarded now expect them to stay with their terrain; the one of
    an emptied chunk and the one of a long flight changed with the storage.
  - `README.md` and a comment of the sandbox's `terrain.rs` said edits are discarded or
    "kept": corrected here, outside the step's list, so no commit describes what it no longer
    does.

## 4. feat(hive): save and open a world
- Status: done
- Changes: `hive` (`game.rs`, `runner.rs`, `simulation.rs`, `setup.rs`, `collector.rs`,
  `lib.rs`); ARCHITECTURE.md, contract 6 and "Simulation and presentation", where the
  registry now freezes after a save's missing blocks are added.
- Tests: a streamed and a written world come back; blocks declared in another order keep
  their names; a block no longer declared is magenta, is saved with its name and comes back
  when declared; parameters clamped or forgotten; a refused `restore` is an error; a second
  `save` with nothing changed gives no file; all of it builds without `client`.
- Decisions:
  - `OpenError` is in `runner.rs`, beside `Runner::open`; `RestoreError` in `game.rs`, beside
    `Game::restore`. `RestoreError` displays the game's words alone, and `OpenError` puts
    "the game could not restore its state" before them.
  - `Runner::open` knows the save had a game state by a file named `world.hive` among those
    given, since `Save::state` is empty both without one and for a game that saves nothing. The
    name is repeated in `hive` as a constant: it is part of the format, and `Save::open` refuses
    a file whose name and content disagree.
  - `Runner::new` does not go through `open` as the Design's wording has it: both share
    `Simulation::declared`, so `new` keeps returning `SetupError` with no error that cannot
    happen to map. The behaviour is the same.
  - `Simulation::open` is crate-private: the Design names only the `Runner`'s.
  - The saved blocks are added by `Setup::add_saved_blocks`, on the builder before it is frozen,
    so `Declared` still holds a finished registry. `hive:air` is skipped by name, and a name the
    game declared is found by the registry refusing it, so a full registry still opens a save
    that needs no new block.
  - Parameters are matched by name in `InputCollector::restore_params`, through `set_param`, so
    clamping and the refusal of NaN are those of a tool. `Runner::save` takes the collector's
    values (`named_values`), which include a change no tick has seen yet.
  - `Streaming::keep_all` panics if an unsaved chunk of a streamed world is not loaded, rather
    than skipping it: `unload` and `store` save it before it goes, so that would be a bug that
    loses an edit.
  - The tests are in `runner/save_tests.rs`, since they need the registry's names (crate
    private) and `runner.rs` is already long. The one game there is told what to write through a
    shared desk, as a test cannot reach the game inside a `Runner` mutably. The limit of blocks
    is tested in `setup.rs`.
  - `SaveName` is not re-exported yet: it is `hive-platform`'s, of step 5.
  - The list of headless dependencies in `lib.rs` lacked `hive-persistence` since step 3; added.

## 5. feat(platform): store saves
- Status: done
- Changes: `hive-platform` (`storage.rs`, `lib.rs`, `Cargo.toml`), `Cargo.toml`;
  ARCHITECTURE.md, crate map and "Where to start reading".
- Tests, in a temporary directory: files come back, also over older ones; a leftover `.tmp`
  is ignored and removed; a second opening is `InUse` and works after the first is dropped; a
  file that cannot be replaced fails its batch, leaves the later files of it alone and is
  stored by the next `write`, before that one's `world.hive`, and by `finish`; each error is of the kind said; names refused. The web part
  is only compiled by the gate; the owner's check covers it.
- Decisions:
  - `hive`'s `client` feature turns on `hive-platform/storage` already (`crates/hive/Cargo.toml`,
    outside the step's list): without a member asking for it, the gate would neither compile the
    web part nor run the tests. Step 6 is its first user.
  - `SaveName::new(game, name)` gives a `SaveNameError` of its own, with the rule in its message:
    none of `StorageError`'s kinds is about a name. `com0` and `lpt0` are refused too, as
    Windows' list of reserved names has them.
  - A kept `world.hive` that the newer batch does not replace goes after that batch. The Design
    puts what is kept before the next batch and also says `world.hive` stays last and never
    overtakes its regions: with a batch of regions only (nothing in the state changed), keeping
    its old place would write the state before the newer regions. So the crate knows that one name.
    The owner confirmed it, after the review.
  - On native a failure while writing the `.tmp` files keeps the whole batch, and one while
    renaming keeps the files from that one on. The directory itself is not synced.
  - Only names ending in `.hive.tmp` are removed on opening, and only after the lock is held;
    other `.tmp` files are not ours. `.hive` is matched with its case. The lock file is `.lock`.
  - Names given to `write` are not checked: they are `hive-persistence`'s, plain and in `.hive`.
  - The extra try is `finish`'s alone: dropping a `Storage` writes the batches already given and
    does not try again, so nothing more is written after a panic. On native it also logs the
    failures nobody polled; on the web those of results already queued at the drop are not logged.
  - `finish` returns the results of the writes not yet polled and then that of the extra try,
    which only exists when something was kept.
  - An empty or relative (without a root) directory variable counts as unset, as the XDG
    specification says for its own. The other Unix systems use the XDG directories.
  - Web: opening the database fails as `Failed` for `VersionError` and `UnknownError`, which say
    it is there, and as `Unavailable` for the rest. The database is at version 1, its store made
    on upgrade.
  - Web: a lock wait ended by its signal is `InUse`. It rejects with the signal's reason, a
    `TimeoutError` for `AbortSignal.timeout`; `AbortError` is taken too, for a browser that does
    not pass the reason on. `lock_error` is tested natively. From the review: matching only
    `AbortError` reported a held save as `Unavailable`.
  - Web: the lock and the database are held by what the `Storage` and the writing task share, so
    both are released after the last transaction. Failures after the `Storage` is gone are logged.
  - The native tests open a directory of their own under the system's temporary one
    (`open_at`), and the data directory is a function of the system and the variables, so all
    three rules are tested on any machine. The public `open`, three lines over them, is not run
    by a test: it would use the real data directory.

## 6. feat(hive): save the open world by itself
- Status: done
- Changes: `hive` (`client.rs`, `client/saving.rs`, `client/app.rs`, `client/panel.rs`,
  `client/debug.rs`, `client/benchmark.rs`, `client/screenshot.rs`, `Cargo.toml`), the sandbox's
  scene `saving`; ARCHITECTURE.md, "Simulation and presentation"; CLAUDE.md, the scenes.
- Tests, with a fake storage: saves at the interval, on sleeping, on hiding and on exiting; a
  failure is shown, tried again and cleared; a changed interval applies at once; no save
  without a name; the panel shows the group and its line only with a save. Look at `saving`
  and `panel`.
- Decisions:
  - "With a save" is a game that names one in `Config::save`, also where storage is
    `Unavailable`: the group shows with the reason in red, which the Design puts on the panel.
    Its slider then changes nothing.
  - The group is not one of the panel's `settings` slice: it is `PanelData::save`, a
    `SavePanel` (settings, status, older generator), drawn after them, so that "only with a
    save" and the line are in one place and tested without a window. `Shown` is no longer
    `Copy`, since it lends the settings.
  - `Screenshot` is no longer `Copy`: `SaveStatus::Failed` holds a `String`.
  - `SaveStatus::Saved` is the time since the result of a successful write was last polled
    (by a frame or on exit), not since the write itself, shown in whole seconds. No frame
    polls while the loop sleeps, so for the save made on falling asleep the count starts at
    the wake. A
    save that finds nothing changed writes nothing and does not move it, so it can be older
    than the interval. Before the first write the line says `not saved yet`.
  - The interval runs from the last save of any kind, also one on sleeping; a game just
    opened waits a whole interval. A value that is not a number is the default, and others are
    held to 1 to 60, so no value set in code can panic `Duration`.
  - A failure is logged when its message changes, not at every retry. After one, each save
    calls `write` even with no files, until a write succeeds.
  - `Saving::exit` takes the results still waiting, saves, and calls `finish`; only the last
    result of `finish` decides, since a later try carries what an earlier one could not store.
    A failure there does not replace an error that had already ended the loop.
  - The metric `save` is recorded only by `Saving::frame`: a save on sleeping, hiding or
    exiting is outside a frame's work.
  - `saving::open` is the storage's opening and `opened` the rest, which the tests drive with
    a fake. Without `Config::save` neither is called and `run` is as it was, also on the web,
    where it still returns `init`'s error; with a save it returns before the save is open.
  - The other generator version is `World::other_generator` (crate only, with
    `Streaming::terrain`; `world.rs` and `streaming.rs` are outside the step's list): that of
    the terrain in view. It is logged when the version in view, compared from frame to frame,
    changes: going straight from one terrain edited with another version to a second edited
    with the same one logs nothing for the second.
  - From the review: the link from `World::other_generator` to the panel's group is tested
    in `saving.rs` with a streaming game over files made with `Save`; `terrain_record` is
    `pub(crate)` for it, so that the test does not repeat the names of the settings.
  - `SaveNameError` is re-exported beside `SaveName`: `SaveName::new` returns it, and a game
    could not name it otherwise.
  - `App::redraw` passed clippy's line limit: the benchmark's part of it is now
    `benchmark_frame`, unchanged in what it does.
  - `crates/hive/Cargo.toml` needed no change: step 5 had turned the feature `storage` on.
  - The scene `saving` shows a full disk's message, as a `StorageError::Failed` reads.

## 7. feat(sandbox): come back to where you were
- Status: done
- Changes: `examples/sandbox` (`saving.rs`, `main.rs`, `editing.rs`, `player.rs`),
  `README.md`. Look at `editing` and `terrain`.
- Tests: that of "Done when"; walking, flying and landing come back, also at another tick rate; the shapes are not
  written over a second time; bad bytes are refused; the arguments, and that `--screenshot`,
  `--benchmark` and `--record` have no save.
- Decisions:
  - `saving.rs` has the bytes (laid out in its `//!` table) and `save_name`; `main.rs` keeps
    the command line. `player.rs` needed no change: `Body`'s fields were already visible.
  - The state is version 1; the world is 0 terrain or 1 shapes, the mode 0 flying, 1 landing
    or 2 walking, a `bool` one byte that is 0 or 1. The body follows a `bool` that says there
    is one. The hue is an `f32` fraction, the block's name has a `u8` length, and `filled` is
    written only for the shapes, so the terrain has no byte without a meaning.
  - `restore` changes nothing unless all the bytes are good. It also refuses an unknown mode
    and a `bool` that is neither 0 nor 1. A pitch past the limit is held to it, since the
    game relies on the limit; a walking state without a body is not refused, G gets out of it.
  - The hue is restored to the nearest tick of the run's turn, with `previous_hue` and
    `previous_position` equal to the current ones, so the first frames do not interpolate
    from a new game's.
  - On the first tick after a restore the terrain is asked for before the player moves
    (`Sandbox::resumed`). The engine counts the whole world as loaded air until the first
    request, so a restored body would otherwise fall 2 cm into the missing ground and be
    lifted out as from inside a block, off the ground for a moment.
  - `editing.rs` gained `chosen` and `choose`, for a module beside it.
  - `--save` refuses a value that starts with `--`, so `--save --no-save` is not a save of that
    name, and `--save` with `--no-save` is refused; a repeated `--save` takes the last, as
    `--world` does. The name is checked alone and then after the world's, so an empty one
    does not pass as `terrain-`, and the whole is held to 64 (56 for the user's in the
    terrain, 57 in the shapes).
  - The window of `--record` is given no save. That of `--benchmark` and the screenshots
    never had a place for one.
  - The test of "Done when" uses two flat terrains (amplitude 0, seeds 7 and 8), so the
    player stands at the same height in both. Bad bytes reach `Runner::open` through a test
    game that saves what it is given, since the files have checksums.
