# Plan: M13 Frustum culling

Status: Approved
ADRs: none
Implementer model: sonnet
Base: c3d50afcb19ae3bf8dc444e93d8908b10cb4289d
Goal: chunks wholly outside the camera's view are not drawn.

You see:
In the terrain, the panel's `render.triangles` and `render.chunks` fall and rise
as the camera turns, and `render.chunks_culled` does the opposite, with the same
picture. The choice `frustum culling` of the panel's `render` group switches it
`on` and `off` live; `frozen` keeps the view of that moment, so that flying out
of it shows that nothing was drawn behind or beside it. The agents check the
scenes `terrain`, `streaming`, `xray` and `editing` for the picture, `streaming`
for the gauges too (the shapes are a single chunk), and `sound` and `saving`, tall
enough for the panel's `render` group, for the choice.

Done when:
- `cargo run --release -p sandbox -- --benchmark`, against the same with
  `--no-culling`, same build and machine, two runs of each, alternating. In both
  pairs: the mean frame time is at most 60% of the one without culling, the
  median and the 99th percentile are lower, the average of `render.scene` is no
  higher, and the average of `render.chunks` is at most 40%. The maximum is
  reported but decides nothing (issue 28: isolated slow frames of unknown cause).
- `--benchmark vertical`, one run of each: the mean is no higher with culling.
- The `terrain` picture has the same bytes with culling `on` and `off` (test).
- A box holding a point the GPU would show is never culled, near the origin and
  far from it (test), and turning the camera all the way round a grid of chunks
  gives the same bytes `on` and `off` (test).
- Manual, desktop and web: turn around in the terrain and watch the panel; no
  chunk is missing at the edges of the window, also while turning fast and after
  resizing it; choose `frozen`, fly about two chunks (64 blocks) to the side and
  look back. The world keeps streaming around the camera (ADR 0025), so farther
  away the frozen view also loses chunks because they were unloaded.

