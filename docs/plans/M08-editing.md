# Plan: M8 Editing

Status: Approved
ADRs: 0022, 0023 (build on 0003, 0004, 0009, 0010, 0013, 0014, 0020, 0021)
Implementer model: sonnet
Base: ac291d77b2ccf3593408740fc4b169968168feb9
Goal: the player breaks and places blocks with a raycast from `hive-physics`,
and the chunk is remeshed within one frame.

You see:
The sandbox has a crosshair, and the block under it, up to 8 m away, has a
black outline. The left button breaks it and the right one places a block
against it; holding repeats 5 times a second. Keys 1 to 4 choose stone, dirt,
brick or grass, the middle button copies the targeted block, and a small cube
in the lower right shows the choice. Edits show at once, in both worlds, and
are still there after flying away and back. Agents check with the new scene
`--screenshot editing`: the shapes from close by, with blocks broken and
placed, the outline, the crosshair and the cube.

Done when:
- After an edit in a streamed world, one update of the client's chunk cache
  gives every chunk the edit touched the mesh a fresh mesher makes, with no
  meshing job allowed to run (test).
- One block puts at most 4 chunks out of date, and 1 when it is not on a border
  (test); `mesh/culling/*` stays within 10% of `Base:` and each case at most
  1.1 ms (`cargo bench -p hive-mesh`).
- The raycast agrees with a brute-force search over random worlds and rays
  (test), and a miss with a reach of 8 takes under 5 µs
  (`cargo bench -p hive-physics`).
- `--benchmark`, in release on the development machine, reports no frame over
  16.7 ms in at least two of three runs, and at most one in the third.
- The five existing reference images pass unchanged; the new `block_target.png`
  is accepted by the owner. `scripts/check.sh` passes.
- Manual: the owner edits terrain on desktop and in a browser, on chunk borders
  too (borders on), and sees no flash of a hole. In release on the development
  machine, while holding a button on terrain, the panel's maximum of
  `mesh.edits` stays under 2 ms (ADR 0023 expects up to 1.1) and no bar of the
  frame graph is red. Flies away and back: the edits are there.

Out of scope:
- Saving edits: M11. Moving the slider of the terrain still discards them (ADR
  0021).
- Collision, and blocks that rays pass through: M9 or later. Sounds: M10.
- Outlining anything but the middle of the picture, and batches of rays: when a
  game needs them (ADR 0022).
- Events for single blocks: replication, phase 4 (ADR 0023).
- Chunks above and below the terrain's layers, and `i64` blocks: M8b. Blocks can
  be placed there already; they are kept like any edit.
- Positions far from the origin, where `f32` makes the small cube shake (a few
  km) and loses the outline's 2 mm margin (about 16 km): the ADR that ADR 0010
  names.

Defaults taken without asking:
- Reach 8 m; repeat every fifth of a second; black outline, white crosshair with
  a dark edge. Lines are 1 px, as wgpu has no other width.
- A block is not placed in the cell the camera is in. With the camera inside a
  block, that block is the target, and nothing can be placed.
- While a flight plays, there is no editing, outline, crosshair or cube.
- The cube shows the block's flat color: loose cubes have no textures. It is
  aligned to the world, so it seems to turn as the view does.
- Stone is chosen at the start.
- As with the keys today, the right and middle buttons reach the game while the
  mouse is not captured, and act on the middle of the picture.

## Design

**`hive-world`** (layer 1). `Face` moves here from `hive-mesh`, which re-exports
it; its `axis` and `is_positive` become public, and the corner table stays in
`hive-mesh`. `Chunk::border_version(Face) -> u64`: see ADR 0023. It is 0 while
the layer was only ever air, which reads as a missing neighbour does, rightly:
the mesh is the same. `World::set_blocks` stamps the borders of the blocks it
changed; `replace_chunk` and `restore_chunk` stamp all six.

**`hive-physics`** (layer 2, new; depends on `glam` and `hive-world`).

