# Plan: M15 Packed mesh format

Status: Approved
ADRs: 0042 (builds on 0014, 0023, 0036, 0039, 0040)
Implementer model: sonnet
Base: 09c6679
Goal: a face of a chunk mesh takes 8 bytes instead of 152, with one index buffer
shared by every chunk.

You see:
The same picture, with the panel's `render.chunks_kib` and `memory.meshes_kib`
about 19 times smaller. The wireframe, the x-ray and the live switch between
meshers work as before. Agents check with `--screenshot wireframe`, `xray`,
`terrain`, `editing` and `panel`, the third and the fourth with `--hosted` too.

Done when:
- The recorded flight (`--benchmark`, development machine: RTX 3060, Vulkan,
  1080p), the final commit against `Base:`, medians of three runs each, taken in
  turns. *Before* and *prototype* are one run each, but the culling `gpu.scene`
  before, which is M14's:

  | average | before | prototype | target |
  |---|---|---|---|
  | `render.chunks_kib` | 41 709 | 2 196 | ≤ 2 500 |
  | `memory.meshes_kib` | 60 898 | 3 206 | ≤ 3 500 |
  | `gpu.scene` | 0.1058 ms | 0.1047 ms | ≤ 0.112 ms |
  | `gpu.scene`, `--mesher culling` | 0.2021 ms | 0.1887 ms | ≤ 0.2021 ms |
  | mean frame | 0.45 ms | 0.45 ms | ≤ 0.46 ms |
  | 99th percentile | 0.78 ms | 0.76 ms | ≤ 0.85 ms |

- `cargo bench -p hive-mesh`, medians in µs (*before* is M14's; `buried` stays
  ≤ 1 for both):

  | chunk | greedy: before | prototype | target | culling: before | prototype | target |
  |---|---|---|---|---|---|---|
  | `terrain` | 93 | 74 | ≤ 85 | 261 | 223 | ≤ 261 |
  | `solid` | 41 | 40 | ≤ 45 | 363 | 371 | ≤ 400 |
  | `noise` | 696 | 486 | ≤ 600 | 1009 | 716 | ≤ 900 |
  | `checker` | 1552 | 922 | ≤ 1200 | 1016 | 441 | ≤ 700 |
  | `empty` | 26 | 25 | ≤ 30 | 17 | 18 | ≤ 20 |

- `--screenshot terrain` and `wireframe` give the same PNG, to the byte, as at
  `Base:`, on the same machine. The prototype's did.
- The reference images pass unchanged.
- `scripts/check.sh` passes, and so does `trunk build`.
- Manual: the owner flies over the terrain on desktop and in a browser, turns on
  the wireframe and the x-ray, switches the mesher, breaks and places blocks, and
  sees nothing out of place.

Out of scope:
- One buffer for all chunks and multi-draw indirect: their own item of phase 2.
- Freeing the CPU's copy of a mesh after its upload: no milestone yet; at 3 MiB
  it is no longer worth one.
- `CubeInstance` keeps its format: cubes are a debug drawing.
- Block models: a format of their own, no milestone yet (ADR 0042).
- The open issues but #48 (steps 1 and 3) and the first item of #16 (step 2). #28 (rare
  slow frames) touches the maximum, which is no criterion here. #47 (the seam
  test has no spare room) stays: corners land where they did, so its count should
  not move; if it does, that is a finding about this milestone.

Defaults taken without asking:
- A color is clamped to 0–1 and NaN is 0, with no message.
- Two blocks merge when they look the same after rounding: colors that round to
  the same 24 bits are one look, and an unknown id merges with a block that is
  plain magenta, as it is drawn.
- `render.chunks_kib` counts the shared index buffer too, so it is 64 with no
  chunk. The prototype's 2 196 leaves it out; the target has room for it.
- `UPLOAD_BYTES_PER_FRAME` stays 3 MiB. It took about 18 chunks a frame; now the
  64 jobs in flight are the limit, and the budget only stops extreme meshes. The
  prototype ran so, hence the target on the 99th percentile.
- The index buffer only grows: from 64 KiB, enough for 2 730 faces, to 8 MiB
  after a full naive chunk (4.5 MiB of indices, rounded to a power of two).

