# Plan: M3 Chunk

Status: Approved
ADRs: 0012, 0013
Implementer model: sonnet
Base: 1e6a500
Goal: `hive-world` with coordinate newtypes, a block registry of named blocks
declared by the game, and a 32³ chunk, drawn as one instanced cube per block.

You see:
The sandbox opens on one chunk of test shapes (a checkerboard floor, a
staircase, a sphere), each block type in its own color, with the chunk's
twelve edges drawn as lines over it, on the turning-hue background of M2.
The panel's `render` section has a `chunk borders` toggle and shows
`render.chunk_uploads`. Agents check it with
`cargo run -p sandbox -- --screenshot chunk` (the start view, borders on in
any profile) and `--screenshot panel` (the same with the panel).

Done when:
- `hive-world` exists, at layer 1, with unit tests for the coordinate
  conversions (negative coordinates and both ends of each range included),
  the registry, the chunk and the world (reads, writes across chunk borders,
  batches, versions).
- A game declares blocks with `Setup::block` and writes them in `tick`
  through `&mut World` (ADR 0013); a `hive` test runs a game that does so and
  reads the blocks back.
- `scripts/check.sh` passes, including the wasm build and the `headless`
  gate, which now also fails if `hive` without `client` has a normal
  dependency other than glam and `hive-world`.
- The reference image `tests/golden/chunk_borders.png`, accepted by the owner.
- `--screenshot chunk` shows the three shapes in their colors, with borders.
- In the sandbox, `render.chunk_uploads` is 1 in the frame after the first
  tick and 0 afterwards, and the `render.scene` mean stays under 1 ms on the
  owner's desktop.
- Manual: the owner flies around the chunk on desktop and in a browser and
  turns the borders off and on from the panel.

Out of scope:
- Meshing and hidden-face culling: M4 (every non-air block is one instance).
- Textures: M5.
- Many chunks, generation: M6. Unloading chunks and freeing their memory: M7.
- Events for single block changes (ADR 0013): editing (M8) or replication
  (phase 4), whichever consumes them first.
- Fast block access: `World::block` is one `BTreeMap` lookup per call. The
  first milestone that reads blocks in a hot loop (the raycast of M8)
  benchmarks it and adds a faster path; palette storage is phase 2.
- Lines drawn by games (the block outline of M8, the boxes of M9): M8.
- Batch reads of blocks by games (ADR 0013): when a game needs them.
- Rendering far from the origin: cube centres and border corners are `f32`
  world coordinates, exact to 2^23 blocks and imprecise beyond (ADR 0010);
  camera-relative rendering comes with the later ADR that 0010 names, once a
  world is that large (M7 at the earliest).
- Line width or thick lines: borders are 1 px (see step 6).
- What a module reload does to blocks whose definition changed: M12.

Defaults taken without asking:
- Chunks are cubic, 32³, and the world is unbounded on every axis within
  `i32` block coordinates (no height limit).
- `BlockId` is a `u16`: 65 535 declared blocks besides `hive:air`.
- Chunk storage is a boxed flat array of `BlockId` (64 KiB), indexed
  `x + 32·z + 1024·y`; it is private to the chunk (contract 1).
- The world keeps its chunks in a `BTreeMap<ChunkPos, Chunk>` and the
  registry its names in a `BTreeMap<String, BlockId>`: fixed order, no
  `HashMap` (ADR 0004, rule 6). A chunk is created by the first write of a
  non-air block into it; reading a missing chunk gives air.
- A block's debug color is linear RGB (`hive::Color` at the API);
  `hive:air`'s is black and never drawn.
- Chunk borders are drawn over everything (no depth test), in one fixed
  color, for every chunk of the scene, empty or not.
- The sandbox fills its chunk on its first tick, in one batch.

## Design

**`hive-world`** (new, layer 1; depends on glam only). Contract 1, first
version.

- `coords.rs`: `CHUNK_SIZE: i32 = 32`. `WorldPos { x, y, z: i32 }` (a block;
  every `i32` is valid). `ChunkPos` (a chunk) has private fields in
  `ChunkPos::MIN..=ChunkPos::MAX` (−2^26 to 2^26−1, the chunks that hold an
  `i32` block), `ChunkPos::new(x, y, z) -> Option<Self>` and accessors, and
  derives `Ord` on (x, y, z), which the docs state. `LocalPos` (a block in
  its chunk; private `u8` fields, `LocalPos::new(x, y, z) -> Option<Self>`
  for `0..32`). `WorldPos::chunk()` and `WorldPos::local()` (an arithmetic
  shift and a mask, so negative positions floor), `ChunkPos::origin() ->
  WorldPos`, `ChunkPos::block(LocalPos) -> WorldPos`: by the ranges above,
  none can overflow. `From` both ways between `WorldPos` and `glam::IVec3`.
- `name.rs`: `is_valid_name` (`namespace:name`, both parts non-empty
  `[a-z0-9_]`), moved here from `hive`'s `setup.rs`, which uses it for
  actions and parameters too: one rule for every name.
- `registry.rs`: `BlockId(u16)` with `BlockId::AIR` (0) and `index()`.
  `BlockProperties { color: [f32; 3] }` (linear RGB; the engine properties of
  ADR 0012, which later milestones extend). `RegistryBuilder::new()` holds
  `hive:air`; `register(name, BlockProperties) -> Result<BlockId,
  RegistryError>` gives ids in order and checks, in this order, `InvalidName`,
  `ReservedNamespace` (`hive:`), `DuplicateName`, `TooManyBlocks`. `build() ->
  BlockRegistry`, which has no way to add blocks (frozen, ADR 0012):
  `name(id)`, `properties(id)` (both `Option`), `id(name) -> Option<BlockId>`,
  `len()`.