```rust
pub struct Ray { pub origin: Vec3, pub direction: Vec3, pub reach: f32 }
pub struct RayHit {
    pub block: WorldPos,
    /// The block crossed just before; `None` if the ray starts inside `block`.
    pub before: Option<WorldPos>,
    pub distance: f32, // blocks along the ray, 0 if it starts inside
}
pub fn raycast(world: &World, loaded: impl Fn(ChunkPos) -> bool, ray: &Ray)
    -> Option<RayHit>;
```

- `direction` need not be a unit vector. `None` for a zero or non-finite
  direction, a non-finite origin or one outside `i32` blocks, and a NaN or
  negative reach. A hit at exactly `reach` counts. Reach is capped at 1024, so a
  mistake cannot stall a tick.
- It steps from block to block (Amanatides and Woo) in `f64`, using only
  `+ - * /`, `floor` and `sqrt`, so native and web agree. On a tie it steps x,
  then y, then z. It ends at the edge of the world.
- It asks `loaded` and looks the chunk up only when the ray enters a new chunk.

**`hive`, simulation** (every build). `World::raycast(&self, &Ray) ->
Option<RayHit>` passes the stream's own `is_loaded`; `Ray` and `RayHit` are
re-exported. The client asks `World::arrived(ChunkPos) -> Option<u64>`
(`pub(crate)`): the world's version once streaming had stored that chunk, kept
edits included; `None` if it is not loaded. `streaming.rs` answers from one
number per `Column` until M8b.

**`hive`, client, meshing** (`chunks.rs`, `chunks/streamed.rs`).
`seen_versions` takes each neighbour's `border_version` of the face that
touches the chunk. `pass` gains a part between listing and submitting: of the
pending chunks, some are meshed at once, nearest first, at most
`EDIT_MESHES_PER_FRAME` = 8, and leave `pending`: a chunk with an entry, if some
version differs from the entry's and is above `arrived` of the chunk it comes
from; a chunk without one, only if its own version is above its own `arrived`.
The others are submitted as today, and can be meshed this way in a later frame
if still listed. A job in flight for one of them does not hold it back: its late
result is one that `accept` already drops. They do not count towards the upload
budget. A chunk whose neighbour columns are not loaded waits, as today.
`mesh.chunks` counts them; the new timing `mesh.edits` (`panel.rs`) is their
time, recorded only in a frame that had any; `mesh` stays the jobs' time. Worlds
that do not stream are already meshed in the frame.

**`hive-render`** (layer 3). `Scene` gains `boxes: &[SceneBox]`
(`SceneBox { min, max, color }`, three `[f32; 3]`) and
`crosshair: Option<[f32; 3]>`.
- Boxes: twelve 1 px lines each, a second pipeline in `lines.rs` and
  `lines.wgsl` with a color per vertex, uploaded every frame. They test depth
  (`GreaterEqual`) without writing it, and are drawn after the x-ray edges and
  before the chunk borders. WebGPU allows no depth bias on lines, so the caller
  makes the box larger than the block. A reload of `lines` swaps both pipelines
  or none.
- Crosshair: a painter of its own (`crosshair.rs`, `crosshair.wgsl`, in
  `SHADER_FILES`), last in the scene pass, so the panel covers it. A pure
  function gives its rectangles in whole pixels from the target's size. For a
  height `h`, thickness `t = max(1, round(h / 540))` and length
  `max(5 t, round(h / 54))` (2 and 20 px at 1080p), each made 1 px larger where
  its parity differs from that of the target's side it is centred on; a 1 px
  dark edge goes around.

**`hive`, client, target** (`client/target.rs`, used by the window and by
`screenshot`). `Frame` gains `target: Option<Target>`
(`Target { reach: f32, color: Color }`) and `crosshair: Option<Color>`, both
`None` by default. The ray goes from `Camera::position` along
`Camera::forward()`; the box is the block grown by 0.002 on every side.

**`sandbox`.** `editing.rs`: the buttons, the repeat, the chosen block. It runs
in `tick` after the camera moves. Each action happens on the tick that has it
`pressed`, then every `tick_hz / 5` ticks (at least 1) while `down`; breaking
goes before placing, each with a raycast of its own. The cube is a loose
`Cube` 0.12 m ahead of the camera, 0.02 m wide, 1.0 half-heights of the view to
the right and 0.75 down: past the near plane (0.05 m), close enough to rarely
sink into a wall, and inside any picture at least 1.25 times as wide as high.
The scene `editing` has a fixed list of a view and a button each, one a tick,
applied through the same functions as the buttons; the last view is the
picture's.