Intentions of the roadmap:
- *Structures that move, dimensions:* records are in the chunk's coordinates and
  say nothing of where it is; its origin stays apart, and can become a transform.
- *Virtual reality:* nothing in a mesh or its buffers depends on the camera.

## Design

**`hive-mesh`** (layer 2). `MeshVertex` goes.

```rust
/// How a face is drawn: the bits of ADR 0042 that are not its geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaceLook([u32; 2]);
impl FaceLook {
    pub fn new(color: [f32; 3], texture: u32) -> Self; // linear color
    pub fn color(self) -> [f32; 3];                     // linear, as drawn
    pub fn texture(self) -> u32;                        // or NO_TEXTURE
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, NoUninit)]
#[repr(C)]
pub struct MeshQuad([u32; 2]);                          // layout: ADR 0042
impl MeshQuad {
    pub fn new(cell: [u8; 3], size: [u8; 3], face: Face, look: FaceLook) -> Self;
    pub fn cell(self) -> [u8; 3];
    pub fn size(self) -> [u8; 3];
    pub fn face(self) -> Face;
    pub fn look(self) -> FaceLook;
    pub fn corners(self) -> [[u8; 3]; 4];               // order of `CORNERS`
}

pub struct ChunkMesh { pub quads: Vec<MeshQuad> }
impl ChunkMesh {
    pub fn push_quad(&mut self, cell: [u8; 3], face: Face, look: FaceLook);
    pub fn push_rect(&mut self, cell: [u8; 3], size: [u8; 3], face: Face, look: FaceLook);
}
```

`NoUninit`, not `Pod`: casting to bytes is all the upload needs, and a record
made of arbitrary bits could name a face 6. `new` panics in a debug build, and
says so under `# Panics`, unless each coordinate is under 32, the size 1 to 32
and 1 along the face's axis, and the rectangle inside the chunk. In a release
build it keeps the low 5 bits of each coordinate and of each size less 1
(wrapping), so a wrong value moves or resizes the face and never reaches another
field. A texture of 4095 or more is `NO_TEXTURE`. The invariant that quads are 4
vertices and 6 indices goes, held by the type; `quad_count`, `triangle_count`,
`is_empty` and `clear` stay.

`BlockTable` makes one `FaceLook` a face when it is built, so the sRGB encoding
(`powf`) is not in the meshing loop. `look(id, face)` returns it, replaces the
numbers of M14 in the comparison of the greedy mesher, and becomes public.
`color(id)` returns the rounded color, so that `cubes` draws what the meshes do.
`draws_alike_in` compares opacity and looks.

**`hive-render`** (layer 3), `mesh.rs`. Per chunk: a storage `GrowBuffer`, its
bind group (group 2, binding 0, read-only storage, vertex stage) and the number
of quads. `GrowBuffer::fit` returns whether it replaced the buffer: the group is
then made again. The painter has one index buffer, `u32`, made with 64 KiB and
grown by `reserve` when an uploaded mesh needs more. It is always filled for as
many whole quads as it holds (capacity / 24 bytes), when made and when grown, so
its capacity alone says which meshes it serves. The origins stay a vertex buffer
stepped by instance, now slot 0. A draw is `draw_indexed(0..6 * quads, 0, i..i +
1)`; its base vertex, 0, must stay a multiple of 4, as before.

`mesh.wgsl`: `@group(2) @binding(0) var<storage, read> quads: array<vec2<u32>>`.
`vs_main` takes the origin and `vertex_index`, unpacks the record and computes
the corner with the `across` and `up` it already derives; from there on it is
unchanged (the widening of ADR 0040, `uv`, `quad`). The color is decoded from
sRGB in the vertex shader with the exact curve (`pow`), as in Rust. In the
prototype this cost nothing that shows: 0.1889 ms with it and 0.1887 without,
with the culling mesher.

**`hive`** (layer 4): `heap_bytes` and `upload_bytes` count records; the docs of
`UPLOAD_BYTES_PER_FRAME` give the new numbers.