- `chunk.rs`: `Chunk`, read-only outside the crate: `get(LocalPos) ->
  BlockId`, `blocks()` (every `(LocalPos, BlockId)`, in index order),
  `version() -> u64`. Its `Debug` prints the version and the number of
  non-air blocks, not the blocks.
- `world.rs`: `World::new(BlockRegistry)`, `registry()`, `block(WorldPos)`,
  `set_block(WorldPos, BlockId)`, `set_blocks(&[(WorldPos, BlockId)])` (both
  `-> Result<(), WorldError>`), `chunk(ChunkPos) -> Option<&Chunk>`,
  `chunks()` (in `ChunkPos` order). `WorldError::UnknownBlock(BlockId)` for
  an id its registry did not give; a batch is checked whole first and then
  writes nothing on error. A batch applies in order (a later entry for the
  same position wins) and keeps the last chunk it touched to skip repeated
  lookups. Versions (ADR 0013): the world has one counter; each call that
  changes at least one block takes its next value and stamps every chunk it
  changed; a call that changes nothing stamps nothing. `Debug` prints the
  chunk count and the registry's length.

**`hive`** (layer 4) now depends on `hive-world` in every build.

- `Setup::block(&BlockDef) -> Result<BlockId, SetupError>`; `BlockDef { name:
  String, color: Color }` with `BlockDef::new(name)` (white). `SetupError`
  gains `ReservedNamespace(String)` and `TooManyBlocks`; `DuplicateName`'s
  message no longer says only actions and parameters. Block names do not
  clash with action and parameter names (ADR 0012); `hive:air` is
  `ReservedNamespace`.
- `hive::World` wraps `hive_world::World` and offers `block`, `set_block`,
  `set_blocks` (ADR 0013). `Simulation` builds it after `init` and owns it;
  `Game::tick(&mut self, input: &TickInput, world: &mut World)`.
  `Simulation::world()` and `Runner::world()` give `&hive::World`;
  presentation inside `hive` reaches the wrapped world through a
  `pub(crate)` accessor. Re-exported: `BlockId`, `WorldPos`, `ChunkPos`,
  `LocalPos`, `CHUNK_SIZE`, `WorldError`.
- `client/chunks.rs`: `ChunkCubes` keeps, per chunk, the version it last
  saw and the chunk's `CubeInstance`s (one per non-air block, centred at the
  block's middle, edge 1, its debug color), rebuilt only when the version
  changed, and drops chunks the world no longer has. `scene_of` takes it;
  the app and `screenshot` both use it.
- `Screenshot` gains `chunk_borders: bool`, which `screenshot` applies to its
  `Offscreen` with the rest of `RenderSettings::default()`, so a picture does
  not depend on the build profile.

**`hive-render`** (layer 3; does not depend on `hive-world`).

- `Scene` gains `chunks: &[SceneChunk]`; `SceneChunk { origin: [i32; 3],
  size: u32, version: u64, cubes: &[CubeInstance] }`. The renderer keeps one
  instance buffer per `origin`, uploads `cubes` only when `version` differs
  from the stored one, and frees the buffers of origins absent from the
  scene; the caller promises that one origin and version always mean the
  same cubes. It records the number of chunks uploaded in a frame as the
  gauge `render.chunk_uploads`. Chunks are drawn with the cube pipeline,
  after `Scene::cubes`.
- The camera uniform is written once per scene, whatever the scene holds
  (today `CubePainter::prepare` skips it when there are no cubes), and one
  bind group serves cubes, chunks and lines.
- `RenderSettings::chunk_borders` (default `cfg!(debug_assertions)`), listed
  as a toggle. When on, the scene pass ends with the twelve edges of each
  scene chunk's box, corners computed in `f32` from `origin` and `size`,
  drawn with a line pipeline (`lines.wgsl`, `LineList`, depth test
  `Always`, no depth write). `Offscreen::apply_settings` takes the settings
  (`vsync` means nothing there).

ARCHITECTURE.md: `hive-world` becomes skeleton; contract 1 and
"Coordinates" describe what exists; the frame's passes gain chunks and
borders; the headless build's dependencies change (glam, ADR 0010, and
`hive-world`, ADR 0013); `hive:stone` becomes `sandbox:stone`. ROADMAP.md's
M3 line too.

Dependencies: none new. `hive-world` uses the workspace's glam (0.34.3, pure
Rust, builds for `wasm32-unknown-unknown`) for the `IVec3` conversions.

## 1. feat(world): add coordinate types and names
- Status: done
- Changes: new `crates/hive-world` (`Cargo.toml`, `lib.rs` with the crate's
  `//!` docs, `coords.rs`, `name.rs`); ARCHITECTURE.md (crate map: skeleton;
  "Coordinates").
- Tests: `chunk` and `local` of positive, negative (−1 is chunk −1, local
  31) and extreme (`i32::MIN`, `i32::MAX`) positions; `chunk.block(local)`
  gives back the position for each; `ChunkPos::new` accepts `MIN` and `MAX`
  and refuses one past either, and `MAX.block(31, 31, 31)` is `i32::MAX`;
  `LocalPos::new` refuses 32 and accepts 0 and 31; `IVec3` round-trips;
  `ChunkPos` sorts by x, then y, then z; the name rule's cases (moved with
  the existing ones from `hive`'s tests in step 4).
