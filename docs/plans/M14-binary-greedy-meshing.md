# Plan: M14 Binary greedy meshing

Status: Approved
ADRs: 0039, 0040, 0041 (builds on 0008, 0014, 0015, 0023, 0036)
Implementer model: sonnet
Base: 0516f2105918427550e37d502d658520d536e508
Goal: neighbouring faces that look the same become one rectangle, found 32
blocks at a time, with the GPU's time and the memory measured first.

You see:
The same terrain with about a third of the triangles, and large rectangles in
the wireframe. The panel's `drawing` gains `greedy` and now works in the terrain
too: switching between `greedy` and `culling` remeshes it from the centre
outwards while it stays on screen. Beside the triangles, the panel lists the time
the GPU takes for the scene and for the panel, and the memory of the blocks and
of the meshes. Agents check with `--screenshot wireframe`, `terrain`,
`mountains`, `editing` and `panel`, the second and the fourth with `--hosted`
too.

Done when:
- The recorded flight (`--benchmark`, development machine: RTX 3060, Vulkan,
  1080p) beats `--benchmark --mesher culling`, both of the final commit, by the
  medians of three runs each, taken in turns. The prototype's numbers are the
  targets' source:

  | average | culling | prototype | target |
  |---|---|---|---|
  | `render.triangles` | 477 843 | 170 756 | ≤ 200 000 |
  | `gpu.scene` | 0.200 ms | 0.106 ms | ≤ 0.14 ms |
  | bytes of mesh to draw | 114 MiB | 41 MiB | `render.chunks_kib` ≤ half of culling's |
  | mean frame | 0.54 ms | 0.45 ms | no longer than culling's |

- `cargo bench -p hive-mesh`, medians in µs (`checker` is the worst case, and
  `empty` an array of air):

  | chunk | culling | prototype | target |
  |---|---|---|---|
  | `terrain` | 262 | 90 | ≤ 130 |
  | `solid` | 360 | 41 | ≤ 100 |
  | `noise` | 1003 | 729 | ≤ 1003 |
  | `checker` | 986 | 1421 | ≤ 1600 |
  | `empty` | 12.6 | 35 | ≤ 50 |
  | `buried` | 0.007 | 0.007 | ≤ 1 |

- Cut into unit faces, a greedy mesh is exactly the culling mesh, each face
  once, on every chunk of the shared tests (test).
- Over 20 fixed views of hills at 320×180 the greedy mesh shows at most 2 holes,
  and at least 20 with the widening set to 0, so the test can fail (test, ADR
  0040). The prototype gave 0 and over 100, on the software adapter too.
- The reference images pass unchanged, as they did with the prototype.
- `scripts/check.sh` passes.
- Manual: the owner flies over the terrain on desktop and in a browser, turns
  the wireframe on, switches the mesher and sees no flickering dots; and looks
  whether the browser's panel lists `gpu.scene`.

Out of scope:
- The packed vertex, one shared index buffer, freeing the CPU's copy of a mesh
  after its upload: the next items of phase 2.
- Light and ambient occlusion: phase 3, by position (ADR 0039).
- Merging across chunks: a chunk's mesh stays its own.
- A benchmark in a browser: the Web Workers item of phase 2.
- Drawing relative to the camera, without which holes return 100 km from the
  origin: no milestone yet (ADRs 0010, 0040).
- The open issues: none makes this milestone's criteria unreliable. #28 (rare
  slow frames) touches the maximum, which is not a criterion here.

Defaults taken without asking:
- `greedy` is the default everywhere. `cubes` and `naive` stay limited to worlds
  of 8 chunks; a larger or streamed world draws them as `greedy`.
- Looks are compared, not ids: two blocks with the same color and texture on a
  face merge.
- The mesher and the GPU times are debug views, so no game setting reaches them
  (ADR 0038). `remesh every frame` still does not apply to a streamed world.
- Memory is shown in KiB, as gauges whose names end in `_kib`, so `Metrics`
  needs no units. It counts what the engine asked for, not what the allocator or
  the driver rounds it to.