Prototype (RTX 3060, Vulkan, release, 1920×1080, the recorded flight but
for the last row, one run each; five planes against each chunk's box, meshes only):

| Average per frame | off | on |
|---|---|---|
| frame, mean | 0.89 ms | 0.42 ms |
| frame, 99th percentile | 1.16 ms | 0.71 ms |
| `render.scene` | 0.106 ms | 0.082 ms |
| chunks drawn | 750 | 227 |
| triangles | 1 573 000 | 478 000 |
| frame, mean, vertical flight | 0.52 ms | 0.34 ms |

Out of scope:
- Chunks hidden behind others (occlusion culling): not on the roadmap yet.
- Culling on the GPU: with multi-draw indirect rendering (phase 2, no number yet).
- Views other than the camera's, such as shadow maps: phase 3 (see "Kept open").
- A tree over the chunks: 750 boxes are tested in less time than their draws
  took. Level of detail (phase 2) brings many more chunks and decides again.
- Drawing the outline of the frozen view.

Defaults taken without asking:
- Culling is done in `hive-render`, not by leaving chunks out of the scene: a
  chunk the scene lacks loses its buffers, and would be uploaded again each time
  the camera turned back.
- Culled chunks are still uploaded when they change, so turning never shows an
  old mesh or a gap, nor uploads anything.
- Both kinds of chunk geometry are culled. Loose cubes, boxes and the
  crosshair are not: they are a handful, in one draw call each.
- Chunk borders are not culled: with `frozen` they show where the chunks not
  drawn are.
- No `Setting` for games (ADR 0038): it does not change the picture, and
  `frozen` is a debug view.
- The label is `frustum culling` because the group `chunks` already has a
  drawing called `culling`, which is about faces between blocks.
- The panel grows by three rows, about 72 px. `sound` still fits its 1600 px;
  `saving` scrolls, hiding the last rows of its `Game` group, which is accepted:
  the scene is about the group `save`, above them. `SOUND_SIZE` stays.

## Design

Only `hive-render` (layer 3) learns to cull. `hive-diagnostics` (layer 0) gains
one reader, `hive` (layer 4) passes the setting on and reports averages, and the
sandbox gains a flag. No contract of ARCHITECTURE.md changes. Native and web run
the same code. Dependencies: none.

**`culling.rs`, a new private module of `hive-render`.**

```rust
/// One side of the view: a point is inside when `at · (p, 1) >= 0`.
struct Plane { at: Vec4, size: Vec4 }

pub(crate) struct Frustum { planes: [Plane; 5] }
impl Frustum {
    pub(crate) fn new(view_projection: &Mat4) -> Self;
    pub(crate) fn sees_chunk(&self, origin: [i64; 3], size: u32) -> bool;
}

pub(crate) struct Culler { mode: FrustumCulling, last: Option<Frustum> }
impl Culler {
    pub(crate) fn set_mode(&mut self, mode: FrustumCulling);
    /// The frustum to cull this frame with; `None` draws everything.
    pub(crate) fn frame(&mut self, view_projection: &Mat4) -> Option<Frustum>;
}
```

- **Planes.** With `x, y, z, w` the rows of the matrix, the planes are `w + x`,
  `w − x`, `w + y`, `w − y` and, for the near plane in reverse-Z, `w − z`. There
  is no far plane (ADR 0010). They are not normalized: only signs matter.
  `size` is `|w| + |row|`, the same sum with absolute values.
- **Test.** With `c` the middle of the box and `h` half its edge, in `f32`, a
  plane rejects the box when
  `at · (c, 1) + h (|at.x| + |at.y| + |at.z|) + slack < 0`, where
  `slack = 2⁻²⁰ × size · (|c| + h, 1)`. Any plane that rejects it culls it.
  The comparison is written so that a NaN draws the chunk.
- **Why the slack.** The GPU and this test both round. The error of either is a
  few times 2⁻²⁴ of the terms' absolute sum, and `size` keeps the terms that
  cancel in `w + x`; 2⁻²⁰ is 16 such roundings. It is under 0.001 blocks near
  the origin and a few blocks at 1000 km, where it costs a chunk or two.
- A box outside no single plane but outside the view (near its corners) is
  drawn. That is correct, only not the least.

**One matrix.** `draw_scene` computes `view_projection` once, gives it to
`Culler::frame` and to `CubePainter::prepare` (in place of the camera and the
target's size) for the uniform, so the test and the shader use the same bits.

**Painters.** `ChunkBuffer` and `MeshBuffer` gain `size: u32`, set at upload, and
`visible: bool`. `prepare` takes `Option<&Frustum>` and, after uploading and
freeing, sets `visible` on every stored chunk: it has something to draw and the
frustum, if there is one, sees it. `draw`, the count of triangles and the mesh
painter's buffer of origins all read `visible` and nothing else, so the fill,
the x-ray pass and `first_instance` cannot disagree. The draw order stays that of
the origins, so the picture is the same to the byte.

**`SceneChunk` promises more:** its geometry lies inside the box of `size` blocks
at `origin`, and `size` changes only with `version`. `hive`'s cache already does
both. The docs say that geometry outside the box disappears with it; nothing
checks it. Tests of `hive-render` whose cubes lie outside their chunk's box
(`mesh.rs`, the triangle gauge; perhaps others) get a box that holds them.

**The setting**, in `settings.rs`, public, shaped like `Wireframe` (`NAMES`,
`index`, `from_index` with the default for an index out of range):

```rust
pub enum FrustumCulling { #[default] On, Off, Frozen }
```

`RenderSettings::frustum_culling`, listed last by `visit` as the choice
`frustum culling` (`on`, `off`, `frozen`), applied by `apply_settings` of both
`Renderer` and `Offscreen`, which each own a `Culler`, passed in `Painters`.
`Culler::frame` keeps the frustum of every frame drawn `On` or `Off`; `Frozen`
keeps using the last one kept, or, with none, that of its own first frame.
Choosing `On` or `Off` lets go of it at once.

**Gauges**, set every frame: `render.chunks` (`RENDER_CHUNKS`), the chunks with
something to draw that were drawn, and `render.chunks_culled`
(`RENDER_CHUNKS_CULLED`), those that were not. An empty chunk is in neither, so
their sum does not depend on the camera. `render.triangles` counts what is drawn.

**Benchmark.** `Metrics::last_frame_gauges()` gives the gauges set in the newest
closed frame, as `last_frame()` does the timings. `BenchmarkReport` gains
`timings: Vec<(&'static str, Duration)>` and `gauges: Vec<(&'static str, f64)>`,
in name order: the sum over the frames counted divided by their number, so a frame
without the metric counts as zero. The metric `frame` is left out, as in
`SlowFrame::timings`. The report loses `Eq` for the `f64`. They are printed before
`slowest:`, under `average per frame:`, one a line, times with four decimals and
gauges with two. `BenchmarkRun` adds each frame up as it is counted.
`Benchmark::frustum_culling` is written into the render settings by
`App::measure`, next to vsync.

**Kept open.** A `Frustum` comes from any matrix, so the view through a portal,
or a moving structure (the camera's matrix times the structure's), needs no new
test, only its matrix. `visible` holds the answer for one view; whoever draws a
second one (shadows) keeps a list per view instead.

## 1. feat(hive): average every metric in the benchmark report
- Status: done
- Changes: `hive-diagnostics` (`metrics.rs`: `last_frame_gauges`), `hive`
  (`client/benchmark.rs`), `README.md` and ARCHITECTURE.md ("Benchmark").
- Tests: `last_frame_gauges` leaves out a gauge not set in the last frame. A run
  with known timings and gauges gives their averages, with a frame that lacks one
  counted as zero, the skipped ticks left out and `frame` absent. The report's text.
- Decisions:
  - The sums live in a private `Totals` (two `BTreeMap`s by name) beside
    `frames` in `BenchmarkRun`, which `BenchmarkReport::new` takes: the maps
    iterate in name order, and only `SlowFrame`s are kept per frame.
  - Timings are summed as `Duration` (saturating) and divided truncating to the
    nanosecond, as `TimingStats::mean` is; gauges are summed exactly in `u64`
    (saturating) and divided in `f64` at the end.
  - `last_frame` and `last_frame_gauges` share `Store::newest`: the same rule
    for both kinds of metric.
  - A line of the averages is `  <name> <value>`, times with ` ms`, as the list
    `slowest:` writes its timings; timings come first, then gauges, each in
    name order, since the unit tells them apart. The heading is written also
    when there is nothing under it, as `slowest:` is.

## 2. perf(render): draw only the chunks in view
- Status: done
- Changes: `hive-render` (`culling.rs` new; `settings.rs` with `On` and `Off`;
  `frame.rs`, `cube.rs`, `mesh.rs`, `scene.rs` docs, `metrics.rs`, `renderer.rs`,
  `offscreen.rs`, and `lib.rs`, whose docs say it does no culling);
  the docs of `DRAWN` in `hive`'s `client/map.rs` (a mesh to draw, seen or not);
  ARCHITECTURE.md ("The frame's passes"). The commit body has `--benchmark`
  before (step 1's commit) and after.
- Tests, pure: boxes in front, behind, beside, above, below, around the camera
  and across an edge; for many cameras (fields of view and aspects at their
  extremes included) and points from a fixed sequence, near the origin and at
  10⁶ blocks, a box holding a point that projects inside the clip volume is seen;
  negative origins; a NaN matrix culls nothing.
- Tests, GPU: a grid of chunks around the camera, with blocks in their corners,
  gives the same bytes `On` and `Off` from a full turn of directions, up and down
  included, for meshes, for cubes and with the x-ray, and some are culled each
  time. The gauges add up. A chunk that changes while out of view uploads in that
  frame, not in the one that sees it. The setting's index and its field on the
  panel.
- Decisions:
  - `Culler` has only `mode` in this step; `last` comes with `Frozen`, which
    uses it. `frame` already takes `&mut self`, as the design says, so that
    step 3 changes no caller.
  - `ChunkCounts` (drawn and culled, in `culling.rs`) holds the one rule for
    "drawn": `decide` returns it and counts it, so the two painters cannot count
    differently. Each painter keeps its own, set by `prepare`, and `frame.rs`
    adds the two.
  - `Frustum::new` and the slack are as in the design; the slack is the
    constant `SLACK`, written `1.0 / 1_048_576.0` to need no cast.
  - The GPU tests are in `culling.rs`, not in a painter's module, since they
    cover both painters. The grid is 3×3×3 chunks of 32 with a block in each of
    their eight corners (so a box culled wrongly loses pixels), seen at 128×128
    from off the middle of the middle chunk, every 30 degrees of yaw at five
    pitches. An empty chunk beside the grid pins that it is in neither gauge.
  - The test of points uses a linear congruential sequence (no new dependency),
    puts two points in three on the edges of the view, where rounding decides,
    and checks boxes of 1, 8 and 32 blocks, both the one of the grid and the one
    with the point on its upper faces. It asserts that over 20 000 points were
    inside, so that it cannot pass by testing nothing.
  - Test chunks whose cubes lay outside their box got one that holds them: the
    cube tests' chunk is now 128 blocks at (−64, −64, −64), for its longest row,
    and the cube chunk of the triangle gauge's test is at (−16, −16, −32).

## 3. feat(render): freeze the culled view
- Status: done
- Changes: `hive-render` (`settings.rs`, `culling.rs`), ARCHITECTURE.md.
- Tests: `Culler` keeps the last frustum when frozen after `On` and after `Off`,
  takes the first frame's when there is none, and lets go. On the GPU, frozen
  looking at one chunk and then turned to another, the second is not drawn,
  and `Off` draws it.
- Decisions:
  - `set_mode` lets go of the kept frustum only when the mode changes from
    `Frozen` to another. The client applies every render setting when any of
    them changes, so letting go on each `On` or `Off` would forget the last
    view on an unrelated change made just before freezing. Freezing again with
    no frame between takes that next frame's view.
  - A frame drawn `Off` builds its frustum only to keep it: five planes, not
    worth a second kind of state holding the matrix.
  - The frozen frustum is the matrix's, aspect ratio included, so resizing the
    window while frozen does not change what is drawn.
  - The GPU test freezes on the frame before, with one chunk ahead and one
    behind, and turns half a turn: it asserts the gauges and also that the
    picture is clear frozen and not clear `Off`.
  - `lib.rs` and the doc of `RenderSettings::frustum_culling`, which said the
    setting never changes the picture, now except `Frozen`.

## 4. feat(sandbox): fly the benchmark without culling
- Status: done
- Changes: `hive` (`FrustumCulling` re-exported as `Wireframe` is;
  `Benchmark::frustum_culling`; `Screenshot::frustum_culling`, applied like
  `wireframe`), `examples/sandbox` (`--benchmark [vertical] [--no-culling]`, in
  that order; the report's first line then ends in `, culling off`; every scene
  states `On`; module docs), `README.md` (the flag and the three choices),
  ARCHITECTURE.md ("Benchmark", "Screenshots", and the entry of the sandbox's
  flights, which describes `--benchmark`).
- Tests: the arguments, wrong orders and combinations included; the benchmark's
  spec with and without the flag; every scene culls; a screenshot's render
  settings and a benchmark's carry the choice they are given (without this, the
  next test could pass with the choice lost on the way); the scene `terrain` has
  the same bytes `On` and `Off`.
- Decisions:
  - `--benchmark`'s settings are set by `BenchmarkRun::set_render_settings`,
    which `App::measure` calls, and which now turns vsync off too: an `App`
    needs an event loop to be made, so the test that the choice is carried is
    of the run.
  - `Command::Benchmark` holds a `FrustumCulling`, not a flag: it goes as it is
    to the benchmark and to the report's heading (`report_heading`, a function
    so that a test reads the first line).
  - `--no-culling` is accepted only as the last word after `--benchmark` or
    `--benchmark vertical`; the message of a wrong line names both and their
    order. Alone it is an unknown argument of the window.
  - `every_scene_culls` and the comparison of `terrain` `On` and `Off` are
    tests of their own, not part of
    `the_scenes_carry_their_drawing_and_wireframe`, which lists only some
    scenes.