Dependencies: no new external crate. `hive-physics` uses `glam` and, for its
benchmark, `criterion` (ADR 0015), both in the workspace. HIVE crates name each
other by `path`, so the root `Cargo.toml` does not change.

## 1. feat(world): give each border of a chunk its own version
- Status: done
- Changes: `hive-world` (`face.rs`, `chunk.rs`, `world.rs`); `hive-mesh`
  (re-export); `hive` (`seen_versions`); ARCHITECTURE.md (contract 1, when a
  chunk is remeshed).
- Tests: a block in the middle, on a face, an edge and a corner stamps 0, 1, 2
  and 3 borders; replacing and restoring stamp six; writing the same block
  stamps none; an edit rebuilds 1 to 4 chunks and every cached mesh equals a
  fresh one, a neighbour that appears and disappears included.
- Decisions:
  - `Face::opposite` is new and public: `seen_versions` needs the neighbour's
    face that touches the chunk, and `index ^ 1` belongs beside the order it
    relies on.
  - `Face`'s methods are `#[inline]`: the mesher now calls them across crates,
    once per face of every block. `cargo bench -p hive-mesh` culling cases,
    before and after on the development machine: empty 12.8 to 13.6 µs, solid
    372 to 379 µs, checker 991 to 1000 µs, terrain 265 to 268 µs, noise 984 to
    1006 µs.
  - `hive-mesh/src/face.rs` stays, with the corner table and its winding test;
    the tests of `Face` itself moved with it to `hive-world`.
  - `Chunk` keeps `borders: [u64; 6]` indexed by `Face::index`. `set_version`
    stamps the chunk alone, `stamp_borders` the layers holding one block (only
    for a write that changed it) and `stamp_whole` everything.
  - In a batch a border is stamped even if a later write puts the old block
    back, as the chunk's version already is.
  - The existing test of a changed neighbour now writes on the facing border: a
    write inside the neighbour no longer rebuilds the chunk.
  - The mesh test is in `client/chunks.rs`, on the in-place cache in the
    culling mode, with a full chunk and its six full neighbours: 4 rebuilds need
    three neighbours that exist, and breaking a block there changes the meshes.
    Streamed meshing shares `seen_versions`; step 2 tests it.

## 2. feat(hive): mesh edited chunks in the frame that shows them
- Status: done
- Changes: `hive` (`streaming.rs`, `world.rs`, `chunks/streamed.rs`,
  `panel.rs`); ARCHITECTURE.md.
- Tests: the first item of "Done when", for a block on a border and one in a
  chunk that did not exist; a late job does not replace the newer mesh; columns
  that arrive, kept edits included, are still meshed by jobs, also beside an
  edited chunk that stayed; one frame meshes 8 chunks of a large edit and submits
  the rest, and all are right in the end; two ticks of edits in one frame both
  show.