- No new reference image: merged rectangles are checked exactly, on the mesh.

Intentions of the roadmap:
- *Structures that move, dimensions:* a mesh stays in its chunk's coordinates and
  the widening follows the face's own axes, so nothing assumes a grid aligned
  with the world.
- *Very large scales, no limit of height:* no world coordinate enters a mesh.

## Design

**`hive-diagnostics`**: no change but its docs ("no GPU timing": the renderer
does it).

**`hive-render`** (layer 3), `gpu_timer.rs`, ADR 0041. `Gpu::new` requests
`adapter.features() & TIMESTAMP_QUERY` and holds an `Option<GpuTimer>`: a query
set of 4 (start and end of the passes `scene` and `ui`), a resolve buffer and a
ring of 8 readback buffers. The passes get `timestamp_writes`; after them the
queries of the passes that were encoded are resolved and copied to a free slot,
and mapped after the submit. A frame with no free slot is not measured. Each
frame takes **at most one** finished slot, the oldest: two would be summed by
`Metrics::record`. A pair whose end is before its start is dropped; a failed map
frees its slot. In `Offscreen`, `render` first waits for the work of the render
before (`device.poll`), so that a panel screenshot, which renders four times,
always lists the times. In a window nothing polls: on native the submit runs the
callbacks of finished maps, on the web the browser does. Ticks become time by
`queue.get_timestamp_period()`. The queries are resolved as one range from 0, of
2 or 4, since a second one would have to start 256 bytes into the buffer. New metrics `GPU_SCENE` (`gpu.scene`) and `GPU_UI`
(`gpu.ui`). With no feature, one line in the log.

The gauge `RENDER_CHUNKS_KIB` (`render.chunks_kib`): the capacity of every
chunk's GPU buffers, cubes and meshes, drawn or not. A mesh that needs less than
half of its buffer gets a new one of its size, so that switching the mesher gives
the memory back; today a buffer never shrinks. An empty mesh drops its buffers.

The camera uniform grows from 64 to 80 bytes: the matrix, then a `vec4<f32>`
whose `x` is `2 * tan(fov_y / 2) / height`, the size of a pixel at distance 1,
from the same clamped `fov_y` as the matrix. `lines.wgsl` does not read it. In
`mesh.wgsl` and `cube.wgsl`, which must agree, `const WIDEN: f32 = 1.0 / 32.0`
(pixels) and

    clip = view_projection * vec4(corner, 1.0)
    wide = dir * max(clip.w, 0.0) * pixel * WIDEN
    position = clip + view_projection * vec4(wide, 0.0)

