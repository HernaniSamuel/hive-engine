# Plan: M4a Mesher

Status: Approved
ADRs: 0014, 0015
Implementer model: sonnet
Base: 566a179
Goal: `hive-mesh` with a `Mesher` trait, a naive and a face-culling mesher,
and a benchmark; the chunk drawn from its mesh, switchable live with M3's
instancing.

You see:
The sandbox opens on the same chunk of test shapes, now drawn from the
face-culling mesher's mesh, looking as it did with instanced cubes. The
panel's `chunks` group switches live between `cubes` (M3's instancing),
`naive` and `culling`, and has a `remesh every frame` toggle. The panel
shows `render.triangles` (what the scene pass draws), the `mesh` time and
`mesh.chunks`. Agents check it with `--screenshot chunk` (culling mesh,
borders on) and `--screenshot panel`. The wireframe is M4b.

Done when:
- `hive-mesh` exists at layer 2, with `NaiveMesher` and `CullingMesher`
  passing one shared test suite, and exact counts: one block gives 12
  triangles with both; a full chunk with no neighbours gives 393 216
  triangles naive and 12 288 culled, 10 240 culled with a full `+X`
  neighbour, and 196 608 with both for a 3D checkerboard.
- `cargo bench -p hive-mesh` reports both meshers on the five benchmark
  chunks (ADR 0015); the culling mesher's median on `terrain` is under 1 ms
  on the owner's desktop. The numbers of both meshers are in step 5's commit
  body.
- A `hive` test renders one world in the three drawing modes and finds the
  three pictures equal within the tolerance step 7 states.
- `scripts/check.sh` passes, including the wasm build and the `headless`
  gate (which `hive-mesh` does not enter: it is a `client` dependency).
- `--screenshot chunk` and `panel` show what "You see" says.
- In the sandbox, `mesh.chunks` is 1 in the frame after the first tick and
  after each switch of mode, 0 otherwise; `render.scene` stays under 1 ms
  on the owner's desktop in `culling` mode.
- Manual: the owner switches modes on desktop and in a browser, sees
  `render.triangles` drop from `naive` to `culling`, and sees a steady
  `mesh` time with `remesh every frame` on.

Out of scope:
- The wireframe (edges drawn over the faces in every mode, its depth bias,
  its reference image and screenshot scene): M4b.
- Greedy and binary greedy meshing, the packed vertex format, `u16`
  indices: phase 2.
- Meshing off the main thread: M7 (`hive-jobs`); M4a meshes synchronously
  before rendering.
- Texture coordinates: M5. Per-vertex ambient occlusion and the diagonal
  neighbours it needs: phase 3 (ADR 0014).
- Transparent blocks (blending, sorting, hiding the faces between two
  blocks of the same transparent kind): with the first transparent block
  (water, phase 3). `opaque: false` only stops a block from hiding its
  neighbours' faces.
- Frustum culling, multi-draw indirect: phase 2.
- A cheaper neighbour check for many chunks, and freeing meshes of unloaded
  chunks: M7.

Defaults taken without asking:
- `MeshVertex` is 32 bytes: chunk-local `position: [f32; 3]` (0 to 32),
  `face: u32` (0 to 5: +X, −X, +Y, −Y, +Z, −Z, the order of `cube.wgsl`),
  linear `color: [f32; 4]` from the block's debug color. A face is a quad:
  4 vertices and 6 `u32` indices, counter-clockwise seen from outside, in
  `cube.wgsl`'s frame: for the face's `across` and `up` axes, vertices
  0 to 3 are the corners (−,−), (+,−), (+,+), (−,+) and the indices
  `0 1 2  0 2 3`, so the diagonal runs (−,−) to (+,+) as on the instanced
  cubes, and M4b's wireframe shows the same lines in every mode.
- Positions are chunk-local; the chunk's origin reaches the shader as a
  per-instance attribute, one instance per chunk drawn with
  `first_instance`, which WebGPU's `drawIndexed` supports.
- Culling rule: a face is emitted unless the block across it is `opaque`.
  Air is not opaque, and neither is an id the registry lacks (it reads like
  air, as a missing chunk does). A missing neighbour chunk, or one outside
  `ChunkPos::MIN..=MAX`, reads as air.
- `BlockDef::opaque` defaults to `true`; every sandbox block is opaque.
- Default drawing mode `culling`; `remesh every frame` off.
- Neighbour versions are watched in both mesh modes and not in `cubes`:
  the cache does not know which mesher reads neighbours, and an extra
  rebuild counted in `mesh.chunks` is cheaper than a stale mesh.
- Benchmark numbers come from the machine the build runs on, the owner's
  desktop, where the agents run.
- `mesh` times whatever turns chunks into the renderer's geometry in the
  frame, cube instances included, so the three modes compare.
- `SettingsVisitor::choice` is a required method (no default), so no
  visitor ignores a new kind of field by accident.

## Design

**`hive-world`** (layer 1). `BlockProperties` gains `opaque: bool` ("hides
the faces of its neighbours that touch it"; ADR 0012 names this property
for M4). `hive:air` is not opaque.