Native and web run the same code. The contracts of ARCHITECTURE.md do not change;
its text on the mesher, the scene pass, the wireframe and the textures does.

Dependencies: none new (`bytemuck` has `NoUninit` with the `derive` it uses).

## 1. chore(hive): tidy what the greedy meshing left
- Status: done
- Changes: the items of issue #48, but the lines of `hive-mesh/src/mesh.rs`,
  which step 3 rewrites.
- Tests: the panel's two lines of a streamed world checked in full;
  `App::measure` takes the benchmark's chunk and render settings, so
  `--mesher culling` cannot measure `greedy`.
- Decisions:
  - `App` takes a `SendEvent` (`Rc<dyn Fn(UserEvent)>`, in `client.rs`) instead
    of winit's `EventLoopProxy`: a proxy needs an event loop, which a test cannot
    make portably, so no test could call `App::measure`. `launch` wraps the
    proxy, and the "the loop ended" note moved there with the ignored error.
  - The test of `App::measure` asks for `culling` and `FrustumCulling::Off`,
    neither a default, so it fails if either line is lost.
  - The panel test checks each of the two lines whole, and that neither is there
    before the request.
  - The variable `culling` of the cache test is now `defaults`, which stays true
    if the default drawing changes again.
  - The re-wrap of `CLAUDE.md` (scenes `panel` and `reload`) is not done: an
    agent does not edit that file on another agent's word. Left to the owner,
    before #48 is closed.

## 2. feat(mesh): round a block's color to what a mesh can hold
- Status: done
- Changes: `hive-mesh` (`look.rs` with `FaceLook`, `table.rs`, `greedy.rs`,
  `lib.rs`, and the tests of `tests/meshers.rs` that compare exact colors), `hive`
  (the test of `streamed.rs` that looks for the bits of 0.25), `hive-world` (the
  docs of `BlockProperties::color`: clamped when drawn, in 256 steps);
  ARCHITECTURE.md. `push_quad`, `push_rect` and `MeshVertex` do not change yet.
  The commit body names the item of #16.
- Tests: every one of the 256 steps survives encoding and decoding; a linear
  color comes back within half a step; out of range and NaN are clamped; layers 0,
  255, 4094 and `NO_TEXTURE` survive; colors that round alike merge; an unknown id
  merges with plain magenta and with nothing else (the M14 test, changed).
- Decisions:
  - The item of #16 in this step is its first: `BlockProperties::color` accepts
    any value, NaN included. It is now clamped when drawn.
  - The sRGB curve is the exact one of IEC 61966-2-1 (linear part below
    0.003 130 8 and 0.040 45), which the WGSL of step 4 has to mirror.
  - `FaceLook` keeps its two words as ADR 0042 lays them out, geometry bits 0,
    so step 4 can put a record together by or-ing them.
  - The look of an unknown id is the constant `FaceLook::UNKNOWN`, written in
    bits since `powf` is not `const`; a test holds it to `FaceLook::new`.
  - `BlockTable` drops its `textures` field: `texture` reads the layer from the
    look, so there is one source. It keeps `colors`, decoded when built, so
    the meshing loop, which still takes floats until step 4, runs no `powf`.
  - The tests of the curve write it again in `f64`; "within half a step" is
    checked as the linear value lying between those half a step (0.501, for the
    last bits of `f32`) to each side of the stored one, over 10 001 values.
  - A test of `hive-render` (`texture_tests.rs`), not named by the step, changed
    too: it compares a hand-made cube with a mesh of the table exactly, so the
    cube now takes the rounded color, as the engine's cubes do.