- Decisions:
  - `arrived` without a stream request is `Some(0)`, not `None`: every column
    is loaded then (`is_loaded`) and every write is the game's.
  - `Column::arrived` is taken at the end of `Streaming::store`, after the
    replaced and the restored chunks.
  - `pending` carries a flag per chunk, set when listing: some version is above
    its source's `arrived`. Only flagged chunks are asked again each frame, so
    that the hundreds pending while a view loads cost no lookups. The full rule
    (differs from the entry's and is above) is applied each frame, since a job
    result can give a chunk its entry between two listings.
  - `Streamed::overtaken`: a chunk meshed in the frame with a job in flight,
    whose result `accept` then drops. The plan says `accept` already drops it,
    which holds only while the chunk is current: if streaming changes a
    neighbour again (unloaded and back) before the result is taken, the older
    mesh replaced the newer one and undid the edit on screen.
  - The source of a neighbour's version is found with `Face::normal` in
    `streamed.rs`: `hive-mesh`'s `neighbour_pos` is private.
  - `EDIT_MESHES_PER_FRAME` limits one pass, which is one a frame in the
    window; `finish_streamed` (screenshots) passes until done. The in-frame
    meshes reuse the entry's allocations and add no bytes to the upload budget.
  - `mesh.edits` covers the whole in-frame part, the check of the flagged
    chunks included, and is recorded only when a mesh was made.
  - `MESH_EDITS` is in `panel.rs`, as the plan says, not beside `MESH` in
    `hive-mesh`: only the client measures it.
  - Tests that had an edit leave a job's result late now use streaming for it
    (`a_late_mesh_of_an_edited_chunk_...` became
    `a_late_mesh_is_followed_by_a_newer_one`; the chunk that leaves the world
    has its job from new neighbours), as an edit is now meshed at once. The
    frame tests compare the entries' versions, to show which chunks were
    rebuilt.

## 3. feat(physics): add a voxel raycast
- Status: done
- Changes: `crates/hive-physics` with its benchmark; ARCHITECTURE.md (crate
  map).
- Tests: brute force agrees (the nearest of every solid block's slab
  intersection); hits on the six faces give the right `before`; negative
  positions and chunk borders; starting inside; the reach, just short and just
  enough; every refused input; the world's edge; a chunk not loaded ends it.
- Decisions:
  - The walk is in `raycast.rs`, `lib.rs` holding the crate docs; every test is
    in `tests/raycast.rs`, since all of it shows through the public function.
  - From the review: "on a tie it steps x, then y, then z" holds for computed
    distances that are equal. Rounding can make the two planes of a true edge
    differ (direction `(1, 3, 0)` from a block's middle steps y first), and
    then decides, still the same on every platform. The docs say so; exact
    comparison of the crossings is not worth its cost.
  - A block holds `[x, x + 1)` on each axis (`floor`): an origin on a plane
    starts in the block of the positive side, so a ray going the other way
    steps at distance 0 and reports that block as `before`.
  - The direction is normalized in scalar `f64`, not with glam (ADR 0010), so
    that distances are in blocks. Every finite non-zero `f32` direction is
    accepted, subnormal ones included.
  - An infinite reach is not refused: it is cut to 1024 like any longer one.
  - The origin's range is checked on the `floor` of each axis, in `f64`, so
    2^31 (what `i32::MAX as f32` rounds to) is outside.
  - No `clippy.toml` banning platform math, as `hive-worldgen` has: the crate
    calls `floor` and `sqrt` alone.
  - The brute-force test uses four worlds of 16^3 blocks around a corner of
    eight chunks, from 1 in 200 to 1 in 3 solid, with 1000 rays each from a
    fixed-seed xorshift (no `rand`), some with zero components; it accepts
    1e-4 blocks of difference in distance. Ties are tested by hand, as random
    rays do not meet them.
  - `raycast/miss` is a diagonal of 8 through four chunks that exist. It takes
    127 ns on the development machine.

## 4. feat(hive): let a game cast a ray into its world
- Status: done
- Changes: `hive` (`world.rs`, `lib.rs`); `scripts/check.sh` (`headless` allows
  `hive-physics`); ARCHITECTURE.md (the headless dependencies, Game API).
- Tests: a game breaks and places through a hit in `tick`; a ray stops at a
  column that is not loaded, with solid ground behind it.
- Decisions:
  - `World::raycast` asks `Streaming::is_loaded` with the chunk's column, the
    same answer as `World::is_loaded`, so both blocks of a hit (`block` and
    `before`) can be written; its docs say so.
  - The game's break and place test is an integration test,
    `crates/hive/tests/raycast.rs`, through the public API alone, which also
    proves the re-exports of `Ray` and `RayHit` in the headless build.
  - The test of the unloaded column is in `world.rs`. Columns can arrive out of
    order, since up to 32 jobs are in flight, so a ray can cross a gap,
    but the public API cannot control job timing, so a test cannot produce one
    deterministically. "Solid ground behind" is therefore a block written
    straight into `hive_world::World` beyond the loaded columns, which only the
    engine can do. A block written at the last loaded position is the control
    that the ray reaches the boundary. (Reworded after the review.)

## 5. feat(render): draw outlined boxes and a crosshair
- Status: done
- Changes: `hive-render` (`lines`, `crosshair`, `scene.rs`, `frame.rs`,
  `shaders.rs`); `hive` (`client/scene.rs` passes no box and no crosshair);
  ARCHITECTURE.md (the frame's passes). The owner accepts
  `block_target.png` before the commit.
- Tests: a box's near edges show and those behind a cube do not; no boxes and
  no crosshair leave the picture as it was; the crosshair's rectangles are
  centred at even, odd and tiny sizes; both shaders reload; the reference image
  (a textured cube outlined, with the crosshair).
- Decisions:
  - `LinePainter` draws both kinds of line, with a vertex buffer each:
    `paint_boxes`, then `paint_borders`, so the borders stay on top. A box vertex
    is 24 bytes (position and linear color); `box_edges` and the boxes share
    `edges_between`.
  - Boxes are drawn whatever `RenderSettings::chunk_borders` says. Their corners
    are not checked: a box with `max` under `min` draws the same edges.
  - The crosshair's dark edge is a constant of `crosshair.wgsl` (linear 0.01),
    where hot reload can tune it; `Scene::crosshair` is the color of the bars.
    The vertex shader tells the two apart by `vertex_index`: the dark rectangles
    are the first 12 vertices.
  - The dark edge is each bar grown by 1 px, both drawn before both bars: their
    union is the edge of the plus, inner corners included.
  - `crosshair::rects` returns signed rectangles that may reach outside a tiny
    target (the GPU clips them), so they stay centred at any size. Rounding is in
    integers, halves up.
  - The borders' `set_enabled` became `set_borders_enabled`, and `prepare`
    builds no border vertices when they are off.
  - `block_target` is in the tests of `lines.rs`, with a loose cube of a brick
    texture made in the test, seen from above a corner and aimed at the middle
    of the upper brick of its front face, so the crosshair is on one color,
    away from the mortar and the outline (from the review).
  - The box's depth test is checked from a camera at (0.9, 1.7, 2.3), where the
    three hidden edges' middles are at least 3.6 px from any edge in sight.

## 6. feat(hive): outline the block a game targets
- Status: done
- Changes: `hive` client (`target.rs`, `scene.rs`, `app.rs`, `screenshot.rs`),
  `frame.rs`; ARCHITECTURE.md.
- Tests: the box is the block in the middle of the picture; none beyond the
  reach or without a target; `Frame::reset` clears both; a screenshot shows
  them.
- Decisions:
  - `client::target::target_box` returns an `Option<SceneBox>`, and `scene_of`
    takes the boxes as a slice (the caller passes `Option::as_slice`), so
    `scene_of` needs no world and nothing is allocated per frame.
  - `Target` is in `frame.rs` beside the other types of a `Frame`, re-exported
    by `hive`.
  - The ray is `World::raycast`, so the outline has the game's own rules: none
    at or past a column that is not loaded, and the camera's own block when it
    is inside one.
  - The 0.002 margin is added in `f32` to the block's coordinates, which is
    enough within the positions this milestone supports (see Out of scope).
  - The screenshot test counts pixels of a green outline and reads the blue
    crosshair in the middle, colors that nothing else in that picture has. No
    reference image: `block_target.png` already covers how both are drawn, and
    no sandbox scene sets them before step 7.

## 7. feat(sandbox): break and place blocks
- Status: done
- Changes: `sandbox` (`editing.rs`, `main.rs`, the scene `editing`); README,
  CLAUDE.md (the list of scenes), ARCHITECTURE.md. The commit body has the three
  benchmark reports.
- Tests: break, place, copy and choose; the repeat at 30 Hz and at 2 Hz; a tap
  shorter than a tick; nothing placed in the camera's cell; nothing happens
  beyond the reach or while a flight plays; an edit in the terrain survives a
  round trip.
- Decisions:
  - `editing.rs` holds an `Editing` made by `init` after the blocks, `None`
    before it, so it always has its block ids. One table, `BINDINGS`, names
    each action, its button (`sandbox:break`, `sandbox:place`, `sandbox:pick`
    and `sandbox:stone_key` to `sandbox:grass_key` on keys 1 to 4) and what it
    does; the scene's script goes through the same table.
  - A tick applies the table in order: choosing and copying before breaking,
    breaking before placing, so a key and a click of one tick place the new
    block. With two number keys on one tick, the higher number wins.
  - Only breaking and placing repeat: the plan's "You see" says holding repeats
    after naming those two buttons, and a held middle button or number key that
    acted again would add nothing wanted.
  - A press restarts the wait, so tapping is not held back by the repeat. A
    button still held after a flight acts again when its wait runs out.
  - The period is `max(tick_hz / 5, 1)`, in integers.
  - Editing runs at the end of `tick`, after the terrain has asked for its
    stream: the first request removes what was written before it.
  - While a flight plays the number keys are ignored too, as choosing is part of
    editing. The benchmark is a flight, so it edits and shows nothing.
  - The blocks' flat colors became constants in `main.rs`, shared by `init` and
    `Blocks::color`, which gives the cube its color.
  - The yaw and pitch of "look at" moved from `Sandbox::new` into `looking`,
    which the script and the tests use too.
  - The scene's script is `SCENE_STEPS`, a view and a button a tick, kept in the
    game (`Sandbox::scripted`) because a screenshot has no input. A step sets
    the position and the previous one (a cut), so `alpha` 0 shows it.
  - The script's edits are made from (7, 7, 13), within reach of all of them,
    and the picture is taken from (10.5, 6, 15.5), both chosen by looking at it:
    a notch in the stairs, a hole in the floor, two columns of two, and the
    top grass block outlined and copied into the cube.
  - The scene `editing` has chunk borders off, unlike the other scenes of the
    shapes: they are lines like the outline it shows.
  - `present` adds the outline, crosshair and cube in every screenshot scene,
    not only `editing`: the plan hides them only while a flight plays, and a
    scene shows what the window does. Only `editing` has a block within reach,
    so the others show the crosshair and the cube alone, with their triangle
    edges in `wireframe` and `xray`. The `//!` of `main.rs` and the scene list
    of CLAUDE.md say so (from the review).
  - Its test reads three things from the picture (the white middle, the green
    cube, a black pixel on the outline's edge); the blocks of the script are
    checked without a GPU. No reference image: the plan names none.
  - The round trip test is in `terrain.rs`, beside the sliders' helpers it uses,
    on flat ground (amplitude 0), strafing 400 m away and back. The flight test
    gives the shapes a flight of one pose, built from the file format.
  - The older test that the shapes' frame has no cube now expects the one of
    the chosen block.
  - `--benchmark` in release on the development machine (RTX 3060, Vulkan),
    three runs; no frame over 16.7 ms in two and one in the other:

    ```
    === run 1 ===
    frames: 48875
    mean: 1.23 ms
    median: 1.22 ms
    99th percentile: 1.80 ms
    maximum: 6.07 ms
    over 16.70 ms: 0
    slowest:
      6.07 ms at tick 1032
      5.64 ms at tick 327
      5.17 ms at tick 641
      5.14 ms at tick 620
      5.03 ms at tick 175
    === run 2 ===
    frames: 48117
    mean: 1.25 ms
    median: 1.24 ms
    99th percentile: 1.83 ms
    maximum: 20.44 ms
    over 16.70 ms: 1
    slowest:
      20.44 ms at tick 320
      6.03 ms at tick 1542
      5.93 ms at tick 1032
      5.22 ms at tick 1564
      5.16 ms at tick 1744
    === run 3 ===
    frames: 48060
    mean: 1.25 ms
    median: 1.24 ms
    99th percentile: 1.88 ms
    maximum: 6.12 ms
    over 16.70 ms: 0
    slowest:
      6.12 ms at tick 1032
      5.59 ms at tick 1504
      5.24 ms at tick 444
      5.21 ms at tick 758
      5.20 ms at tick 1465
    ```