**`hive-diagnostics`** (layer 0). Contract 4 gains a field kind:
`SettingsVisitor::choice(&mut self, label: &'static str, options: &'static
[&'static str], selected: &mut usize)`, one of a fixed list. A settings
struct maps its enum to the index, and maps an index out of range back to
its default, since a visitor may write any `usize`; the panel also never
writes one. Labels are unique within a group (egui keys its widgets by
group and label). The panel draws it as a combo box. No ADR: contract 4
already says that a new kind of field is a new visitor method, and
ARCHITECTURE.md records it.

**`hive-mesh`** (new, layer 2; depends on `hive-world`, `hive-diagnostics`,
`bytemuck`). ADR 0014.

- `Face` (`PosX, NegX, PosY, NegY, PosZ, NegZ`, `Face::ALL`, `normal()`
  as `[i32; 3]`, `index()` as in `MeshVertex::face`).
- `MeshVertex` (`Pod`, layout above) and `ChunkMesh { vertices:
  Vec<MeshVertex>, indices: Vec<u32> }` with `clear()`, `is_empty()`,
  `triangle_count()` (indices / 3), `quad_count()` (indices / 6).
  Invariant, in its docs: a `ChunkMesh` is quads, 4 vertices each, with
  indices in the fixed pattern above, so `vertices.len() == 4 *
  quad_count()`. The fields are public, so the renderer checks this with a
  `debug_assert!` at upload (and that every index is below the vertex
  count); a release build trusts it. The fill draws `indices`; M4b's
  wireframe relies on the pattern. A later mesher that emits other shapes
  (block models) changes this invariant and the wireframe with it.
- `BlockTable::new(&BlockRegistry)`: `opaque` and color per id, indexed by
  `BlockId::index`, so that no `String` is touched in the loop. The
  registry is frozen after `init`, so the caller builds it once (the cache
  of `hive`, the benchmark outside its timing).
- `ChunkView<'a>`: `ChunkView::new(world: &'a World, table: &'a
  BlockTable, pos: ChunkPos) -> Option<Self>` (`None` if the world has no
  such chunk); `chunk()`, `neighbour(Face) -> Option<&Chunk>`, `table()`.
- `Mesher: Send + Sync` with `name()` and `mesh(&self, &ChunkView, &mut
  ChunkMesh)`, which clears `out` first (ADR 0014). The ARCHITECTURE.md
  sketch of the trait becomes this one.
- `NaiveMesher` (`"naive"`): six faces for every non-air block, neighbours
  ignored: the geometry of the instanced cubes. `CullingMesher`
  (`"culling"`): the culling rule above, neighbours included.
- The scan, for the 1 ms target: the table above; the chunk copied once
  through `Chunk::blocks()` into a scratch array of 32³ ids (heap, not the
  stack, which is small on the web; one 64 KiB allocation per call,
  accepted: `&self` and `Send + Sync` leave no place to keep it, it is
  small beside the 1 ms target, and the benchmark includes it) in its
  documented order, so that inner neighbours are index offsets; only
  blocks on the chunk's six faces read a neighbour, through
  `ChunkView::neighbour` and `Chunk::get`. This reads no storage directly
  (contract 1). If the target is still missed, the step measures where the
  time goes and brings it to the owner before adding a faster read to
  `hive-world`.
- Colors: from the `BlockTable`; an id the registry lacks is magenta, as
  in `hive`'s `chunks.rs`.
- Metrics: `MESH` (`mesh`, timing) and `MESH_CHUNKS` (`mesh.chunks`,
  gauge), recorded by the caller.

**`hive-render`** (layer 3) now depends on `hive-mesh` (ADR 0014;
`hive-world` as a dev-dependency, to build meshes in tests).

- `SceneChunk { origin, size, version, geometry: ChunkGeometry<'a> }`,
  `ChunkGeometry::{Cubes(&[CubeInstance]), Mesh(&ChunkMesh)}`. The upload
  rule is M3's: per origin, a new version uploads whatever geometry it
  carries; buffers are kept per origin and reused through the existing
  `GrowBuffer` and `queue.write_buffer` (grown when too small, never made
  again for a smaller mesh), and a change of kind at one origin frees the
  other kind's buffers. `remesh every frame` re-uploads every frame through
  them, which is what M8's editing does to one chunk.