- Decisions:
  - `ChunkPos::MIN` and `ChunkPos::MAX` are per-axis `i32` constants
    (`i32::MIN >> 5`, `i32::MAX >> 5`), not `ChunkPos` values: the plan
    writes them as a range, and a per-axis bound is what `new` checks.
  - `LocalPos::new` takes `u8` arguments and `LocalPos`'s accessors return
    `u8`; `WorldPos` and `ChunkPos` use `i32`. `LocalPos` has no `Ord`: the
    field order would differ from the storage index order (`x + 32z + 1024y`)
    and mislead.
  - Derives: all three have `Debug, Clone, Copy, PartialEq, Eq, Hash`;
    `ChunkPos` adds `PartialOrd, Ord` (fields in x, y, z order, as the plan
    says); `WorldPos` adds `Default` (the origin) and a `const fn new`. `Hash`
    is derived so games may key their own tables; the engine's own maps stay
    ordered (ADR 0004).
  - The conversions and constructors are `const fn`, so tests of the limits
    and later constants can use them. `ChunkPos::new` uses a private
    `axis_ok` helper because closures cannot be called in `const fn`.
  - `CHUNK_SHIFT` (5) and `LOCAL_MASK` (31) are private, derived from
    `CHUNK_SIZE`, with a compile-time assert that they agree.
  - `is_valid_name` is `pub` and re-exported; step 4 makes `hive` use it. Its
    tests are new ones in `hive-world` (the valid cases, the malformed list of
    `hive`'s tests plus a non-ASCII letter); `hive`'s own test of the same
    list stays until step 4 switches `setup.rs`, so the rule is not copied
    twice for long.
  - The conversion test of `chunk.block(local)` runs over a grid of 15
    coordinates per axis (3375 positions) chosen at both ends of `i32`, around
    chunk borders and across zero, instead of random values.
  - `lib.rs` docs describe only what exists after this step (coordinates and
    the name rule) and say the registry, chunks and world come in the next
    steps; later steps extend them. ARCHITECTURE.md's crate map says
    `skeleton` now (the plan's step lists it); contract 1's text waits for
    step 3.

## 2. feat(world): add the block registry
- Status: done
- Changes: `hive-world` `registry.rs`; ARCHITECTURE.md and ROADMAP.md
  (`sandbox:stone`).
- Tests: a new registry has `hive:air` as id 0; ids follow declaration
  order; names and properties come back by id and ids by name; each
  `RegistryError`, including `hive:stone` and `hive:air` refused as
  reserved; the 65 535th declared block gets id 65 535 and the 65 536th is
  `TooManyBlocks`.
- Decisions:
  - `BlockId` has a private field and no public constructor: only a registry
    makes ids (so `BlockId::AIR` and the ones `register` returns are the only
    ones). An id of another registry can still be passed in, which is why
    `name` and `properties` return `Option` and the world checks ids
    (`UnknownBlock`, step 3). `BlockId` derives `Debug, Clone, Copy, PartialEq,
    Eq, Hash, PartialOrd, Ord`; `Ord` is the numeric order, which equals the
    declaration order.
  - `BlockProperties` derives `Debug, Clone, Copy, PartialEq` (no `Eq`: `f32`)
    and no `Default`: a default color would be arbitrary; `properties` returns
    `Option<&BlockProperties>`, not a copy, so the struct can grow past `Copy`.
  - `RegistryError` has the plan's four variants, each carrying the offending
    name where there is one (`InvalidName`, `ReservedNamespace`,
    `DuplicateName`), with `Display` and `std::error::Error`, like
    `SetupError`. The reserved check compares the namespace exactly with
    `hive`, so `hivemind:x` and `game:hive` are fine.
  - `register` takes `&str` (the name is copied once into the id-indexed
    `Vec` and once into the by-name `BTreeMap`; 65 536 short strings at most)
    and leaves the builder unchanged on error. The capacity check is
    `len >= 65_536` after the name checks, so a duplicate on a full registry
    still says `DuplicateName`, as the plan's order says.
  - `RegistryBuilder` and `BlockRegistry` derive `Clone` (a test world can
    reuse a registry) and implement `Debug` by hand, printing only `len`: the
    derived one would print up to 65 536 blocks. `RegistryBuilder` also
    implements `Default` (clippy's `new_without_default`).
  - `BlockRegistry::len` has no `is_empty` (it is at least 1 by `hive:air`),
    with a targeted `#[allow(clippy::len_without_is_empty)]` and the reason
    written beside it.
  - `hive:air`'s color is black `[0.0; 3]`, as the plan's defaults say; the
    builder inserts it directly, not through `register`, since `register`
    refuses the `hive` namespace.
  - Tests beyond the plan's list: the order the errors are checked in (invalid
    before reserved before duplicate, and duplicate before full), a failed
    `register` changes nothing, an id from a larger registry is unknown to a
    smaller one, `Debug` is short. The 65 535-block test registers them all in
    a loop (about 65k small allocations, well under a second) rather than
    faking a full registry, so it exercises the real code path.
  - ARCHITECTURE.md: only the `hive:stone` example became `sandbox:stone`;
    contract 1's text and the crate map wait for step 3 (as step 1 recorded).
    ROADMAP.md's M3 line got the same example. ADR 0004's own `hive:stone` is
    left alone: an accepted ADR, and ADR 0012 names only the roadmap and
    ARCHITECTURE.md.

## 3. feat(world): add chunks and the world
- Status: done
- Changes: `hive-world` `chunk.rs`, `world.rs`; ARCHITECTURE.md (contract 1).
- Tests: the world reads air where it has no chunk; writing air there
  creates none; writes on both sides of a chunk border land in two chunks;
  a chunk's `blocks()` visits 32 768 positions in index order; an unknown
  `BlockId` fails and a batch holding one writes nothing; in a batch the
  later entry for a position wins; a call that changes blocks gives each
  chunk it changed a version above every earlier one, and a call that
  changes nothing leaves versions alone; `chunks()` comes in `ChunkPos`
  order; `Debug` of a full chunk is short.
- Decisions:
  - Chunk storage is a `Box<[BlockId]>` of 32 768 ids (made from a `Vec`), not
    a `Box<[BlockId; N]>`: building the array by value would put 64 KiB on the
    stack, which is small on the web. The length is fixed by `Chunk::new`, the
    only constructor, and the type is still private to `chunk.rs`.
  - `LocalPos` gains `pub(crate)` `index()` and `from_index()` in `coords.rs`
    (`x + 32z + 1024y`, built from `CHUNK_SHIFT` and `LOCAL_MASK`): the fields
    are private to that module, and the storage order is one place. Tested for
    all 32 768 indices. `from_index` masks, so it cannot produce an invalid
    position whatever it is given.
  - `Chunk::new`, `set` and `set_version` are `pub(crate)`: only the world
    writes (the plan: read-only outside the crate). A new chunk has version 0;
    the world stamps it in the same call that writes into it, so a chunk the
    world holds never has version 0, which the docs state.
  - `Chunk::blocks` and `World::chunks` return `impl Iterator`, not
    `btree_map::Iter`, so the map type stays private (contract 1). `chunks()`
    yields `(ChunkPos, &Chunk)`: the plan did not name the item.
  - `Chunk`'s `Debug` counts the non-air blocks with a pass over the 32 768
    entries instead of a counter kept up to date: a debug-only cost, and one
    less invariant for `set` to keep.
  - `set_block` is `set_blocks(&[(pos, id)])`: one code path for versions and
    chunk creation.
  - `set_blocks` takes the version `world.version + 1` up front and stores it
    in the counter only if some write changed a block, so a refused call or a
    no-op call leaves the counter alone (tested: the next change is the next
    version). The unknown-id check runs first over the whole slice and reports
    the first offending id; the registry check is `id.index() < registry.len()`.
  - "Keeps the last chunk it touched" is done by runs: the loop takes the
    adjacent edits that share a chunk, does one `BTreeMap` lookup for the run
    and applies it. Same saving as a one-entry cache without holding a
    `&mut Chunk` across `BTreeMap` lookups, which the borrow checker refuses.
    A run with no non-air id uses `get_mut` (no chunk made); one with at least
    one uses `entry`, so a run `[stone, air]` on the same block leaves an
    existing, all-air chunk: the same as applying the edits one by one.
  - A chunk is stamped when any write in its run changed a block, even if a
    later write in the same call put the old block back: a version may be
    conservative (a reader rebuilds once for nothing), never missing. A chunk
    touched by two separate runs of one call gets the same stamp both times.
  - `WorldError` has `UnknownBlock(BlockId)` only, with `Display` and
    `std::error::Error` like `RegistryError`. `World` has no `chunk_count`: not
    named by the plan, and `chunks().count()` does it.
  - Tests beyond the plan's list: extreme blocks (`i32::MIN`, `i32::MAX`) can
    be written; a batch scattered over 20 chunks, which exercises the run
    split; only the chunks a call changed are stamped; the counter does not
    move on a refused batch; `Chunk::set` reports changes. The unknown id in
    tests is one of a larger registry, the only way to get one (ids have no
    public constructor).
  - ARCHITECTURE.md: contract 1's text now says what exists. The crate map row
    already said `skeleton` since step 1; `lib.rs` docs now include chunks and
    the world and their invariants.

## 4. feat(hive): let games declare blocks and edit the world
- Status: done
- Changes: `hive` `setup.rs` (uses `hive_world`'s name rule), new
  `world.rs`, `simulation.rs`, `runner.rs`, `game.rs`, `lib.rs` (docs,
  re-exports, invariants; the headless sentence cites ADR 0013),
  `Cargo.toml`; every `Game` implementation in `hive`'s tests and
  `examples/sandbox` takes the new parameter (the sandbox declares no block
  yet); `scripts/check.sh` (the `headless` gate also checks `hive`'s direct
  normal dependencies without `client`, `cargo tree -e normal --depth 1`:
  glam and `hive-world` only);
  ARCHITECTURE.md (Game API, headless dependencies).
- Tests: `Setup::block` gives ids from 1 in order; a block may share its name
  with an action; `hive:air` is `ReservedNamespace` and a repeated name
  `DuplicateName`; a game that writes blocks in its first tick reads them
  back on the next, and `Runner::world()` sees them; the `headless` gate.
- Decisions:
  - `hive::World` has a private `inner: hive_world::World` and the three
    operations as one-line forwards; `Debug` is derived (the wrapped world's is
    short). `World::new(registry)` is `pub(crate)`: only `Simulation` makes
    one. The `pub(crate) inner()` accessor of the plan has nothing to call it
    until the client draws chunks, so it carries `#[allow(dead_code)]` with
    that reason; step 7 uses it and removes the attribute. A `hive` test reads
    through it.
  - `BlockDef { name: String, color: Color }` lives in `setup.rs` beside
    `ActionDef`. `BlockDef::new` takes `impl Into<String>`, so `&str` and
    `format!` both work, and starts white (the plan's default).
    `Setup::block` takes `&BlockDef` (plain data, ADR 0003) and copies the
    color into `BlockProperties::color` as `[r, g, b]`.
  - `Setup` holds a `hive_world::RegistryBuilder` and `into_parts` returns the
    built `BlockRegistry` as a third element; the registry's four errors map
    one-to-one to `SetupError` variants (`InvalidName`, `ReservedNamespace`,
    `DuplicateName`, `TooManyBlocks`), so the check order is the registry's:
    invalid, reserved, duplicate, full. `Setup::block` documents it.
  - Block names are not checked against action and parameter names, nor the
    other way round (ADR 0012): `is_declared` still looks only at actions and
    parameters, and `DuplicateName`'s doc and message now say blocks have their
    own namespace.
  - `SetupError::TooManyBlocks`'s message says "65535" as a literal: the
    registry's `MAX_BLOCKS` is private to `hive-world`, and the number is the
    plan's (`u16` ids, `hive:air` besides).
  - `is_valid_name` is gone from `setup.rs`; `Setup` uses `hive_world`'s. The
    old list test of malformed names (kept in step 1 until now) is replaced by
    `actions_and_blocks_use_the_one_name_rule`, which checks three malformed
    names against `action` and `block`; the rule's own cases are tested in
    `hive-world`. The `param` name test stays as it was.
  - `Simulation` owns the `World` as a field built in `new` after `init`; `step`
    passes `&mut self.world`. `Simulation::world()` and `Runner::world()`
    return `&hive::World`.
  - Re-exports follow the plan (`BlockId`, `WorldPos`, `ChunkPos`, `LocalPos`,
    `CHUNK_SIZE`, `WorldError`), plus `BlockDef` and `World`, which the plan's
    API implies. `hive-world`'s `Chunk`, registry and `BlockProperties` are not
    re-exported: not Game API (ADR 0013).
  - `hive` depends on `hive-world` by path, non-optional, so the headless
    build has it. The `headless` gate reads `cargo tree -p hive
    --no-default-features -e normal --depth 1 --prefix none`, skips its first
    line (`hive` itself) and fails on any name other than `glam` and
    `hive-world`, listing the extra ones. It runs after the winit/wgpu check,
    which still covers the whole tree. The pipeline was run by hand: it passes
    now and prints a name that is not one of the two.
  - Tests: the new `hive` tests are the ones the plan names, in `setup.rs`
    (ids from 1 with colors read back from the registry, sharing names with
    actions and parameters in both directions, `hive:air` and `hive:stone`
    reserved, duplicate, a failed declaration takes no id, the 65 536th block
    `TooManyBlocks`), `world.rs` (reads, a batch in order, an unknown id writes
    nothing) and `runner.rs` (a game writes in tick 0, reads back in tick 1,
    and `Runner::world()` sees the blocks). Every `Game` in `hive`'s tests and
    the sandbox takes `_world: &mut World` and ignores it.

## 5. feat(render): keep chunks' cubes on the GPU
- Status: done
- Changes: `hive-render` `scene.rs` (`SceneChunk`), `cube.rs` (camera
  written for every scene, per-chunk buffers), `frame.rs`, `renderer.rs`,
  `offscreen.rs`, `metrics.rs` (`render.chunk_uploads`), `lib.rs`;
  ARCHITECTURE.md (the frame's passes). `hive`'s `scene_of` passes no
  chunks yet.
- Tests: the decision of what to upload and free is a pure function, tested
  without a GPU (new origin: upload; same version: nothing; new version:
  upload; absent origin: free); a GPU test draws a scene of one chunk and no
  `Scene::cubes` and finds the chunk's color where `view_projection` puts
  it; `a_scene_records_its_time_with_or_without_cubes` still passes.
- Decisions:
  - The chunk buffers live in `CubePainter` (`cube.rs`), next to the loose
    cubes' buffer and the pipeline they share, as a
    `BTreeMap<[i32; 3], ChunkBuffer>` (fixed draw order, ADR 0004). A
    `ChunkBuffer` is the stored version, a `GrowBuffer` (made on the first
    non-empty upload, so an empty chunk has none) and the instance count.
    `GrowBuffer` is reused so a chunk that grows reallocates to a power of two,
    as the loose buffer does. A chunk that shrinks keeps its buffer.
  - The pure decision is `plan_chunks(scene, stored, version) -> ChunkPlan
    { upload: Vec<usize>, free: Vec<[i32; 3]> }`: generic over the stored value
    with a version accessor, so the tests use a `BTreeMap<[i32; 3], u64>` and no
    GPU. Versions are compared for equality, not order (a lower version is
    uploaded too): the renderer cannot know what the caller's counter means.
    To find what to free it sorts a copy of the scene's origins and binary
    searches it for each stored one: one allocation a frame. (A first version
    skipped the set when as many scene origins were stored as there were
    stored chunks; the review showed a repeated origin breaks that count, so
    `[A, A]` over stored `{A, B}` left B drawn. Correct for any scene was
    preferred to saving one allocation.) Distinct origins are still the
    caller's promise (documented on `Scene::chunks`); a repeated one shares one
    buffer, is drawn once, and does not keep another chunk alive.
  - `CubePainter::prepare` writes the camera first and always (the plan), then
    the loose cubes only when there are some, then frees, then uploads;
    it returns the number of chunks uploaded as a `u32`. `encode_frame` sets
    the gauge `RENDER_CHUNK_UPLOADS` (`render.chunk_uploads`, in `metrics.rs`,
    exported) every frame, 0 included, since a gauge keeps only the frames that
    set it and the panel must show the 0. An empty chunk counts as an upload
    (it stored a version), though it writes no bytes.
  - The camera bind group stays in `CubePainter`: step 6's line pipeline will
    reuse it, and moving it now would be an unused indirection. `paint` binds
    the pipeline and the group once, on the first draw, and draws the loose
    cubes, then the chunks in origin order.
  - `SceneChunk` is `Clone, Copy, Debug` with the plan's four fields;
    `Scene::chunks` is `&'a [SceneChunk<'a>]`. `size` is unused until step 6
    draws the borders, and its doc says only that the cubes do not depend on
    it. Every `Scene` literal got `chunks: &[]`, `hive`'s `scene_of` included
    (the plan: it passes no chunks yet).
  - `renderer.rs` and `offscreen.rs` change only in the docs of `render`
    (cubes and chunks): they pass the scene through `encode_frame`, which does
    the work, so the two targets still cannot differ.
  - Tests: pure tests (the plan's cases and more) (new origin, same version, version
    changed up and down, absent origin, an empty scene, a swapped origin, and
    a repeated origin that must not keep another chunk stored); GPU
    tests find the pixel of a chunk's cube at the point `view_projection` gives
    for its centre (off the axis, so it is not the middle by luck), in a scene
    with no `Scene::cubes`, which also proves the camera is written then;
    a changed cube list under the same version is not seen (proof that nothing
    was uploaded) while the gauge says 0, and a new version is; a chunk left
    out of a scene is freed (the map is empty and the pixels are the clear
    color) and uploaded again when it returns; an empty chunk counts and draws
    nothing; a chunk that grows past its buffer draws all its cubes; a chunk
    and a loose cube share the depth buffer. The gauge is read through a
    `Metrics` the test closes, as the sandbox does.
  - ARCHITECTURE.md: only "The frame's passes" changed. The `hive-render` crate
    docs (`lib.rs`) state the chunk contract and add the gauge.

## 6. feat(render): draw chunk borders
- Status: done
- Changes: `hive-render` new `lines.wgsl` and its pipeline, `settings.rs`
  (`chunk_borders`), `shaders.rs` (`SHADER_FILES` and reload for `lines`),
  `offscreen.rs` (`apply_settings`); ARCHITECTURE.md.
- Tests: the settings list two toggles, `vsync` and `chunk borders`, with
  their defaults; the twelve edges of a box come out as 24 vertices on its
  corners (pure function); naga validates `lines.wgsl`; a GPU test finds the
  border color within 1 px of the projected midpoint of each visible edge,
  and none with borders off; the GPU test `chunk_borders` draws one small
  chunk of a few cubes with borders on at 320×180 against
  `tests/golden/chunk_borders.png`, which the owner accepts.
- Risk: how 1 px lines are rasterized can differ between adapters by a
  pixel, and the golden comparison (`hive-render`'s `test_support.rs`:
  `GOLDEN_DIFFERING_DIVISOR` 200, `GOLDEN_CHANNEL_TOLERANCE` 3) allows 0.5%
  of the pixels to differ, 288 at 320×180.
  The golden's view is from a corner, so no edge runs along a pixel row or
  column, and the box spans about a third of the picture, keeping the lines
  well under that count. If another adapter still disagrees, the edge-color
  test above remains the check, and the golden is replaced by the owner.
- Decisions:
  - The line painter is `LinePainter` in a new `lines.rs` (next to `lines.wgsl`),
    like `CubePainter`: pipeline, vertex buffer, `enabled` flag, one constructor
    for both targets. `CubePainter` now keeps its camera bind group layout and
    exposes it and the group (`camera_layout()`, `camera_group()`), so the line
    pipeline is made with the same layout and `paint` takes the group as an
    argument: one uniform and one bind group for cubes, chunks and lines, as the
    plan says.
  - The twelve edges come from the pure `box_edges(origin, size) ->
    [[f32; 3]; 24]`, grouped by axis (four along x, then y, then z), each edge
    from its minimum corner. Corners are `origin as f32` and that plus
    `size as f32` (the plan's "computed in f32"), so they are exact to 2^24 and
    rounded beyond (ADR 0010 and the plan's out-of-scope line); a test pins the
    exactness at 2^24.
  - The borders' vertices are uploaded every frame they are on (24 vertices of
    12 bytes, 288 bytes a chunk), into a `GrowBuffer` that starts at 16 boxes and
    grows to powers of two, from a scratch `Vec` kept between frames. Finding out
    which chunks changed would cost more than the write at the scale of M3; M6
    (many chunks) may cache them. Nothing is uploaded when the borders are off or
    the scene has no chunks.
  - The camera and cube/chunk uploads are unchanged; `LinePainter::prepare` runs
    right after `CubePainter::prepare`, and `paint` draws last in the scene
    pass. The line pipeline has depth format `Depth32Float` because the pass has
    the depth attachment, `Always` compare and no depth write; the color is a
    constant `BORDER_COLOR` in `lines.wgsl` (linear (1.0, 0.85, 0.1), a warm
    yellow no sandbox block uses), so hot reload can tune it, and the tests
    mirror it as a copy, as they do the sun of `cube.wgsl`.
  - The painters of a frame travel in a new `frame::Painters` struct (cubes,
    lines, ui) instead of three arguments: `encode_frame` would have 8, over
    clippy's limit of 7, and the struct is the one place a next painter goes.
  - `apply_settings` sets `LinePainter::set_enabled` on both targets; the
    painter starts with `RenderSettings::default().chunk_borders` (on in a debug
    build, the plan's default) in both. `Offscreen::apply_settings` ignores
    `vsync` (documented). `reload` takes the line painter and knows `lines`.
  - The tests' own `offscreen()` (via `test_support::try_offscreen`) turns the
    borders off after creating the target: step 5's chunk tests use chunks of 32
    blocks and assert pixels that a debug build's default borders would cross, so
    a picture would depend on the profile (`cargo test` and `--release`).
    The tests of the borders turn them on.
  - `test_support` gained `looking_at(position, target)` (the camera helper that
    only `lit_cube` had, with a target; `lit_cube` uses it) and `pixel_of(camera,
    size, point)` (the pixel where a camera shows a point; the cube tests keep
    their own copy for their fixed size).
  - Tests: `box_edges` is checked as integers (clippy's `float_cmp` forbids
    comparing the floats and the values are whole): 24 vertices, all corners,
    three edges a corner, each edge on one axis of the full size, none twice, the
    unit box, and exactness at 2^24. The GPU tests, at 64x64 with the near face
    inside the picture so that all twelve edges are visible (there is no depth
    test): every edge's 3D midpoint, projected with `pixel_of`, has a pixel of the
    border color within 1 px (a 3x3 window, +-2 a channel), and the picture's
    corner is untouched; off draws nothing and on again returns (through
    `apply_settings`); a scene without chunks draws nothing; a cube that hides
    an edge does not hide the border and keeps its own color elsewhere; 17 chunks
    (one past the first buffer) of one block, 2 m apart on a 256x64 target so
    that the first and the last edge are each their own box's; reloading a red
    `lines` source changes the color. In `shaders.rs`: a `lines` source with a
    type error and one with no `vs_main` are refused and the shipped one then
    loads; the list-of-files test covers `lines`. The shader validation walks
    every `.wgsl`, so naga checks `lines.wgsl` with no new test.
  - The golden `chunk_borders` (`lines.rs`): a chunk of 8 blocks at the origin
    with a checkerboard floor (64 cubes), a red column of 3, a blue one of 2 and
    two green blocks, seen from (14, 11, 16) looking at (4, 4, 4), 320x180, over
    the sRGB clear (0.1, 0.1, 0.12), borders on. The box spans about a fifth of
    the picture's width and over half its height (the plan said about a third). No edge is exactly along a pixel row or column, but the near
    vertical edge stays in one column for about 50 px and two shallow top edges
    in one row for about 15, so two adapters may differ by a pixel along them: a
    few dozen pixels, under the 288 allowed. The plan said "a few cubes"; a
    floor and towers read as a chunk's blocks, and 74 cubes stay far under the
    50 KB limit (the file is about 3 KB). The owner accepted it as it is (the
    view kept, the wording softened after review); before that the test failed
    with "there is no reference image" and wrote `chunk_borders.new.png`.
  - Docs: `lib.rs` (the pass list, `chunk_borders`, `Offscreen::apply_settings`,
    what it does not draw) and the docs of `Renderer::apply_settings`,
    `Offscreen::apply_settings`, `render` and `reload_shader`;
    ARCHITECTURE.md (the frame's passes, the shader names). The ARCHITECTURE.md
    line on the debug panel needs no change: the panel lists whatever
    `RenderSettings::visit` shows.

## 7. feat(hive): draw the world's chunks
- Status: done
- Changes: `hive` new `client/chunks.rs`, `client/scene.rs`, `client/app.rs`,
  `client/screenshot.rs` (`Screenshot::chunk_borders`, settings applied);
  `examples/sandbox/src/main.rs` (`Scene::spec` sets `chunk_borders: false`,
  so the struct literal still builds; the `cube` scene has no chunks);
  ARCHITECTURE.md ("Screenshots").
- Tests: a chunk becomes one instance per non-air block, centred at
  `x + 0.5`, with its block's color; an unchanged version rebuilds nothing; a
  changed one rebuilds; fed a different world without that chunk (the world
  cannot drop chunks before M7), `ChunkCubes` drops it; a screenshot of
  a test game that places one block shows the block's color where it should
  be, with borders on and off as asked.
- Decisions:
  - `ChunkCubes` is `pub(super)` in `client/chunks.rs`, a `BTreeMap<ChunkPos,
    Entry { version, cubes: Vec<CubeInstance> }>` (fixed order, ADR 0004).
    `update(&mut self, &hive_world::World) -> usize` returns how many chunks it
    rebuilt (the tests' way to see that nothing was rebuilt; the app ignores it);
    `scene_chunks(&self) -> Vec<SceneChunk<'_>>` is the renderer's view, in
    `ChunkPos` order. A rebuild reuses the entry's `Vec` allocation.
  - `scene_chunks` allocates a small `Vec` a frame: `Scene::chunks` borrows
    the cubes, so a `Vec<SceneChunk>` cannot be kept between frames without
    unsafe lifetime tricks. One chunk now; M6 may cache it differently if the
    allocation shows in the timings.
  - `scene_of` takes the chunks as a third argument (`&'a [SceneChunk<'a>]`)
    and does not know `ChunkCubes`; the app and `screenshot` each build the
    slice from their own cache.
  - Dropping chunks is one `world.chunk(pos)` lookup per cached entry each
    frame (`retain`), also when nothing changed: a count check would need an
    O(n) walk of the world anyway. Fine for one chunk; M7 (unloading) may want
    better once there are many.
  - The cache is right for one world at a time: versions are compared for
    equality and a different world may reuse one (documented on `update`). The
    test that feeds a second world to drop a chunk relies on the dropped chunk
    simply being absent.
  - `update` runs every frame in the window, right before `scene_of`, outside
    the `render` stopwatch (as `scene_of` already was), so a rebuild after a
    tick is not in the `render` timing; the panel's `render.scene` is the
    renderer's. The sim is the only writer, so the world is as the last tick
    left it.
  - A block id the registry does not know gets magenta instead of a panic
    (`UNKNOWN_BLOCK_COLOR`): unreachable, as chunks hold only ids their
    registry gave, and a bug should show in the picture rather than take the
    window down.
  - `Screenshot::chunk_borders` sets `RenderSettings::chunk_borders` on top of
    `RenderSettings::default()`, applied to the `Offscreen` before any render
    with `apply_settings` (the plan), and the same struct goes to the panel, so
    a screenshot's panel shows the toggle at the spec's value. The sandbox's
    `Scene::spec` sets `false` for now (no chunks in its scenes yet; step 8
    sets `true` for `chunk`).
  - `World::inner()`'s `#[allow(dead_code)]` (step 4) became
    `#[cfg_attr(not(feature = "client"), allow(dead_code))]`: the headless build
    still has no caller, and `-D warnings` would fail it, so the reason is now
    exact instead of removed.
  - Tests: in `chunks.rs`, instances of three blocks in storage order with
    centres at `+ 0.5` and the registry's colors; a chunk at negative
    coordinates (origin -32, block -1 centres at -0.5); no rebuild for an
    unchanged version (count 0 and the same buffer address), a rebuild of only
    the changed chunk, a block turned to air, and a write that changes nothing
    (the world does not stamp); a chunk absent from a second world dropped;
    `ChunkPos` order; an empty world. In `screenshot.rs`, a game that declares a
    red block and places it at (16, 16, 16) is seen at 128x128 from (16.5,
    16.5, 40): the middle pixel is red (no green or blue) with borders on and
    off, a pixel above the box is the clear color, borders off have no pixel of
    the border color, borders on have over 100, and the two pictures differ; a
    world with no chunks draws no border even when asked. The existing
    `scene_of` tests pass no chunks. Floats are compared through `to_bits`
    where not inside a derived `PartialEq` (clippy's `float_cmp`).
  - Docs: `client.rs` (the chunk cache), `Screenshot`'s docs, and ARCHITECTURE.md
    ("The frame's passes" says who feeds the chunks, "Screenshots" the chunks and
    `chunk_borders`).

## 8. feat(sandbox): show a chunk of test shapes
- Status: done
- Changes: `examples/sandbox/src/main.rs`; CLAUDE.md and README.md (the
  scenes and the sandbox's description).
  - Blocks: `sandbox:stone` and `sandbox:dirt` (floor), `sandbox:brick`
    (stairs), `sandbox:grass` (sphere), colors clearly apart.
  - On its first tick, one batch fills chunk (0, 0, 0), in integer math,
    every range half-open: floor at y = 0 over x, z in 0..32, stone where
    x + z is even and dirt elsewhere; stairs of 8 steps, step i (0..8)
    filling x in 2 + 2i..4 + 2i, z in 2..8, y in 1..i + 2; a sphere of
    radius 8 centred on the block corner (20, 12, 20): the blocks with
    (2x + 1 − 40)² + (2y + 1 − 24)² + (2z + 1 − 40)² ≤ 16², which span x and
    z in 12..28 and y in 4..20, clear of the floor and the stairs.
  - The lone cube goes. The start view looks at (16, 10, 16) from about
    (−14, 34, 54), so the whole chunk is in view with the background in the
    picture's corners; `DEFAULT_SPEED` becomes 10 m/s (about 3 s across
    the chunk), range unchanged.
  - Scene `cube` becomes `chunk`, with `chunk_borders: true`; `panel` keeps
    its relation to it.
- Tests: the declared blocks and their ids; after one tick, (0, 0, 0) is
  stone and (1, 0, 0) dirt, (16, 8, 2) brick and (16, 9, 2) air, (20, 12, 20)
  and (20, 19, 20) grass and (20, 20, 20) and (20, 3, 20) air;
  `chunk` is a scene name and `cube` no longer is. Updated:
  `the_cube_scene_has_a_cube_on_an_orange_background` becomes the chunk
  scene's (orange corners, the sphere's color at the sphere's place in the
  picture); `the_panel_scene_differs_from_cube` compares with `chunk`;
  `the_start_view_looks_at_the_cube` becomes the chunk's centre; the
  `SCENE_TICKS` comment is checked for what it says of the picture.
- Decisions:
  - The game keeps the four ids in a `Blocks` struct (`Option<Blocks>` in
    `Sandbox`, as `Actions` and `Params`) and a `filled: bool`; the first tick
    with `blocks` set writes the shapes and sets it. The fill is a pure function,
    `shapes(Blocks) -> Vec<(WorldPos, BlockId)>`, so a test can check it without
    a tick. The `set_blocks` result goes to a `debug_assert!`: the ids are
    `init`'s own, so the only error a batch has cannot happen, and `tick` has no
    way to return one.
  - The sphere's test is written with everything doubled (`SPHERE_CENTRE_X2`,
    `SPHERE_RADIUS_X2`), as the plan has it, so a block's middle `2x + 1`, the
    centre and the radius are integers. The fill loops cover the sphere's
    bounding box only (x and z in 12..28, y in 4..20).
  - Colors, in sRGB through `Color::from_srgb` (the plan says only "clearly
    apart"), chosen by eye and then looked at: stone (0.55, 0.55, 0.58), dirt
    (0.40, 0.26, 0.15), brick (0.70, 0.18, 0.18), grass (0.25, 0.65, 0.20). None
    is close to the orange the screenshots have behind them.
  - The start view is two constants, `START_TARGET` (16, 10, 16) and
    `START_POSITION` (-14, 34, 54), from which `Sandbox::new` derives yaw and
    pitch as it did from the origin. In the 1280x720 picture the chunk fills
    about 40% of the width and the background shows in all four corners; the
    plan's position kept as written, not moved closer.
  - `DEFAULT_SPEED` is 10; the parameter's range (1 to 50) and the sensitivity
    are as before, and its test now expects 10.
  - Both scenes, `chunk` and `panel`, set `chunk_borders: true` in `Scene::spec`
    (the panel "keeps its relation": the same picture plus the panel, whose
    `chunk borders` checkbox then shows checked).
  - `present` pushes no cubes any more; the chunk is the engine's.
    `frame.cubes` is empty, which the start-view test asserts.
  - Tests: `the_chunk_scene_...` takes its sphere pixel from a small
    `pixel_of` projection in the test (the camera's pinhole model) instead of a
    hard-coded pixel, so a change of the start view does not silently move the
    probe off the sphere; it asks only for green over red and blue by 40 or
    more, which the lighting does not change. The corners are checked at all
    four, not two. `the_first_tick_fills_the_chunk_with_the_shapes` checks more
    positions than the plan names (both ends of the floor, the stairs' first and
    last steps and their sides, the sphere's top, bottom and one side, and a corner of
    its bounding box), and `the_shapes_stay_in_the_chunk_and_do_not_overlap` checks
    that no position is written twice and the block counts (512 + 512, 432
    brick, 2000..2300 grass, around the volume 4/3 pi 8^3 = 2145).
  - `SCENE_TICKS`'s comment already said only what it should about the picture
    (the hue of tick 25 of 300, an orange; the camera at the start view); it now
    adds that the first tick fills the chunk.
  - Docs: the sandbox's `//!`, `CLAUDE.md` (the scene names), `README.md` (what
    the sandbox shows, the `chunk borders` toggle), and ARCHITECTURE.md's entry
    point line for the sandbox. README's opening line ("a window that clears to
    a color") is older than this step and left alone.
  - Seen: `--screenshot chunk` shows the checkerboard of grey and brown, a red
    staircase rising toward the back, a green sphere beside it, the twelve edges
    in yellow, on the orange background; `--screenshot panel` is the same with
    the panel, whose `render.chunk_uploads` gauge reads last 0, max 1 and whose
    `render` settings list the `chunk borders` checkbox, checked.