## 3. perf(render): share one index buffer between the chunks
- Status: done
- Changes: `hive-mesh` (`ChunkMesh` loses `indices`; the pattern is documented as
  the renderer's; the last item of #48, so the commit body says `Closes #48`),
  `hive-render` (`mesh.rs`, `scene.rs`, `lib.rs`, the docs of `RENDER_CHUNKS_KIB`
  in `metrics.rs`, and `renderer.rs` and `offscreen.rs` if the painter needs the
  queue to fill the buffer), `hive` (`chunks.rs`, `streamed.rs`); ARCHITECTURE.md.
  The debug check at upload becomes "the vertices are a multiple of 4", with its
  `# Panics`, the docs of `SceneChunk` and its test.
- Tests: the pattern of the first quads; a chunk uploaded first is still drawn
  after a larger one grew the buffer; `render.chunks_kib` counts the buffer once;
  `render.triangles` as before. The mesher tests on indices go.
- Benchmark: the flight's `render.chunks_kib` and `gpu.scene`, one run before and
  after, in the commit body.
- Decisions:
  - The shared buffer is a type of its own in `hive-render`'s `mesh.rs`,
    `QuadIndices` (a `GrowBuffer`, filled when made and when `reserve` replaces
    it), so no other code can grow it and leave it empty. `MeshPainter::new`
    takes the queue to fill it, so `renderer.rs` and `offscreen.rs` pass it.
  - The indices of the whole capacity are built in a `Vec` and written in one
    call: it happens only on growth (at most 64 KiB to 8 MiB, a few times).
  - A chunk keeps its number of quads, not of indices: step 4 wants it so.
  - `is_well_formed` and its pure test go; the check is one `debug_assert!`
    in `upload_chunk`, held by the `should_panic` test.
  - `ChunkMesh::is_empty` looks at the vertices. `push_quad` and `push_rect`
    lose the `u32` panic: it was for the offsets of the indices.
  - The mesher test of counter-clockwise triangles stays, over the two
    triangles of each quad, and the one of the corners' order is renamed
    without the indices; `every_index_is_below_the_vertex_count` goes.
  - The growth test uploads 2 731 quads with the last one at a place of its own,
    so it fails if the new buffer is not filled past the old one's end.
  - The comment of `mesh.wgsl` about the indices, and the line of
    ARCHITECTURE.md on the upload budget ("vertices and indices"), changed
    though the step names neither: both had become false.
  - The numbers in the docs of `UPLOAD_BYTES_PER_FRAME` ("about 18 average
    chunks") are left for step 4, which the plan has rewrite them; a face is
    128 bytes until then.
  - Benchmark (recorded flight, RTX 3060, one run before and after):
    `render.chunks_kib` 41 704 to 35 188, `gpu.scene` 0.1054 to 0.1049 ms
    (`memory.meshes_kib` 60 894 to 51 284). A first run after had twelve stalls
    of up to 39 ms in `render.acquire` (p99 1.35 ms) and was repeated: the
    second had none (mean 0.45 ms, p99 0.75 ms, against 0.45 and 0.76 before).

## 4. perf(mesh): pack a face into 8 bytes
- Status: done
- Changes: `hive-mesh` (`mesh.rs`, the meshers, `lib.rs`, `tests/meshers.rs`,
  `benches/meshers.rs`), `hive-render` (`mesh.rs`, `mesh.wgsl`, `ui.rs` for
  `fit`, `scene.rs`, `lib.rs`, tests), `hive` (`chunks.rs`, `streamed.rs`);
  ARCHITECTURE.md. The check at upload goes, with its docs and its test: the type
  holds the invariant.
- Tests: `MeshQuad` is 8 bytes, and cell, size, face and look survive for every
  face at the ends of their ranges, with the bits of ADR 0042 pinned by one
  literal; `corners` agree with the rule `tests/meshers.rs` derives; the shared
  mesher tests hold, read through the accessors, "cut into unit faces a greedy
  mesh is the culling one" included. On the GPU: a rectangle of different sizes
  along each axis, up to the chunk's far corner, draws for every face the pixels
  of the cubes it covers, so Rust and WGSL agree on every field; with an array of
  256 layers, layer 255 shows its texture and an untextured face its color, so the
  shader reads the layer's high bits; a chunk whose mesh grows and then shrinks is
  drawn from its new buffer each time; the tests of meshes against cubes, of seams
  and of reference images pass unchanged.
- Benchmark: both tables of "Done when", in the commit body.
- Decisions:
  - `MeshQuad::new` holds the debug checks and calls a private `pack`, which
    does the bits: what a release build does with a wrong value is then tested
    in the debug build the tests run in.
  - `push_quad` is now `push_rect` of one block. The two bodies were apart
    because sharing one was up to 20% slower with four float vertices; with one
    record the culling mesher got faster all the same (table below).
  - The meshers ask `BlockTable::look` face by face. `BlockTable::color` and its
    decoded colors stay, for the cubes. `FaceLook` gains `words` and
    `from_words`, inside the crate, so only it knows where its bits lie.
  - `benches/meshers.rs` needed no change: it names no vertex.
  - A chunk's buffer and its bind group are one type, `QuadBuffer`, in
    `hive-render`'s `mesh.rs`, so neither is there without the other. The group
    binds the whole buffer, whose capacity is a multiple of 8 either way
    (the records' bytes, or a power of two over them).
  - `GrowBuffer::fit` is `#[must_use]`: ignoring the answer would draw from the
    old buffer. `reserve` ignores it, since no caller of it keeps a bind group.
  - The origins are the pipelines' only vertex buffer, now location 0 too.
  - The shader hands the 12-bit layer on as it is: 4095, none, is past the
    layers of any array (256 at most with the limits asked of the device), so
    the one test `texture < layers` still serves cubes' and meshes' faces alike.
  - The rectangle test looks at each face head on, from 4.5 blocks, at 128×128,
    so that only that face of the covered cubes shows, with a tolerance of one
    level. It fails with the two sizes swapped in the shader (94 levels), and
    the layer test fails with the high bits dropped.
  - The test of a mesh that grows replaced the one that only grew
    (`a_mesh_that_grows_past_its_buffers_draws_all_its_blocks`). The test of
    `render.chunks_kib` builds meshes of 1 536 and 128 records, since a few
    blocks no longer fill a KiB. The tests of the vertex attributes and of the
    check at upload went with what they tested.
  - ARCHITECTURE.md said the upload budget was 3 MB; it is 3 MiB.
  - Screenshots, release builds: `terrain`, `wireframe`, `xray` and `editing`
    are the same PNGs, to the byte, as at `Base:`, and so are `terrain` and
    `editing` with `--hosted`. `editing` hosted differs from native, at `Base:`
    as well. The panel reads `memory.meshes_kib` 32 (608 before) and
    `render.chunks_kib` 150 (409): its one chunk has 2 761 quads, 31 more than
    the first index buffer holds, so that is 128 KiB of it.
  - Recorded flight (RTX 3060, Vulkan, 1080p), medians of three runs each,
    `Base:` and this step in turns, none repeated or left out:

    | average | before | after | target |
    |---|---|---|---|
    | `render.chunks_kib` | 41 707 | 2 260 | ≤ 2 500 |
    | `memory.meshes_kib` | 60 896 | 3 206 | ≤ 3 500 |
    | `gpu.scene` | 0.1059 ms | 0.1047 ms | ≤ 0.112 ms |
    | `gpu.scene`, `--mesher culling` | 0.2020 ms | 0.1896 ms | ≤ 0.2021 ms |
    | mean frame | 0.45 ms | 0.45 ms | ≤ 0.46 ms |
    | 99th percentile | 0.77 ms | 0.75 ms | ≤ 0.85 ms |

    With culling: `render.chunks_kib` 116 852 to 6 215, `memory.meshes_kib`
    160 362 to 8 441, mean 0.55 to 0.54 ms, 99th percentile 0.86 to 0.85 ms.
  - `cargo bench -p hive-mesh`, one run each on the same machine, medians in µs
    (`buried` 0.007 for greedy and 0.006 for culling):

    | chunk | greedy: before | after | target | culling: before | after | target |
    |---|---|---|---|---|---|---|
    | `terrain` | 93 | 66 | ≤ 85 | 261 | 185 | ≤ 261 |
    | `solid` | 41 | 40 | ≤ 45 | 361 | 296 | ≤ 400 |
    | `noise` | 689 | 373 | ≤ 600 | 1011 | 663 | ≤ 900 |
    | `checker` | 1561 | 608 | ≤ 1200 | 1014 | 373 | ≤ 700 |
    | `empty` | 26 | 26 | ≤ 30 | 17 | 18 | ≤ 20 |