- `mesh.wgsl`: vertex buffer `MeshVertex`, instance buffer of chunk origins
  (`[f32; 3]` per mesh chunk, written each frame), the same sun as
  `cube.wgsl` (its constants copied, with a comment in both that they must
  agree; step 6's test of a meshed block against its cube instance, and
  step 7's three-mode screenshot test, catch a drift). In `SHADER_FILES`
  as `mesh`: validated by naga and hot-reloaded like the others. The mesh
  pipeline is built by one constructor that `Renderer` and `Offscreen`
  share, as M3's cube and line pipelines.
- Gauge `render.triangles`: triangles of the scene pass's fill (12 per
  cube, loose or in a chunk, plus each mesh's `triangle_count`), recorded by
  `Renderer` and `Offscreen` alike.

**`hive`** (layer 4). `hive-mesh` is an optional dependency under `client`.

- `ChunkDrawing { Cubes, NaiveMesh, CullingMesh }` (public, default
  `CullingMesh`), and `ChunkSettings` (`chunks`: `drawing` as a choice
  `cubes` / `naive` / `culling`, `remesh every frame` toggle), gathered with
  `render`.
- `client/chunks.rs` becomes one cache for every mode: per `ChunkPos`, the
  geometry (cubes or a `ChunkMesh`, allocations kept), the versions it was
  built from (the chunk's and its six neighbours', 0 for a missing one) and
  the version handed to the renderer, taken from a counter of the cache so
  that an origin never gets one version twice. It rebuilds a chunk when one
  of those versions differs, when the mode changed, or every frame with
  `remesh every frame`, records `mesh` and `mesh.chunks`, and drops chunks
  the world no longer has. Neighbours are watched in the mesh modes only
  (Defaults). It holds the `BlockTable`, built from the world's registry.
- `Screenshot` gains `chunk_drawing: ChunkDrawing`. The cache is updated
  before each render, in the window and in `screenshot` alike;
  `screenshot`'s three renders of a panel scene mesh in the first and not
  after, so `--screenshot panel` shows `mesh.chunks` with a maximum of 1.

**`examples/sandbox`** (layer 5): its scenes state `CullingMesh`; its docs
say the chunk is meshed and name the three modes.

Dependencies: `criterion` 0.8.2, `default-features = false, features =
["cargo_bench_support"]`, dev-dependency of `hive-mesh` only (ADR 0015).
Native only in practice: the gate builds no dev-dependency for `wasm32`.
Benchmarks use `std::hint::black_box`: `criterion::black_box` is
deprecated in 0.8 and the gate denies warnings. `bytemuck` (already in the
workspace) becomes a dependency of `hive-mesh`.

## 1. feat(world): let a block say whether it hides its neighbours' faces
- Status: done
- Changes: `hive-world` `registry.rs` (`BlockProperties::opaque`, air not
  opaque); `hive` `setup.rs` (`BlockDef::opaque`, default `true`, passed by
  `Setup::block`); struct literals in tests; `BlockProperties`' doc
  comment (it says "M4 adds whether the block hides its neighbours'
  faces": now it does); ARCHITECTURE.md's block paragraph.
- Tests: air is not opaque; a declared block keeps the `opaque` it was
  given, both values; `BlockDef::new` is opaque.
- Decisions:
  - `BlockProperties::opaque` is a plain `pub bool` field, as `color` is,
    with no builder or constructor: the struct is already built by literal
    everywhere, and a missing field is then a compile error, which is what
    finds every literal.
  - `BlockProperties`' doc comment no longer promises M4 ("M4 adds ...");
    it now lists only M5's textures as to come.
  - The sandbox's `BlockDef` literal (`examples/sandbox/src/main.rs`) gained
    `opaque: true`, though the step does not list it: `BlockDef` has no
    `Default`, so the literal would not compile. Every sandbox block stays
    opaque, as the plan's defaults say.
  - Test literals of `BlockProperties` (`hive-world` chunk, world and
    registry tests, `hive`'s `world.rs` and `client/chunks.rs`) are
    `opaque: true`, except the registry tests' `GREEN` constant, which is
    `opaque: false` so the registry test with two blocks covers both values.
  - The `BlockDef` test (default opaque, registry keeps both values) is one
    test in `setup.rs`, where `Setup::block` is, and the registry-level
    tests (air, both values) are in `registry.rs`.

## 2. feat(diagnostics): add a choice field to the settings pattern
- Status: done
- Changes: `hive-diagnostics` `settings.rs` (`SettingsVisitor::choice`);
  every visitor in the workspace (the panel's, which draws a combo box, and
  the test visitors of `hive-render` and `hive`); ARCHITECTURE.md contract 4.
- Tests: a settings struct with a choice is visited in order and a changed
  index lands in it; handed an index out of range, the panel shows no
  option selected, does not panic and writes nothing back until one is
  picked.
- Decisions:
  - The panel's `Budgets` visitor (it only collects budgets) ignores
    `choice`, as it does `toggle` and `quality`; the two test visitors of
    `hive-render` count it under `others`/ignore it, like the other kinds
    they do not care about.
  - The panel draws a choice with `egui::ComboBox::from_label(label)`, whose
    selected text is the option at the index, or empty for an index out of
    range; the options are `selectable_value`s, which write only on a click,
    so an out-of-range index is never rewritten by the panel.
  - The plan says egui keys widgets by group and label, but the panel pushed
    no group id: a combo box is keyed by its label alone, so two groups with
    a `mode` choice would have shared one popup. The panel now wraps each
    group's `visit` in `ui.push_id(group.name(), ..)`, which makes the plan's
    sentence true; the trait docs say labels are unique within a group. A
    panel test with two groups that share the label `mode` covers it: without
    the `push_id` egui reports a widget ID clash and the test fails (from
    review).
  - The contract's "a struct maps an out-of-range index to its default" is
    not enforceable in the trait, so it is in `choice`'s docs and in
    ARCHITECTURE.md; the `hive-diagnostics` test struct shows the mapping
    (`mode()`), and `ChunkSettings` (step 7) will do the same.
  - Tests: `hive-diagnostics` extends its existing recorder test struct with
    a choice (order, index landing) and tests the out-of-range mapping; the
    panel has four tests (the two-group one above; shows label and selected option; out of range
    shows no option, survives three frames and keeps the index; a click on
    the combo box and then on an option writes that index, starting from an
    out-of-range index, so it also proves the panel can recover from one).

## 3. feat(mesh): add the mesher trait and the naive mesher
- Status: done
- Changes: new crate `crates/hive-mesh` (`lib.rs` with the full `//!` docs,
  `face.rs`, `mesh.rs`, `table.rs`, `view.rs`, `naive.rs`, `metrics.rs`);
  ARCHITECTURE.md (crate map: `hive-mesh` from "planned (M4)" to
  skeleton; "Swappable
  implementations"; where to start reading).
- Tests: in `tests/meshers.rs`, one suite run for every mesher of a list:
  an empty chunk gives an empty mesh; one block gives 6 quads (24 vertices,
  36 indices, 12 triangles) inside its cell, each triangle wound
  counter-clockwise seen along its face's normal, with the face index and
  the block's color; every quad has its corners in the fixed order and the
  indices `0 1 2 0 2 3` (offset by `4q`), so its diagonal is the one
  `cube.wgsl` draws; every index is below the vertex count; a reused
  `ChunkMesh` is cleared; positions are chunk-local whatever the chunk's
  position (also a negative one). Naive only: a full chunk gives 393 216
  triangles; it ignores neighbours. `ChunkView::new` gives `None` for a
  missing chunk and the neighbours in `Face` order. `BlockTable` gives
  each declared block's `opaque` and color, and air as not opaque.
- Decisions:
  - `hive-world` gains `BlockRegistry::ids()` (an iterator over every id, air
    first), which the plan does not list: `BlockTable::new` must fill a
    table for every id, and a `BlockId` can only be made by a registry (its
    field is private, and there is no way to enumerate the registry's blocks
    by name). It is additive and keeps "only a registry makes a `BlockId`";
    it is tested in `registry.rs` (order, and the last id of a full registry
    without wrapping). Flagged for the owner: it is the one change to layer 1
    this step made.
  - `ChunkMesh::push_quad(cell: [u8; 3], face, color)` is public: it is the
    one place the quad pattern (corner order, `0 1 2 0 2 3`) is written, the
    naive and the culling mesher call it, and the renderer's tests build
    meshes through it or through a mesher. The corner offsets per face are a
    `const` table in `face.rs` (`CORNERS`) built by a `const` loop from
    `cube.wgsl`'s rule (positive face of axis `i`: `across = i + 1`, `up =
    i + 2` mod 3; the negative face swaps them), so the loop does no index
    math per quad. The integration test derives the corners again from the
    rule, apart from the table, so the two cannot drift together.
  - `Face` is `#[derive(Copy, Eq, Hash)]` with `index()` returning `u32`
    (what `MeshVertex::face` holds) and `normal()` as `[i32; 3]` as the plan
    says; `axis()` and `is_positive()` are `pub(crate)`.
  - `BlockTable` keeps `opaque: Vec<bool>` and `colors: Vec<[f32; 4]>` apart,
    so the culling loop (step 5) reads a 1-byte-per-block slice for its
    neighbours; the color gets alpha 1. Besides `new`, it has `len`,
    `is_empty`, `is_opaque(id)` and `color(id)`; an id it lacks is not opaque
    and magenta (`[1, 0, 1, 1]`, the same value as `hive`'s `chunks.rs`, which
    step 7 replaces with the table). No slice accessor yet: step 5 adds it if
    its loop needs one.
  - `ChunkView::new` finds a neighbour with `checked_add` and
    `ChunkPos::new`, so a chunk at the edge of the world has `None` there
    instead of wrapping or panicking; a test covers `ChunkPos::MAX`/`MIN`.
    `ChunkView` is `Copy` (a chunk reference, six `Option` references and a
    table reference), and has no `pos()`: no step reads it.
  - `NaiveMesher` reads `Chunk::blocks()` directly and does not copy the
    chunk into a scratch array: the copy is for culling's index offsets, which
    the naive mesher does not use. Its quads come in block order (x, then z,
    then y) and, per block, in `Face::ALL` order; the shared suite does not
    depend on that order.
  - `MESH` and `MESH_CHUNKS` are `pub const`s in `hive-mesh` (`metrics.rs`),
    re-exported at the crate root as `hive-render` does with its metrics;
    nothing in `hive-mesh` records them.
  - The shared suite is `tests/meshers.rs` with a `meshers()` list, so step 5
    adds one line. A test uses the public API only, so it checks what the
    renderer will see. "An empty chunk" is a chunk made by writing a block and
    then air over it, because a world makes a chunk only for a non-air write.
    The triangle-winding check goes through the indices (each triangle of the
    mesh), the corner-order check through the vertices, and the pattern check
    through `indices`, so a mesher that gets one right and another wrong
    fails. Tests of the `BlockTable` for an id it lacks use the id of a
    larger registry in a table of a smaller one.
  - The invariant "positions are in `0.0..=32.0`" is pinned by one shared
    test: a block in the last cell (`[31, 31, 31]`, whose far faces lie at 32,
    asserted to be the highest position) and a full chunk with every corner
    checked, because the other single-block tests use small cells (from
    review).
  - `tests/meshers.rs` has file-level `allow(clippy::float_cmp)` and
    `allow(clippy::unwrap_used)`: the compared floats are exact by
    construction (whole-number corners, colors copied unchanged), and clippy's
    `allow-unwrap-in-tests` covers only `#[test]` functions, not the helpers
    that build the world.
  - ARCHITECTURE.md: the crate map says `skeleton` for `hive-mesh` (the
    layers test checks layers only, not status), the trait sketch is the real
    one, and "where to start reading" lists `Mesher`. The "block paragraph"
    needed no change in this step.

## 4. test(mesh): benchmark the meshers
- Status: done
- Changes: `criterion` in `[workspace.dependencies]` (reason in the commit
  body: ADR 0015); `crates/hive-mesh/benches/meshers.rs` (`harness =
  false`): each mesher of a list on five chunks built once, outside the
  timing: `empty`, `solid` (full, no neighbours), `checker` (3D
  checkerboard, the worst case for culling), `terrain` (a heightmap from a
  fixed integer formula, about half full) and `noise` (half the blocks, from
  a fixed-seed xorshift, no `rand`); one `ChunkMesh` reused per mesher.
- Tests: `cargo bench -p hive-mesh` runs; its medians for the naive mesher
  go in the commit body, with the machine. It also saves the baseline
  `m4-naive` (`-- --save-baseline m4-naive`), so that step 5, on the same
  machine, can show that adding a mesher did not change the naive one's
  numbers.
- Decisions:
  - Each chunk lives in its own `World` at `ChunkPos` (0, 0, 0), built by
    `world_with`, so no chunk has a neighbour and `solid` is the "full chunk
    with no neighbours" of "Done when". `empty` is made by writing a block and
    then air over it, as the shared test suite does, since a world makes a
    chunk only for a non-air write.
  - `terrain` is `y < 16 + (x * 3) % 8 - (z * 5) % 8`: columns 9 to 23 high,
    mean 16 (half of 32), and different from one column to the next so culling
    finds steps. `noise` keeps a block when the top bit of a xorshift64
    (13, 7, 17) step is 1; the top bit is the best mixed, and the seed
    `0x2545_F491_4F6C_DD1D` is arbitrary and fixed.
  - Measurements are named `mesh/<mesher>/<chunk>` in one group; criterion
    stores them in `target/criterion/mesh/<mesher>_<chunk>/` (the `/` becomes
    `_`), where step 5 finds the `m4-naive` baseline.
  - `crates/hive-mesh/Cargo.toml` has `[lib] bench = false`: without it,
    `cargo bench -p hive-mesh -- --save-baseline x` (the command ADR 0015 and
    this plan give) also runs the library's libtest harness, which refuses
    criterion's flags and fails.
  - The benchmark file has crate-level `allow(missing_docs)` (the criterion
    macros generate undocumented public items) and `allow(clippy::unwrap_used)`
    (clippy exempts `unwrap` only inside `#[test]` functions), as
    `tests/meshers.rs` does for the second.
  - The plan says "medians"; criterion's printed `time:` line is the mean's
    interval. The medians in the commit body are read from the saved baseline's
    `estimates.json` (`median.point_estimate`); the two differ by under 2%.
  - `ARCHITECTURE.md` needed no change: it already says every implementation
    shares one benchmark.

## 5. feat(mesh): add the face-culling mesher
- Status: done
- Changes: `hive-mesh` `culling.rs`; added to the test list and the
  benchmark's list.
- Tests: the shared suite; a full chunk gives 12 288 triangles, 10 240 with
  a full `+X` neighbour, 12 288 with a non-opaque one; two touching blocks
  give 10 faces; a 3D checkerboard gives 196 608, as naive; on a noise chunk
  (fixed seed), every culled face is one of the naive mesher's faces, and
  each naive face it drops has an opaque block across it; an unknown id
  across a face does not hide it. Commit body: both meshers' medians on the
  five chunks from one run on the machine of step 4 (`-- --baseline
  m4-naive`, which also shows the naive numbers unchanged), and the
  `terrain` median against the 1 ms target. The baseline lives in
  `target/criterion`; if it is gone (a clean build, another worktree), the
  step quotes step 4's medians from its commit body and says the baseline
  was lost, rather than claiming an unchanged naive mesher.
- Decisions:
  - `CullingMesher` (`culling.rs`) copies the chunk once into a `Vec<BlockId>`
    of 32 768 ids (`Vec::with_capacity`, filled from `Chunk::blocks()`, so it
    reads no storage and relies only on the documented order) and loops `y`,
    `z`, `x` with a running index, the order of `blocks()`, so its quads come
    in the naive mesher's order minus the culled ones. The plan's design is
    followed; no faster read was needed.
  - The neighbour of a block inside the chunk is `index +/- STRIDE[axis]`
    (`[1, 1024, 32]` for x, y, z: the order `Chunk::blocks` documents). A
    block on a border takes `neighbour_hides`, which reads the neighbour
    chunk's block on the opposite border with `LocalPos::new` and `Chunk::get`;
    a missing chunk is air. Coordinates are `u8` in the loop (`SIDE_U8`), as
    `push_quad` and `LocalPos` take them, so there are no fallible conversions
    in the hot loop; `SIDE_U8` is `CHUNK_SIZE as u8` (32), a `const`.
  - `BlockTable::is_opaque` is used as it is (a bounds-checked `get`); the
    slice accessor step 3 left open was not needed, since the target is met
    by a wide margin (below).
  - Tests: the shared suite got `CullingMesher` in `meshers()` and a
    checkerboard test run for both meshers (196 608). The rules that only
    culling has are separate tests: the full chunk (12 288), a full `+X`
    neighbour (10 240; all six neighbours: 0), a glass `+X` neighbour (12 288),
    a block hidden only by the neighbour block right across from it, two touching
    blocks (10 faces), glass beside stone (stone keeps six, glass five), and an
    id the table lacks (a table of an empty registry: every face drawn, magenta).
    The noise test (fixed xorshift, air, stone and glass in the chunk and two
    neighbours, so border faces are checked too) checks both ways: every culled
    face is one of the naive mesher's and has an opaque block across it, and
    every kept face has none. It identifies a quad by its face and first corner,
    and reads the block across from the world, apart from the mesher's code.
  - Benchmark: `CullingMesher` is one more line in `meshers()`. `--baseline
    m4-naive` for the whole benchmark panics in criterion 0.8.2 once it reaches
    `culling` (the baseline must exist for every measurement), so the numbers
    come from `-- --save-baseline m4-step5` (a new name; `m4-naive` untouched),
    and the naive comparison from a second run, `-- --baseline m4-naive naive`
    (the filter keeps only the naive measurements).
  - Numbers, medians in us from `estimates.json` (`median.point_estimate`), one
    run, AMD Ryzen 7 5700; naive / culling: empty 14.3 / 12.9, solid 2585.1 /
    355.1, checker 709.6 / 841.0, terrain 698.7 / 244.7, noise 771.3 / 918.2.
    Naive against `m4-naive` (14.3, 2598.2, 719.8, 701.5, 728.7): within 2% on
    four chunks and +5.8% on `noise` (766.5 in the second run, +5.2%), with the
    naive code unchanged since step 4; not claimed unchanged on `noise`. The
    culling `terrain` median is 244.7 us, under the 1 ms target by 4x. On
    `checker` and `noise` culling is slower than naive (it copies the chunk and
    drops almost nothing), as the benchmark's docs expect for the worst case.
  - ARCHITECTURE.md: "Where to start reading" names `CullingMesher` next to
    the naive mesher; the crate map and the trait sketch already named it.

## 6. feat(render): draw chunk meshes
- Status: done
- Changes: `hive-render` depends on `hive-mesh` (and `hive-world` for
  tests); `scene.rs` (`ChunkGeometry`), `mesh.rs` and `mesh.wgsl` (pipeline,
  per-origin vertex, index and origin buffers), `shaders.rs` (`mesh` in
  `SHADER_FILES` and `reload_shader`), `render.triangles`; `hive`'s
  `client/chunks.rs` hands its cubes as `ChunkGeometry::Cubes`;
  ARCHITECTURE.md (the frame's passes, the shader list, `hive-render`'s
  dependencies) and `hive-render`'s `//!` invariants.
- Tests (GPU): a meshed block draws the same pixels as the cube instance of
  that block; a mesh is uploaded again only when its version changes, and a
  version change from cubes to a mesh at one origin frees the cube buffer;
  a smaller mesh at a known origin reuses its buffers; an empty mesh draws
  nothing; `render.triangles` counts cubes and meshes; a bad `mesh.wgsl`
  keeps the old shader drawing.
- Decisions:
  - The mesh painter is `hive-render`'s `mesh.rs` (`MeshPainter`), apart from
    `CubePainter`: one painter per pipeline, as the line painter is, built by
    one constructor that `Renderer` and `Offscreen` share. It reads the camera
    through the cube painter's bind group layout and group, as `lines` does,
    and is painted after the cubes and before the borders.
  - Which painter takes a chunk is `plan_chunks` with a fourth argument, a
    predicate on the `ChunkGeometry`, made `pub(crate)` and left in `cube.rs`
    with its tests (moving it would only move the diff). Each painter plans
    over the chunks of its own kind: a chunk that changes kind at one origin
    is uploaded by one painter and freed by the other in the same frame, with
    no rule of its own. A test pins it (`a_chunk_that_carries_a_mesh_is_not_the_cube_painters`).
  - The origin of each mesh chunk reaches the shader as an instance buffer
    (`[f32; 3]`, step mode `Instance`, location 3) written every frame with the
    origins of the chunks `paint` draws, in the map's origin order, and the
    draw is `draw_indexed(0..index_count, 0, i..i + 1)`: `first_instance` as
    the plan says, which a direct draw needs no feature for. A chunk whose
    mesh is empty is skipped by both `prepare` and `paint`, so instance `i`
    is always the i-th drawn; a test puts an empty chunk between two (and
    fails, checked by mutation, if `first_instance` is left at 0). The origin
    buffer starts at 16 origins (`INITIAL_CHUNKS`, a power of two, like the
    line painter's `INITIAL_BOXES`), and a test goes past it.
  - A mesh's vertex and index buffers are two `GrowBuffer`s per origin, made
    at the first non-empty mesh with exactly its size and grown to a power of
    two when a later one does not fit, as the cube chunks do; a smaller mesh
    reuses them (a test compares the wgpu `Buffer`s, which compare by
    identity). An empty mesh keeps whatever buffers the origin had and only
    sets its index count to 0.
  - The vertex layout is `MeshVertex`'s three fields as `vertex_attr_array!`
    (locations 0 to 2) and the stride is `size_of::<MeshVertex>()`; a unit test
    compares each attribute offset with `offset_of!`, so a change of
    `MeshVertex` that the layout misses fails without a GPU.
  - The debug check at upload is `is_well_formed`: indices a multiple of 6,
    vertices = 4 x quads, every index below the vertex count, in a
    `debug_assert!`. It walks every index, which a debug build with `remesh
    every frame` pays on each upload (a naive full chunk has 2.4 million);
    accepted, since the check is what the plan asks and it is absent in
    release. A `#[should_panic]` test (debug only) and a unit test of the
    function cover it.
  - `mesh.wgsl` takes the normal from the vertex's `face` (`face / 2` is the
    axis, `face % 2` the sign) rather than from a per-vertex normal, so the
    vertex stays 32 bytes. Its light constants are copied from `cube.wgsl`
    with a comment in both; the drift test compares the picture of one meshed
    block seen from a corner (three faces, three shades) with the picture of
    its cube instance, per channel within 1 (the vertices are the same whole and half
    numbers, so equal is expected; the slack is for a driver that rasterizes
    the two draws differently).
  - `render.triangles` (`RENDER_TRIANGLES`, a gauge) is read from the painters
    after `prepare`: 12 x (loose cubes + cubes of chunks with a buffer) plus
    the mesh painter's indices / 3 over its chunks. Not what was uploaded but
    what `paint` will draw; the borders' lines are not counted. It is set
    every frame, 0 for an empty scene. `render.chunk_uploads` now counts
    uploads of either kind (its docs say so). `frame.rs` returns both from
    `draw_scene` in a small private `Drawn` struct.
  - To stay under clippy's argument limit, `draw_scene` and `shaders::reload`
    take the `Painters` struct that `encode_frame` already had, instead of one
    argument per painter; `Renderer::reload_shader` and
    `Offscreen::reload_shader` build one for the call.
  - `ChunkGeometry` is a public enum in `scene.rs` (`Cubes(&[CubeInstance])`,
    `Mesh(&ChunkMesh)`), `Copy` like `SceneChunk`, and the field `cubes` of
    `SceneChunk` is gone: its three users (`lines.rs` tests, `hive`'s
    `client/chunks.rs`, `cube.rs` tests) changed. `hive`'s cache hands
    `ChunkGeometry::Cubes` and its tests read the cubes through a helper; that
    cache is replaced in step 7.
  - Shared test helpers went into `test_support.rs`: `render_frame` (one frame
    to pixels and a closed `Metrics`), `gauge` and `block_mesh` (the culling
    mesher's mesh of one stone block per cell, through a real `World`, which is
    what the `hive-world` dev-dependency is for). The cube tests' `draw_on` now
    calls the first two. The tests that need to look into a painter use
    `CubePainter::chunk_count` (`#[cfg(test)]`) and the `pub(crate)` field
    `Offscreen::meshes`, as they did for `cubes`.
  - The plan's test "a version change from cubes to a mesh at one origin frees
    the cube buffer" is tested both ways (mesh back to cubes frees the mesh).
    Added beyond the list: a mesh missing from the scene is freed; a mesh that
    grows past its buffers draws all its blocks; more chunks than the origin
    buffer's first size; an empty chunk between two; the gauge across scenes
    (cubes + mesh, nothing); `mesh.wgsl` reloads (valid red source changes the
    picture, the shipped source changes nothing, a type error and a missing
    `vs_main` are refused with the old shader drawing).
  - The sandbox and the window still hand cubes: the screenshot `chunk` was
    taken after this step and looks as before (the step draws no mesh in the
    app yet; step 7 does).

## 7. feat(hive): mesh the world's chunks and switch how they are drawn
- Status: done
- Changes: `hive` `Cargo.toml` (`hive-mesh` under `client`),
  `client/chunks.rs` (the cache above), `ChunkDrawing`, `ChunkSettings` on
  the panel, `app.rs` and `screenshot.rs` (`chunk_drawing`); every
  `Screenshot` struct literal, which has no `Default`: the tests of
  `client/screenshot.rs` and the sandbox's `Scene::spec`, which states
  `CullingMesh`; the sandbox's module docs; ARCHITECTURE.md (the client's
  chunks, screenshots) and `hive`'s `//!` docs.
- Tests: the cache rebuilds a chunk when its version changes, when a
  neighbour's changes or a neighbour appears (in the mesh modes; not in
  `cubes`), when the mode changes, and every frame with `remesh every
  frame`, and not otherwise; the version it hands the renderer for an
  origin never repeats; `mesh.chunks` counts the rebuilds. A screenshot of
  a small world in `Cubes`, `NaiveMesh` and `CullingMesh` gives the same
  picture, within a per-channel tolerance and a share of differing pixels
  the step measures and states in a comment.
- Decisions:
  - `ChunkDrawing` and `ChunkSettings` live in a new `client/drawing.rs`, apart
    from the cache in `chunks.rs`: the cache reads them and the panel writes them,
    and the file is the one place that maps the enum to the panel's index.
    `ChunkDrawing` is `pub` (a `Screenshot` field, exported from `hive`);
    `ChunkSettings` is `pub(super)`, since no game has a use for it. Its group name
    is `chunks` and its two labels `drawing` (a choice: `cubes`, `naive`,
    `culling`, one word each for the narrow combo box) and `remesh every frame`.
    `from_index` maps an index out of range to the default (`CullingMesh`), as the
    contract says; `ChunkSettings::drawing(d)` is the settings of one mode with
    no remeshing, for screenshots and tests. The group sits after `render` in the
    panel.
  - `ChunkCubes` became `ChunkCache`, which holds the `BlockTable` (built in
    `new(&BlockRegistry)` from the world's registry: the app takes it from the
    runner's world before the runner moves into the app; `screenshot` likewise) and
    a counter, `last_version`. The renderer's version for a chunk is the counter's
    value at its last build, taken at every build of any chunk, so it never repeats
    for an origin, not even for one that left the world and came back (a test pins
    it). `update(world, settings, &mut Metrics) -> usize` takes the settings by
    value (clippy's `trivially_copy_pass_by_ref`: 2 bytes) and records the metrics
    itself, so the window and the screenshot cannot differ.
  - A chunk's geometry is an enum `Geometry { Cubes(Vec), Mesh(ChunkMesh) }`, one
    at a time, not both: a chunk of cubes is a megabyte, and keeping the unused
    kind would hold it for nothing. Rebuilding in the same kind keeps the
    allocation (a test compares the buffer's address under `remesh every frame`);
    a change of kind drops the other and starts a new one. It is moved out with
    `mem::replace` and put back, which allocates nothing.
  - The versions a chunk was built from are `[u64; 7]`: its own and the six
    neighbours' in `Face::ALL` order. A missing neighbour is 0, which is safe
    because the world stamps a chunk the first time it changes, from 1 (a chunk
    exists only after a non-air write, which always changes it). `cubes` fills the
    six with 0, so a neighbour never makes it stale; the mode is kept apart in the
    entry, so a mode change is stale even when the versions are equal. The
    neighbour versions are read through `ChunkView::new`, which does six map
    lookups per chunk per frame in the mesh modes; the same view is then handed to
    the mesher when the chunk is stale. One chunk now; the lookups are M7's to
    measure (the `ChunkView` docs already say so). The `(Some(mesher), None)`
    arm is `unreachable!`: the position comes from `world.chunks()`.
  - `mesh` is recorded only in a call that built a chunk (as `sim` is only in
    frames with a tick), and `mesh.chunks` every call. Recording a zero every
    frame would drag the mean of `mesh` toward nothing and hide what a meshing
    frame costs; the price is that the `mesh` row leaves the panel a second after
    the last build. With `remesh every frame` on it is steady. The timer covers
    the whole call, version checks and the drop of vanished chunks included, since
    that is what "whatever turns chunks into the renderer's geometry in the frame"
    means.
  - `Screenshot::chunk_drawing` has no default (the struct has none), and the
    sandbox states `CullingMesh`. The screenshot's `ChunkSettings` never has
    `remesh every frame`. The panel of a screenshot lists both groups, `render` and
    `chunks`, in that order.
  - The three-mode test (`the_three_drawing_modes_give_the_same_picture`) renders
    a 10 x 4 x 6 block region of three colors that crosses the chunk border at
    x = 32, with two holes that expose inner faces and a floating block in another
    chunk, from a corner at 12 m, at 320 x 180, borders off, no panel. Measured on
    the software adapter (WARP): cubes against naive and cubes against culling
    differ in no pixel at all. The assertion allows 2 levels per channel and 0.5%
    of the pixels (288) beyond that: slack for another driver, not something this
    adapter used. The picture cannot show which mode drew it, so the test would
    still pass if `chunk_drawing` were ignored; that plumbing is one line
    (`ChunkSettings::drawing(spec.chunk_drawing)`) and the modes themselves are
    pinned by the cache tests (quad counts, versions, kinds of geometry).
  - Cache tests beyond the plan's list: the geometry is exactly what the mesher
    makes for each mode (compared with a direct `Mesher::mesh` on a `ChunkView`);
    a neighbour that appears hides a face in the culling mode and not in the naive
    one; a chunk that touches only at an edge is not a neighbour; a change of mode
    gives a new kind of geometry and a new version; a remesh keeps the allocation;
    an empty world still sets the gauge. The `update` helper of the tests records
    one frame of metrics per call, so `mesh.chunks` and the `mesh` timing are read
    back from a real `Metrics`.
  - The `hive` crate's `Cargo.toml` takes `hive-mesh` as an optional dependency
    of `client` (`dep:hive-mesh`); the `headless` gate still passes: it lists
    `hive`'s direct dependencies without `client` and finds glam and `hive-world`
    only. `Cargo.lock` gains `hive-mesh` under `hive`.
  - The plan says the `Screenshot` tests' struct literals change: only `spec()`
    has a full literal, the rest use `..spec()`, so one literal changed.
  - Seen in `--screenshot panel` (1280 x 720): the panel is now taller than the
    picture, so the last two sliders of the game (`sandbox:speed`,
    `sandbox:sensitivity`) are cut off at the bottom. Nothing the plan's "You see"
    names is hidden (`mesh`, `mesh.chunks`, `render.triangles` and the `chunks`
    group are visible), and the size is the sandbox's; left as it is, for the
    owner to decide whether the panel scene gets a taller picture.