where `dir` is −1 or +1 along the face's `across` and `up` axes; `mesh.wgsl`
finds it from `vertex_index % 4` and the face, by the rule of `CORNERS` in
`hive-mesh`. The `uv` is that of the chunk-local position plus `wide` (over the
cube's size in `cube.wgsl`). `quad` is as before, and `edge_coverage` adds
`WIDEN` to `EDGE_INNER` and `EDGE_OUTER` for the four sides, not the diagonal:
without that the image `wireframe` fails, by 440 pixels against 288.

**`hive-world`** (layer 1). `Chunk::heap_bytes(&self) -> usize`: 0 for a chunk
stored as one block, 65 536 for an array.

**`hive-mesh`** (layer 2), `greedy.rs`:

```rust
pub struct BinaryGreedyMesher;                    // name "greedy"
impl ChunkMesh {
    /// A rectangle from the block at `cell`, `size` blocks along each axis,
    /// 1 along the face's own.
    pub fn push_rect(&mut self, cell: [u8; 3], size: [u8; 3], face: Face,
                     color: [f32; 3], texture: u32);
}
impl BlockTable { pub(crate) fn look(&self, id: BlockId, face: Face) -> u32; }
```

`push_quad` is `push_rect` of one block. `look` numbers the distinct pairs of color
bits and texture when the table is made; an id the table lacks has a number of
its own. The mesher, for a chunk not air and not buried:

1. Copies the ids as the culling mesher does, and builds one `u32` a row of 32
   blocks along x, for "not air" and for "opaque". No bit set: done.
2. Rearranges the rows so that each of the 32 layers across a face's axis is 32
   words. About 24 KiB on the stack.

   | face's axis | a bit is | a word is | from the rows |
   |---|---|---|---|
   | x | z | y | transposed, 32×32 bits |
   | y | x | z | as they are |
   | z | x | y | regrouped |

3. For each face and layer, visible = solid and not opaque in the next layer,
   one word at a time. The next layer of the last one is the neighbour chunk's
   border, read only where the layer has blocks (ADR 0023).
4. In each layer takes the lowest visible bit of the lowest word, grows over the
   next bits while they are set and the looks equal, then over the next words
   while the whole run matches, clears the rectangle and emits it. The order is
   faces as in `Face::ALL`, then layers, words and bits, all rising.

Unlike the culling mesher it has no special case for a solid chunk of one block:
the prototype takes 41 µs.

**`hive`** (layer 4). `ChunkDrawing::GreedyMesh`, the new default, listed last
(`greedy`), so the others keep their index. `ChunkDrawing::in_large_world(self)`
gives `CullingMesh` for itself and `GreedyMesh` for the rest; a world of more
than 8 chunks and a streamed one use it. The streamed cache keeps the drawing it
builds; when it changes, every chunk is looked at again, as after a reload that
changed a look (ADR 0036), and drawn with its old mesh until the new one arrives.
One at the edge that is no longer surrounded keeps the old mesh until it is
again, as after a reload: the picture is the same. In a world built in place a
new drawing starts from an empty mesh, so the old one's memory goes.
A job carries its drawing, and a result of another is dropped and its chunk
looked at again. Edits meshed in the frame use the current one.

Gauges `memory.blocks_kib` (`heap_bytes` over the world's chunks, summed again
only when `World::version` changed; not the edits kept for chunks that left) and
`memory.meshes_kib` (the capacity of the cache's geometry on the CPU), recorded
by the chunk cache.

`Benchmark::chunk_drawing: ChunkDrawing`. `BenchmarkReport::gpu:
Vec<GpuAverage>` (`name`, `mean` over the frames that recorded it, `frames`); GPU
times are in neither `timings` nor `SlowFrame::timings`.

**`sandbox`**: `--benchmark [vertical] [--no-culling] [--mesher culling]`, and
the report's first line says so.

Native and web run the same code. Contracts of ARCHITECTURE.md: metrics (5) gains
the GPU's times; the others stay.

Dependencies: none new.

## 1. feat(render): time the passes on the GPU
- Status: done
- Changes: `hive-render` (`gpu_timer.rs`, `device.rs`, `frame.rs`, `metrics.rs`,
  `renderer.rs`, `offscreen.rs`, `lib.rs`; their docs that say "no optional
  features"), `hive` (`client/benchmark.rs`),
  `hive-diagnostics` docs; ARCHITECTURE.md (metrics, passes, benchmark).
- Tests: two `Offscreen` renders record `gpu.scene`, and `gpu.ui` only after a
  frame with a panel (on a device without the feature: neither, and the picture
  is the same); the ring gives results oldest first, one a frame, and skips when
  full, and ticks are multiplied by the period, tested without a GPU; the report averages GPU times over the frames that
  have them and keeps them out of the slowest.
- Decisions:
  - `encode_frame` takes `&mut Gpu` instead of `&Gpu`: it collects, begins and
    resolves on the timer the `Gpu` holds, and the passes borrow it immutably in
    between; the two targets call `GpuTimer::map` after their submit, the only
    part that must follow it.
  - The ring is a circular queue (`Ring`, apart from any GPU type, so that it is
    tested without one): only the oldest slot is ever taken, so a newer result
    that arrived first waits and the order holds. A failed map counts as the
    frame's one slot taken.
  - A slot's state is an `AtomicU8` the mapping callback sets: the callback may
    run on another thread, and nothing needs to wait on it.
  - A slot holds how many passes its frame encoded (1, or 2 with the panel);
    the scene is pass 0 and the UI pass 1, so what is resolved is a prefix.
  - Ticks become whole nanoseconds, rounded.
  - A failed wait, or a failed map or read, is only logged at debug level: the
    measurement must not stop a frame, and a lost device has its own check.
  - `Offscreen` waits only when it has a timer.
  - The benchmark tells a GPU time by the prefix `gpu.` of its name, not by a
    list, so that the passes of phase 3 need no change there. `GpuAverage::frames`
    is a `usize` like `BenchmarkReport::frames`. The text lists them after the
    gauges, under `average on the GPU:`, with the frames of each, and leaves the
    block out when there are none. Those recorded in counted frames are averaged,
    though the first may measure skipped ones: a few among thousands.
  - The test without the feature drops the `Offscreen`'s timer, which is all
    that differs on an adapter without it; the tests that expect times expect
    none on such an adapter.
  - Chosen by the owner, on the implementer's question: a panel screenshot
    renders four times, not three (`PANEL_RENDERS`). egui's first run of a new
    window draws nothing, so the first UI pass is the second render's, and its
    time, recorded by the third, only reaches the panel of the fourth.

## 2. feat(hive): show the memory of the blocks and the meshes
- Status: done
- Changes: `hive-world` (`chunk.rs`), `hive-render` (`cube.rs`, `mesh.rs`,
  `ui.rs`, `metrics.rs`, `frame.rs`), `hive` (`client/chunks.rs`,
  `client/chunks/streamed.rs`, `client/panel.rs`); ARCHITECTURE.md.
- Tests: a uniform chunk has 0 bytes, one with a block changed 65 536; the
  gauges follow a chunk edited, replaced and removed; the GPU gauge falls when a
  chunk leaves the scene, when its mesh shrinks to under half and when it empties. The commit body has the flight's report with every new
  number: the baseline of phase 2.
- Decisions:
  - `GrowBuffer` gains `fit` (reserve, and shrink to the exact size when less
    than half is needed) and `capacity`; only chunk meshes call `fit`, so the
    other users of the buffer keep theirs, a chunk of cubes included, as the
    Design asks it of meshes only. The vertex and the index buffer are fitted
    each on its own; exactly half is kept. A buffer that grows again goes to the
    next power of two, as before.
  - `render.chunks_kib` sums both painters' chunk buffers every frame, one pass
    over the chunks, as `render.triangles` does; the loose cubes, origins,
    lines, textures and UI are not chunks' buffers and are not in it.
  - The KiB of the three gauges are rounded up, so that something held never
    reads 0.
  - `Chunk::heap_bytes` follows the stored form: an array of equal ids is 65 536.
  - The two `memory.*` names are in `client/panel.rs`, beside `chunks` and the
    other gauges of the client.
  - The cache sets `memory.*` in the in-place update and in the streamed one's
    record (so `finish` too), not in `update`, so that the tests of the in-place
    way need no `WorldState`; the time is part of `chunks`.
  - `memory.meshes_kib` sums the entries on every call, cubes' instances
    included; jobs' meshes not taken yet are not in it.
  - The test of a smaller mesh reusing its buffers now shrinks 3 blocks to 2,
    not 1, which would replace them.
- Baseline:

  `--benchmark` in release on this step's code (culling mesh), RTX 3060, Vulkan,
  driver 621.40, one run.

  ```text
  flight: recorded
  frames: 109717
  mean: 0.55 ms
  median: 0.52 ms
  99th percentile: 0.86 ms
  maximum: 6.49 ms
  over 16.70 ms: 0
  average per frame:
    audio 0.0039 ms
    chunks 0.0168 ms
    frame.work 0.5068 ms
    jobs 0.0001 ms
    mesh 0.0131 ms
    present 0.0007 ms
    render 0.4550 ms
    render.acquire 0.1564 ms
    render.scene 0.0980 ms
    render.submit 0.1085 ms
    sim 0.0021 ms
    worldgen 0.0141 ms
    audio.voice 0.00
    audio.voices 0.00
    jobs.in_flight 25.55
    memory.blocks_kib 55847.37
    memory.meshes_kib 160371.63
    mesh.chunks 0.05
    render.chunk_uploads 0.03
    render.chunks 227.30
    render.chunks_culled 523.34
    render.chunks_kib 116856.87
    render.triangles 477826.48
    sim.ticks 0.02
    worldgen.chunks 0.43
  average on the GPU:
    gpu.scene 0.1992 ms over 109717 frames
  slowest:
    6.49 ms at tick 620: frame.work 6.45 ms, render 6.40 ms, render.acquire 5.98 ms, render.submit 0.15 ms, render.scene 0.13 ms, chunks 0.01 ms, audio 0.00 ms, present 0.00 ms, jobs 0.00 ms
    5.32 ms at tick 907: frame.work 5.28 ms, render 5.22 ms, render.acquire 4.87 ms, render.submit 0.12 ms, render.scene 0.12 ms, chunks 0.03 ms, audio 0.00 ms, present 0.00 ms, jobs 0.00 ms
    4.59 ms at tick 1012: frame.work 4.54 ms, chunks 2.66 ms, sim 1.09 ms, render 0.72 ms, render.scene 0.39 ms, render.submit 0.18 ms, render.acquire 0.02 ms, audio 0.00 ms, present 0.00 ms, jobs 0.00 ms
    4.14 ms at tick 1425: worldgen 6.18 ms, frame.work 4.05 ms, sim 1.59 ms, render 1.22 ms, chunks 1.17 ms, render.scene 0.52 ms, render.submit 0.35 ms, render.acquire 0.05 ms, audio 0.00 ms, present 0.00 ms, jobs 0.00 ms
    3.52 ms at tick 1032: worldgen 8.41 ms, frame.work 3.46 ms, sim 1.44 ms, render 1.01 ms, chunks 0.95 ms, render.scene 0.52 ms, render.submit 0.22 ms, render.acquire 0.02 ms, audio 0.00 ms, present 0.00 ms, jobs 0.00 ms
  ```

## 3. feat(mesh): add the binary greedy mesher
- Status: done
- Changes: `hive-mesh` (`greedy.rs`, `mesh.rs`, `table.rs`, `culling.rs` if a
  helper is shared, `lib.rs`), `tests/meshers.rs`, `benches/meshers.rs`;
  ARCHITECTURE.md (swappable implementations).
- Tests: the shared suite, its checks of one-block quads kept for the other two;
  the greedy mesh cut into unit faces equals the culling mesh on noise of several
  blocks with all six neighbours, on the checkerboard and on chunks of one block;
  a full chunk is 6 rectangles; a floor of two looks splits between them; two
  blocks with one look merge, and only on the faces where it is the same; a
  non-opaque block keeps the faces inside; `push_rect` keeps the corner order for
  each face. Benchmark numbers in the commit body.
- Decisions:
  - `culling.rs` shares `copy_ids` (the copy of the ids, moved out of its
    `mesh`), `neighbour_hides`, `SIDE` and `STRIDE` with `greedy.rs`: one copy
    of the storage order and of the border rule.
  - `push_quad` keeps its body and `push_rect` has one of its own, the same
    with the size in it, instead of one calling the other: with one body shared,
    the culling mesher was up to 20% slower on a full chunk (428 for 361 µs),
    and `push_rect` calling `push_quad` and moving the corners put the greedy
    mesher past its target on `checker` (1733 µs). A test holds `push_quad`
    equal to `push_rect` of one block.
  - The planes are three locals of 8 KiB (`Planes`: solid and opaque), not one
    array of 24 KiB, which clippy's `large_stack_arrays` refuses above 16 KiB.
    The y planes are the rows as built.
  - `cell(axis, layer, word, bit)` is the one place with the layout of the
    three axes; the same permutation turns (1, words, bits) into a rectangle's
    size, and the steps between bits and words in the ids come from it.
  - The transpose is the recursive swap of quarters (Hacker's Delight 7-3),
    with bit 0 as column 0, tested against its definition.
  - The neighbour's border is read block by block, only at the set bits of the
    last layer's solid blocks; a missing neighbour returns at once. A neighbour
    stored as one block has no shortcut.
  - Equal ids are one look without asking the table; other ids are compared by
    `BlockTable::look`. A rectangle takes the color and texture of its first
    block.
  - Looks are `u32`s numbered in the order first seen; every id the table lacks
    has `u32::MAX`, so unknown ids merge with each other (all are drawn magenta)
    and with no known block, a magenta one without texture included.
  - `push_rect` checks only, in a debug build, that the size is 1 along the
    face's axis; a zero size or one past the chunk is not checked, as
    `push_quad` does not check its cell.
  - Tests: `mesh_of`, the suite's helper, also asserts that the greedy mesh cut
    into unit faces is the culling one, so that every chunk the suite meshes
    through it is checked, those of the culling rules included; the views the
    suite builds itself, with a table of their own, call that check too, as a
    case of unknown ids beside a known magenta block does. The cut checks each
    quad's corners and indices. Beside the noise block by block, noise in
    patches of 5×3×7 blocks makes rectangles that cross each other and reach the
    borders. No shared check had to be narrowed to the other two meshers: all
    hold for the greedy one on their chunks.
- Benchmark:

  `cargo bench -p hive-mesh`, development machine, medians in µs, one run of the
  finished code.

  | chunk | culling | greedy | prototype | target |
  |---|---|---|---|---|
  | `terrain` | 264 | 93.2 | 90 | ≤ 130 |
  | `solid` | 361 | 43.5 | 41 | ≤ 100 |
  | `noise` | 1009 | 693 | 729 | ≤ 1003 |
  | `checker` | 997 | 1544 | 1421 | ≤ 1600 |
  | `empty` | 17.3 | 25.9 | 35 | ≤ 50 |
  | `buried` | 0.0065 | 0.0073 | 0.007 | ≤ 1 |

  Every target of the greedy mesher is met. The commit before, on the same
  machine, gave `culling` 260 (`terrain`), 361 (`solid`), 994 (`noise`), 992
  (`checker`) and 12.8 (`empty`): within 2% but for `empty`, 4.5 µs slower. It
  stays so whether the copy of the ids is in the mesher or in `copy_ids`; the
  cause was not established. No target is on that number, and a real chunk of
  air is stored as one block and returns at once.

## 4. feat(render): widen block faces to close the seams
- Status: done
- Changes: `mesh.wgsl`, `cube.wgsl`, `cube.rs` (the uniform), `frame.rs`,
  `scene.rs` if the pixel size goes beside `view_projection`; `lib.rs`,
  ARCHITECTURE.md.
- Tests: holes over 20 fixed views as in "Done when" (the 0 through
  `reload_shader`), on hills of value noise built in the test, up to 36 blocks
  high with waves of 40 and 9 blocks, the culling mesh as the reference; the same
  count 9984 blocks from the origin, which guards ADR 0040's 10 km and not the
  choice of clip space; the pixel size for known fields of view and
  heights. The tests that compare cubes and meshes, here and in `hive`'s
  `client/screenshot.rs`, and the reference images pass with their tolerances
  untouched, as they did with the prototype: a failure is a bug here. If a
  reference image still fails, stop and show the owner.
- Decisions:
  - The uniform is a `CameraUniform` struct in `cube.rs`, which `frame.rs`
    builds and `CubePainter::prepare` takes in place of the matrix, so that
    the function gets no eighth argument; `CAMERA_BYTES` is its size.
  - `pixel_size` is in `scene.rs` beside `view_projection`, and both take the
    field of view through `sanitised_fov_y`, so that they cannot differ.
  - `cube.wgsl` divides the widening by `instance.size` for the `uv`, as the
    Design says, with no guard for a size of 0. Its corners are still moved
    outwards, so each face is a square 1/16 px wide, not a degenerate one: it
    may cover a pixel centre now and then, with an infinite or NaN `uv`. That is
    harmless (from the review).
  - The hole tests are a module of their own, `seam_tests.rs`, as they are of
    neither painter. The hills are 6x6 chunks (192 blocks: most of a view is
    ground, and a debug test meshes them in seconds) of one green block on a
    magenta clear, heights 4 to 36: value noise on an integer hash, 3/4 of it
    with a wave of 40 blocks and 1/4 of 9.
  - The 20 views: a full turn in steps of 18 degrees, from places a golden
    angle apart on a circle of 40 blocks around the middle, 42 to 63 blocks
    up, looking down by 14 to 43 degrees. They were written once and not tuned
    to the count.
  - Both meshes are drawn by the same shader, the reference unwidened too in
    the test with the widening at 0, so that silhouettes are compared like
    with like. Each test also checks that the reference shows both ground and
    sky, and one that the greedy mesh has under half the triangles.
  - The far views move the chunks and the camera 9984 blocks along both x and
    z, the stricter reading of "9984 blocks from the origin".
  - Measured, holes over the 20 views (RTX 3060 Vulkan / WARP, run once by
    forcing the fallback adapter):

    | widening | at the origin | 9984 blocks out |
    |---|---|---|
    | 1/32 px | 2 / 2 | 0 / 0 |
    | 0 | 56 / 55 | 72 / 75 |

    The count at the origin is at the limit of 2, not under it. Both pixels
    (on the RTX 3060) are on a silhouette against the sky, one in each of two
    views, not inside the ground.

## 5. feat(hive): choose the mesher in every world
- Status: done
- Changes: `hive` (`client/drawing.rs`, `client/chunks.rs`,
  `client/chunks/streamed.rs`, `client/panel.rs`, `client/debug.rs`,
  `client/screenshot.rs`); ARCHITECTURE.md. The default stays `culling`.
- Tests: a streamed world changes mesher with every chunk drawn all the while,
  and ends with the new one's mesh in every surrounded chunk; a job of the old mesher finishing late
  is dropped and its chunk meshed again; an edit uses the current mesher;
  `cubes` and `naive` become `greedy` in a large or streamed world and return in
  a small one; the panel's lines say so; the picture is that of the culling mesh
  within the suite's tolerance, textured or not, without the wireframe, which
  differs by design. The suite's `Shapes` alternates its blocks so that nothing
  merges: this test needs a world of large areas of one block, and checks that
  its wireframe does differ.
- Decisions:
  - `ChunkDrawing::mesher` (in `client/drawing.rs`) gives each drawing's mesher,
    so that the in-place way, the streamed jobs and the frame's edits choose it
    in one place. The streamed cache falls back to the greedy one for `cubes`,
    which `in_large_world` never gives, instead of panicking.
  - `only_culling` is renamed `is_large`, and `PanelData::only_culling`
    `large_world`: a large world no longer draws culling only.
  - The panel's lines are `over 8 chunks: cubes, naive drawn as greedy`, and for
    a streamed world two, `streamed world: cubes, naive drawn as greedy` and
    `streamed world: no remesh every frame`: one line would be far longer than
    the others.
    They are there whatever the choice, as the old ones were.
  - The streamed cache is told the drawing by `follow_drawing`, called by
    `update` and `finish` beside `follow_registry`, so that `update_streamed`
    keeps its arguments. A change uses the same `look_at_everything` as a
    changed look; a buried chunk then gets a new empty mesh with a new version.
  - In a world built in place the empty mesh replaces the old geometry when the
    drawing differs, which a test pins on `memory` (`naive` to `greedy`).
  - Tests: the streamed change goes `greedy`, `culling`, `cubes`, `culling`,
    `naive`, one job a frame. The picture's world is `Shapes` with
    `large_areas`: the same box in two halves of one block each, keeping the two
    inner holes and without the stripes of holes on top. `greedy` also joins the
    test of a texture's quadrants, and the in-place tests of the mesh modes.
  - No screenshot scene shows the streamed world's two lines: `streaming` is
    720 px tall and the panel's `chunks` group is below its edge. A test of
    `debug.rs` finds them by their start.

## 6. perf(hive): draw with the greedy mesher
- Status: done
- Changes: `hive` (the default; `client/benchmark.rs`, `client/app.rs`),
  `sandbox` (`desktop.rs`: the scenes but `xray`, `--mesher`), README.md,
  CLAUDE.md if its text on the scenes changes, ARCHITECTURE.md (crate map:
  `hive-mesh` optimized).
  Chosen by the owner after step 2: the scene `panel` becomes tall enough to show
  the panel's whole list, `render.triangles` and `render.chunks_kib` included;
  the panel itself stays as it is. CLAUDE.md's text on the scenes follows.
- Tests: the arguments parse, and refuse anything else; each scene states its
  drawing; the scene `terrain` is the same picture with both meshers within a
  stated tolerance. The commit body has both flights, three runs each, medians.
- Decisions:
  - The scene `panel` is 1280×960 (`PANEL_SIZE`): its list of timings and gauges
    ends some 830 px down, with room for a few metrics more, and a 4:3 view
    still shows the cube of the chosen block whole, which the 1600 of `sound`
    does not. The settings below the list scroll, as before.
  - `reload` takes the same size, being defined as the scene `panel` with a
    failed build. Its error stands above the list, so the list's end is below
    the edge there. `streaming` stays at 720, and `sound`, `saving` and `rooms`
    at 1600.
  - The test that `panel` differs from `chunk` renders `chunk` at 960 to compare
    them pixel by pixel; a new one pins that `panel` is `chunk` with the panel
    in the taller picture.
  - `--benchmark` takes its words in one order, `vertical`, `--no-culling`,
    `--mesher culling`, as strict as before; `--mesher` takes only `culling`,
    as the Design writes it. The report's first line ends in `, mesher culling`,
    after `, culling off` when both are asked for. The parsing moved to
    `parse_benchmark`, since each new option doubled the list of patterns.
  - `Benchmark::chunk_drawing` reaches the app as
    `BenchmarkRun::chunk_settings`, which `App::measure` assigns, so that it is
    tested without a window.
  - The terrain's two pictures may differ by more than 2 levels in at most 0.5%
    of the pixels, the tolerance of `hive`'s comparisons of drawing modes.
    Measured (RTX 3060, Vulkan): 511 of 921 600, 0.06%.
  - The streamed test of a change of mesher starts from `culling`, since its
    first change, to `greedy`, is no change from the new default.
  - The test of every scene's drawing now goes through all of them, `rooms`,
    `reload`, `editing` and `collision` included.
  - CLAUDE.md's text on the scenes gives the size of `panel`, as the step asks.
- Benchmark:

  `--benchmark` against `--benchmark --mesher culling`, release, the finished
  code of this step, RTX 3060, Vulkan, driver 621.40, 1080p, three runs each,
  taken in turns (greedy first). Medians, with the single runs in the order
  they were taken.

  | average | culling | greedy | target | met |
  |---|---|---|---|---|
  | `render.triangles` | 477 868 (477 844, 477 878, 477 868) | 170 752 (170 757, 170 740, 170 752) | ≤ 200 000 | yes |
  | `gpu.scene`, ms | 0.2021 (0.2015, 0.2021, 0.2023) | 0.1059 (0.1053, 0.1059, 0.1064) | ≤ 0.14 | yes |
  | `render.chunks_kib` | 116 851 (116 860, 116 851, 116 847) | 41 706 (41 705, 41 707, 41 706) | ≤ half of culling's (58 426) | yes, 36% |
  | mean frame, ms | 0.55 (0.55, 0.55, 0.55) | 0.45 (0.45, 0.45, 0.45) | no longer than culling's | yes |

  Also, medians: frames 108 479 and 132 827; 99th percentile 0.87 and 0.77 ms;
  `memory.meshes_kib` 160 361 and 60 895; `mesh` 0.0130 and 0.0048 ms;
  `memory.blocks_kib` 55 843 and 55 841. No frame of the six runs was over
  16.7 ms.
