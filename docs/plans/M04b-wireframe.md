# Plan: M4b Wireframe

Status: Approved
ADRs: none (builds on 0014)
Implementer model: sonnet
Base: e9a43d2
Goal: the edges of every triangle drawn over the faces, in every chunk
drawing mode, with an x-ray view that also shows the edges of hidden faces.

You see:
The panel's `render` group gains a `wireframe` choice: `off`, `on`,
`x-ray`. `on` draws the edges of every visible triangle as black lines on
its face: loose cubes, instanced chunk cubes, naive and culling meshes.
`x-ray` adds the edges of the faces hidden behind others, in grey, so
switching the `chunks` mode shows the geometry each one makes: the naive
mesh's faces between blocks appear, the culling mesh's do not. (`on`
alone draws naive and culling alike, since their visible triangles are
the same; the roadmap's "switching between them live" is `x-ray`'s, and
the roadmap line needs no change.) Agents
check it with `--screenshot wireframe` (culling mesh, `on`) and
`--screenshot xray` (naive mesh, `x-ray`), both with the borders on.

Done when:
- The reference images `tests/golden/wireframe.png` and
  `tests/golden/wireframe_xray.png`, accepted by the owner.
- With the wireframe `off`, every existing reference image (`lit_cube`,
  `chunk_borders`) and M4a's three-mode screenshot test still pass: the
  fill pipelines have M4a's state and fragment output (their vertex output
  gains the quad coordinate, unused by `fs_main`; no performance claim is
  made, so no number is recorded).
- With `on`, the three drawing modes give the same picture (a screenshot
  test, as M4a's): the visible triangles are the same, so their edges are.
- With `x-ray`, cubes and the naive mesh give the same picture and the
  culling mesh draws fewer grey pixels (a screenshot test).
- `scripts/check.sh` passes, including the wasm build.
- `--screenshot wireframe` and `--screenshot xray` show the sandbox's chunk
  as described above.
- Manual: the owner switches the wireframe through its three values in
  each of the three modes, on desktop and in a browser, and sees unbroken
  edges on faces seen at a grazing angle, and the naive mesh's inner faces
  in `x-ray` only.

Out of scope:
- Lines wider than about 1 px, colors per mode: when a
  game needs them (M8's block outline at the earliest, which is drawn
  geometry, not this debug view).
- Wireframe of the chunk borders (lines already) or of the egui pass.
- Non-quad meshes (block models): the edges rely on M4a's quad invariant;
  the milestone that breaks it changes this too.
- Counting the x-ray pass in `render.triangles`: the gauge stays "triangles
  the fill draws", so a wireframe does not change the number compared.

Defaults taken without asking:
- Visible edges black; hidden edges in `x-ray` mid grey (linear 0.35).
  Where a hidden edge lies on a visible one the black one shows (the bias
  below); where a hidden edge crosses a visible one at another depth, the
  grey crosses over the black for a pixel or two. Accepted in a debug
  view: keeping black on top would need a third draw of the geometry.
  Default `off` in every build profile: a debug view turned on by hand.
- Edge width and softness: for each of the five edges, `d` is the
  fragment's distance to it in quad units (`min(u, 1 - u)`, `min(v, 1 - v)`,
  `abs(u - v)`) and `w = max(fwidthFine(x), 1e-6)` of the quantity it was
  measured on (`u`, `v` or `u - v`): `fwidthFine` is named, not plain
  `fwidth`, whose coarse or fine choice is the adapter's, and the floor
  keeps `smoothstep`'s edges apart on a face seen edge-on. The edge covers
  the fragment by `1 - smoothstep(0.5 * w, 1.5 * w, d)`, the largest of
  the five; nothing is divided by a derivative. `fs_wireframe` mixes black
  into its lit color by that coverage; `fs_xray` outputs grey with the
  coverage as alpha and `discard`s below 1/255, and the x-ray pipeline
  blends (`ALPHA_BLENDING`), so its border is soft too (two hidden edges
  over one pixel blend twice: harmless). An edge shared by two
  faces is then about 2 px wide and a silhouette 1 px, and its border is
  shaded over one pixel rather than cut, so an adapter that rounds a
  derivative differently changes a pixel's shade by a little instead of
  flipping it from face to black. The step may tune the two factors by
  looking at the picture and records them in `Decisions`; the reference
  image pins them.
- The x-ray pass draws back faces too (no culling): "every triangle" means
  every one the mesher made, including the far side of the shape.
- The x-ray pass carries a small slope-scaled depth bias towards the
  camera (positive in reverse-Z), so that a hidden face's edge lying
  exactly on a visible edge loses the `Less` test and the black edge stays
  black. The fill never has a bias. Values tuned and recorded as above.
- Draw order in the scene pass: the fill (cubes, then meshes), then the
  x-ray pass (cubes, then meshes) when it is on, then the chunk borders
  (`Always`, as in M3), so the borders stay on top and unchanged.

## Design

**How an edge is drawn.** In the fill's own fragment shader, not as line
geometry: each vertex carries its corner's quad coordinate `(u, v)` in
`{0, 1}²`, and a fragment near `u = 0`, `u = 1`, `v = 0`, `v = 1` or the
diagonal `u = v`, measured in pixels (Defaults: edge width), takes the
edge color. Faces keep exactly the depth they have with the wireframe
off, so there is no bias in the fill, no dashed line at a grazing angle
and no extra draw for `on`. WebGPU computes derivatives only in uniform
control flow: `fwidthFine` is taken before any `discard` or branch on the
fragment's data.

- Cubes (`cube.wgsl`): `(u, v)` from the corner the vertex shader already
  computes, `((step_across + 1) / 2, (step_up + 1) / 2)`. Its triangles
  share the diagonal `(−,−)`–`(+,+)`, so `u = v`.
- Meshes (`mesh.wgsl`): `@builtin(vertex_index)`, which in an indexed draw
  is the vertex's number; with `base_vertex` 0 (as `mesh.rs` draws) and
  M4a's quad invariant (`ChunkMesh`: 4 consecutive vertices a quad, corners
  `(−,−) (+,−) (+,+) (−,+)`, triangles `0 1 2, 0 2 3`), corner
  `vertex_index % 4` is `(0,0) (1,0) (1,1) (0,1)` and the diagonal is again
  `u = v`. The docs of `ChunkMesh` already name M4b as relying on the
  pattern; `mesh.wgsl` and `mesh.rs` say so too, and that a draw's base
  vertex must stay a multiple of 4 (phase 2's multi-draw indirect, merging
  meshes into one buffer, has to keep it so).
- The edge test is one WGSL function, copied in both shaders as the light
  constants are, so cubes and meshes draw the same edges; the `on`
  three-mode test catches a drift.

**`hive-render`** (layer 3).

- `pub enum Wireframe { Off, On, XRay }` (`Default`: `Off`) and
  `RenderSettings::wireframe`, listed as the choice `wireframe` with
  options `off`, `on`, `x-ray`; an index out of range is `Off` (contract
  4). `RenderSettings` stays `Copy + Eq`.
- Three entry points per shader: `fs_main` (the lit color, as in M4a),
  `fs_wireframe` (the lit color, black on an edge) and `fs_xray` (grey on
  an edge with its coverage as alpha, `discard` elsewhere). The lighting moves into one function,
  `shade(normal, color) -> vec3<f32>`, that both lit entries call; the
  reload tests of `shaders.rs` that edit `fs_main`'s last line, and the
  shade mirror of `a_cube_has_the_shade_the_shader_gives` if it quotes the
  shader, follow the new text in step 1.
- Three pipelines per painter (cube, mesh), all built at creation by the
  one constructor per kind that `Renderer` and `Offscreen` share: fill
  (M4a's state, `fs_main`), edged fill (`fs_wireframe`, same state
  otherwise), and x-ray (`fs_xray`, depth `Less` without writes, no
  culling, alpha blending, the bias above). Which draws: `Off` the fill; `On` the edged
  fill; `XRay` the edged fill, then the x-ray pass. Switching the setting
  builds nothing.
- The x-ray pass draws what the fill drew, with the same buffers and the
  same instance of each chunk: `paint` and `paint_xray` share one private
  function that takes the pipeline and walks the chunks (for meshes, the
  `first_instance` mapping that counts only chunks with indices), so the
  two passes cannot disagree on what a chunk is.
- Hot reload: a reload of `cube` or `mesh` builds that shader's three
  pipelines inside one error scope and swaps all or none, so a source
  missing `fs_xray` is refused and the old shader keeps drawing.
- `Renderer::apply_settings` and `Offscreen::apply_settings` honour
  `wireframe`, as they do `chunk_borders`. `frame.rs` adds the x-ray pass
  between the fill and the borders.

**`hive`** (layer 4). Re-exports `hive_render::Wireframe` (client
feature). `Screenshot` gains `wireframe: Wireframe`, applied to its
`Offscreen` with the rest of the settings, so a picture does not depend on
the panel's state.

**`examples/sandbox`** (layer 5): scenes `wireframe` and `xray`. Their
names are those of the reference images' feature, but the two do not
mix: reference images are small synthetic scenes of `hive-render`'s tests
(`tests/golden/`), sandbox scenes the sandbox's chunk at 1280×720
(`target/screenshots/`), as `chunk_borders` and `chunk` already are.

Reference images and adapters: the gate's GPU tests run on whatever
adapter the machine has (hardware, else WARP or lavapipe). Each step that
adds a reference image runs its test on the hardware adapter and on the
software one where the machine has both, and records in `Decisions` how
many pixels differ between them beyond the tolerance of `test_support.rs`
(3 levels, 1 pixel in 200). If that is over the budget, the step widens
the soft edge (Defaults) before the owner sees the image; it does not
change the tolerance, which every reference image shares.

Native and web: no difference; `fwidthFine`, `discard`, blending, `vertex_index` in
indexed draws and depth bias on triangle pipelines are core WebGPU.

Dependencies: none.

## 1. feat(render): draw the edges of every visible triangle
- Status: done
- Changes: `settings.rs` (`Wireframe` with `Off` and `On`, the choice
  `wireframe`), `cube.wgsl` and `mesh.wgsl` (quad coordinate, the edge
  function, `fs_wireframe`), the fill-with-edges pipelines of `cube.rs` and
  `mesh.rs`, `shaders.rs` (reload of both pipelines), `lib.rs`
  (`Wireframe`, `//!` docs); ARCHITECTURE.md (the scene pass);
  `tests/golden/wireframe.png`.
- Reference image, as M3 did with `chunk_borders`: the new test fails and
  writes `tests/golden/wireframe.new.png`; the implementer stops there
  with everything else of the step passing, and the main session shows the
  image to the owner. Only after the owner accepts it does the main session
  move it into place (CLAUDE.md); then the gate passes, the step is
  reviewed and committed with the image, and the build goes on. If the
  owner refuses it, the implementer fixes the drawing and the image is
  written again.
- Tests: the settings list `vsync`, `chunk borders` (toggles) and the
  choice `wireframe` (`off`, `on`), and an index out of range is `Off`;
  with `off` the existing reference images pass; reference image
  `wireframe` (320×180, an oblique camera as in M4a's mesh tests: one
  loose cube and a small culled mesh of an L of blocks, one face at a
  grazing angle); a one-block mesh and a cube of the
  same block draw the same pixels with `on`; a pixel on a quad's diagonal
  is black and the middle of a triangle is the face's shade; a bad
  `cube.wgsl` or `mesh.wgsl` edit (one missing `fs_wireframe`) is refused
  and both pipelines keep drawing.
- Decisions:
  - `Wireframe` lives in `settings.rs` beside `RenderSettings`, with
    `NAMES`, `index` and `from_index` as `pub(crate)` items, the pattern of
    `ChunkDrawing` in `hive`; `from_index` maps anything out of range to `Off`
    (contract 4). Step 2 adds `XRay` as a third arm of each.
  - The pair of pipelines per painter is one `Pipelines { fill, edged }` struct
    in `cube.rs`, used by `mesh.rs` too (it already imports `plan_chunks`
    from there), with `fill_for(wireframe)` choosing: switching the setting
    builds nothing and step 2 adds `xray` and an arm. `build_pipeline` and
    `set_pipeline` became `build_pipelines` and `set_pipelines`, so the one
    error scope of `shaders::checked` covers all of a shader's pipelines and a
    source missing `fs_wireframe` is refused whole.
  - Each painter keeps its own `wireframe` field, set by `set_wireframe` from
    `Renderer::apply_settings` and `Offscreen::apply_settings` (as
    `lines.set_enabled`), and `paint` picks the pipeline; `frame.rs` is
    unchanged in this step, since `paint` still draws the fill.
  - `create_pipeline` takes the label and the fragment entry point, so the fill
    and the edged pipeline cannot differ in state; `fs_xray` will be a third
    caller with its own state in step 2.
  - Quad coordinate as `@location(2) quad: vec2<f32>` of `VertexOutput`, with
    the default (perspective) interpolation, so it is linear on the face as
    seen; `normal` and `color` stay flat.
  - In `mesh.wgsl` `vs_main` takes `@builtin(vertex_index)` as a second
    parameter beside the `Vertex` struct; the corner is `index % 4u`.
    `mesh.rs` (module `//!` and a comment at the draw) and `mesh.wgsl` say
    that the base vertex must stay a multiple of 4.
  - `shade(normal, color)` and `edge_coverage(quad)` are copied in both
    shaders with their constants (`EDGE_INNER` 0.5, `EDGE_OUTER` 1.5,
    `MIN_WIDTH` 1e-6, `EDGE_COLOR` black); the three factors are the plan's
    Defaults, not tuned: the picture at 320x180 shows edges about 1 to 2 px,
    unbroken at the grazing top faces, so they stayed. `EDGE_COLOR` is a
    constant so a reload test can edit it.
  - `edge_coverage` takes every `fwidthFine` first and has no branch, so the
    derivatives are in uniform control flow; naga's validation (the gate's
    shader test) accepts it.
  - `fs_main` is `vec4(shade(...), 1.0)`; the reload tests that edited its last
    line follow the new text `return vec4<f32>(shade(in.normal, in.color), 1.0);`.
    `a_cube_has_the_shade_the_shader_gives` mirrors the constants, not the
    text, so it needed no change.
  - `test_support::set_wireframe(target, wireframe)` applies the setting with
    the borders off, like `try_offscreen`, so a test picture does not depend on
    the build profile.
  - Tests, where each lives: settings tests in `settings.rs` (the `Fields`
    visitor now records choices); the diagonal, side and triangle-middle test
    in `cube.rs`, on the +Z face of one cube straight ahead (a point must be
    dark, every channel under 64 where the face is about 160, in the 3x3
    around its pixel, because whether a pixel is black or nearly depends on how
    the point falls on the pixel grid; the plan says "black"); the cube against
    one-block-mesh test and the golden image in `mesh.rs`, which has
    `block_mesh` and `looking_at`; the two reload tests in `shaders.rs` (a
    missing `fs_wireframe` is refused and the picture with the wireframe on and
    off is unchanged, for both shaders; a valid source with a red `EDGE_COLOR`
    changes the edged pipeline).
  - The cube-against-mesh test with `on` takes M4a's tolerance of 1 level and
    also asserts that the wireframe only darkens (no channel lighter than with
    `off`) and that more than 20 pixels are black, so a picture with no edges
    cannot pass; the earlier test was refactored into a helper
    (`meshed_and_cube_pictures`) that both use.
  - The reference image `wireframe`: a loose blue cube and a culled mesh of an
    L of five blocks (arm of 3 along X, arm of 3 up, sharing the corner), in
    the same camera as the picture, low and to the right so the top faces of
    the arms are seen at a grazing angle (the camera is 0.7 above their top).
    The picture shows no edge between two blocks of the L. The mesh is drawn
    through the chunk path (`ChunkGeometry::Mesh`) and the cube loose.
  - Adapters: the picture was rendered on the default adapter and on the
    fallback (software) one by forcing `force_fallback_adapter` in a temporary
    edit of `offscreen.rs`, reverted. 51 684 of 57 600 pixels differ in some
    channel, none by more than 3: 0 pixels beyond the tolerance, against 288
    allowed. The soft edge was not widened.
  - The test only writes `tests/golden/wireframe.new.png`, as the step says;
    the gate fails on that test alone until the owner accepts the image.

## 2. feat(render): show the edges of hidden faces in an x-ray view
- Status: done
- Changes: `Wireframe::XRay` and the option `x-ray`; `fs_xray` in both
  shaders; the x-ray pipelines and `paint_xray`; `frame.rs` (the pass after
  the fill); reload of three pipelines per shader; `test_support.rs` (a
  mesh helper with `NaiveMesher`, beside `block_mesh`'s `CullingMesher`);
  ARCHITECTURE.md and the `//!` docs; `tests/golden/wireframe_xray.png`,
  accepted as in step 1.
- Tests: reference image `wireframe_xray` (320×180: a naive mesh of two
  blocks side by side, seen obliquely from above and the front, so the
  face between them and the far faces show grey edges through the front
  ones); a block behind another shows grey edges where it is hidden and
  black ones where it is not; a hidden edge lying on a visible edge stays
  black (the bias), and one crossing a visible edge at another depth may
  show grey (Defaults), which the test does not forbid; `render.triangles`
  is the same with `x-ray` as with `off`; a source missing `fs_xray` is
  refused.
- Decisions:
  - `Wireframe::XRay` is the third arm of `NAMES`, `index` and `from_index` in
    `settings.rs`: the option is `x-ray`, index 2, and 3 and up are `Off`.
  - `Pipelines` gains `xray`; `fill_for` maps `On` and `XRay` to `edged`, and
    each painter's `paint_xray` draws nothing unless its `wireframe` is `XRay`,
    so `frame.rs` calls both painters unconditionally after the fill and keeps no
    copy of the setting. `paint` and `paint_xray` call one private `draw` with
    the pipeline (the cube painter's loose cubes and chunks; the mesh painter's
    `first_instance` count), so the passes cannot disagree on a chunk.
  - `PipelineKind { Fill, XRay }` in `cube.rs` (used by `mesh.rs`) owns the
    primitive state, the depth test and the color target of each kind, so the
    two painters cannot differ in state. This moved the fill's state out of
    both `create_pipeline`s unchanged (cull back, `Greater`, writes, no blend,
    no bias); `create_pipeline` takes the kind beside the label and the fragment
    entry point.
  - The x-ray state: `Less` without writes, no culling, `ALPHA_BLENDING`, and a
    bias of constant 1 and slope scale 8 (clamp 0). The slope was tuned by the
    picture and by `a_hidden_edge_on_a_visible_one_leaves_it_black`: on a cube's
    silhouette (69 pixels from one corner view) 69 pixels stay grey with 0,
    37 with 1, 8 with 4, 2 with 6, 0 with 8; views that graze a face need more (6
    of 71 at 8, 0 at 16). 8 was kept because 16 also cuts more of the hidden
    edges that end at a silhouette. The constant 1 only guards the exact-depth
    case; it moves nothing measurable alone (1000 changed nothing). The values
    are `XRAY_BIAS_CONSTANT` and `XRAY_BIAS_SLOPE` in `cube.rs`, with that
    reasoning.
  - Hidden edges that end at a silhouette are cut short by the bias, by a few
    pixels, as the reference image shows; accepted, as the plan accepts the
    grey crossing over black.
  - `fs_xray` in both shaders: the grey `XRAY_COLOR` (linear 0.35, a constant so
    a reload can change it) with the coverage as alpha, `edge_coverage` first
    and the `discard` below `XRAY_MIN_COVERAGE` (1/255, one level of an 8-bit
    channel) after it, so the derivatives stay in uniform control flow; naga
    accepts it. Each shader has its own copy of the two constants, as of the
    others.
  - A reload builds all three pipelines in `build_pipelines`' one error scope,
    as step 1 arranged, so the test only needed the missing `fs_xray` case
    (cube and mesh) and a valid reload that swaps the x-ray pipeline (white
    `XRAY_COLOR` lightens the picture and darkens no channel).
  - `test_support::naive_block_mesh` and a private `mesh_of_blocks(mesher, ..)`
    that `block_mesh` now calls with `CullingMesher`; the mesher is a
    `&dyn Mesher`, as `hive` uses it.
  - Tests, where each lives: the settings ones in `settings.rs`; in `cube.rs`
    (loose cubes, 64x64): a cube behind another shows grey through the near
    cube's face beyond what the near cube's own far side shows (the picture
    with both against the near cube alone, in x-ray; none with `on`) and keeps
    its unhidden edge black; the silhouette test above (three views, at most
    1 pixel in 8 grey); the triangle gauge of cubes is 24 with `off`, `on` and
    `x-ray`; in `mesh.rs`: the reference image, an empty chunk between two in
    x-ray draws the picture of the scene without it (the instance mapping), the
    naive mesh of two touching blocks has more grey pixels than the culling
    one, and the gauge of a mesh is the same with `x-ray`; in `shaders.rs`: the
    two reload tests.
  - The test "a hidden edge on a visible one stays black" counts silhouette
    pixels (black in `on` with a clear-color neighbour) rather than all the
    black ones: the hidden edges that cross a visible one at another depth
    legitimately draw grey over it, which the plan accepts, and a cube seen
    along its diagonal puts the far corner's three edges almost on the near
    corner's. The first camera I tried was that, and measured 69 of 69 grey
    even with the bias; the three cameras kept are not.
  - The grey of the tests is the x-ray grey within 12 levels of the sRGB byte of
    linear 0.35 (160), in a scene of saturated red cubes (the lit faces are
    never grey); 12 absorbs an edge's coverage near 1 blended over the dark edge.
  - The reference image `wireframe_xray`: a naive mesh of two blocks side by
    side (12 quads) at (0..2, 0..1, 0..1), the camera at (2.7, 2.0, 3.0) looking
    at (1, 0.5, 0.5), which fills about a third of the picture (a first, farther
    camera drew it too small to read). It shows the black edges and diagonals
    of the three visible faces of each block, and grey edges and diagonals of
    the hidden faces, the one between the blocks included, through the front.
  - Adapters: the picture was rendered on the default (hardware) adapter and on
    the fallback (software) one by forcing `force_fallback_adapter` in a
    temporary edit of `offscreen.rs`, reverted. 53 959 of 57 600 pixels differ
    in some channel, none by more than 2: 0 pixels beyond the tolerance, against
    288 allowed. The soft edge was not widened.
  - The test only writes `tests/golden/wireframe_xray.new.png`; the gate fails
    on that test alone until the owner accepts the image.

## 3. feat(hive): let a screenshot draw the wireframe
- Status: done
- Changes: `client/screenshot.rs` (`Screenshot::wireframe`, applied to the
  `Offscreen`), the re-export of `Wireframe`; every `Screenshot` struct
  literal, which has no `Default`: the tests of `client/screenshot.rs` and
  the sandbox's `Scene::spec` (`Wireframe::Off` for its scenes);
  ARCHITECTURE.md (screenshots).
- Tests: with `on`, the three drawing modes give the same picture (M4a's
  test world and tolerance); with `x-ray`, cubes and the naive mesh give
  the same picture and the culling mesh has fewer grey pixels, a grey
  pixel being one whose three channels are within 3 levels of the sRGB
  encoding of linear 0.35 (the test world's block colors are saturated, so
  no lit face is that grey; the test asserts it on the `off` picture);
  with `on`
  the picture differs from `off` only where it is darker; the field, not
  the build profile or `RenderSettings::default`, decides.
- Decisions:
  - `Wireframe` is re-exported by `client.rs` (`pub use hive_render::Wireframe`,
    beside `ChunkDrawing`) and by `lib.rs` under the `client` feature, so a game
    names it as `hive::Wireframe` and `hive-render` stays out of its imports.
  - `Screenshot::wireframe` is applied in the one `RenderSettings` literal of
    `screenshot()` (beside `chunk_borders`, rest default), before the first
    `apply_settings`, so every render of a panel scene has it. That literal is
    also what the panel's `render` group edits, so the panel of a screenshot
    lists the `wireframe` choice at the spec's value.
  - The sandbox's `Scene::spec` states `Wireframe::Off` for its two scenes, as it
    states the borders and the drawing, so a change of the default does not
    change them; step 4 adds the scenes that turn it on. Only the import and the
    one field changed there.
  - Tests are in `client/screenshot.rs` and use `Shapes`, M4a's world, at
    320x180; the old three-mode test was split into helpers
    (`shoot_shapes`, `shapes_in_the_three_modes`, `assert_same_picture`, with M4a's
    tolerance of 2 levels and 288 pixels, its comment moved with it), so the
    `on` and `x-ray` tests compare with the same rule.
  - `on`: cubes, naive and culling give the same picture (0 pixels beyond the
    tolerance, and none differing at all on the default adapter), and it is not
    the `off` picture, so equal pictures are not equal for having no edges. A
    second test compares `on` with `off` for cubes and the culling mesh: no
    channel of any pixel is lighter (strict, no slack: the same vertices, the same
    fragment shade, the edge only mixes black in), and more than 500 pixels are
    darker (6 603 measured, both modes).
  - `x-ray`: cubes and the naive mesh give the same picture (0 pixels differ);
    the culling mesh has fewer grey pixels (4 799 against 6 356 for the naive
    mesh and the cubes). Bounds: the naive mesh above 200 grey pixels (so the
    comparison means something), the culling one under 90% of the naive one, the
    cubes within 5% of the naive one. The grey is sRGB 160 (linear 0.35 is
    0.6263 in sRGB), each channel within 3 levels as the step says; the test
    that no lit face is that grey checks the three modes with `off`, and the
    `on` picture too (visible edges are black), all 0.
  - "The field decides, not the build profile or `RenderSettings::default`":
    the default is `Off` in every profile, so the `off` pictures above and the
    `on` and `x-ray` ones differ by the field alone; no separate test was added.

## 4. feat(sandbox): add wireframe screenshot scenes
- Status: done
- Changes: sandbox scenes `wireframe` (`CullingMesh`, `Wireframe::On`,
  borders on) and `xray` (`NaiveMesh`, `Wireframe::XRay`, borders on) and
  the module docs; CLAUDE.md's list of screenshot scenes.
- The step opens `xray`: the naive mesh of the whole test chunk may be too
  dense to read at the start view. If so it records that in `Decisions`
  and asks the owner whether the scene switches to the culling mesh; the
  naive-against-culling comparison is step 3's test either way, so the
  agents need no picture of each.
- Tests: the command line accepts both names; their `Screenshot`s carry
  those settings, and the other scenes `Wireframe::Off`.
- Decisions:
  - The scenes are two more `Scene` variants, `Wireframe` and `XRay` (names
    `wireframe` and `xray`), and `Scene::spec` picks `chunk_drawing` and
    `wireframe` with a `match self` each, so a scene states both and none leans
    on a default; the borders stay on in all four. `Scene::ALL` has four.
  - Tests are in the sandbox's `tests`: the command-line test accepts the two
    names, the unknown-scene message test now checks that every scene name is
    listed, and `the_scenes_carry_their_drawing_and_wireframe` checks the three
    fields of the four specs (the plan's "carry those settings"). No GPU test was
    added: step 3 tests what each setting draws.
  - CLAUDE.md lists the two scenes; ARCHITECTURE.md's sandbox entry names the
    four; the `//!` of the sandbox says what each is.
  - The `xray` scene is too dense to read at the start view (looked at at
    1280x720): the floor alone is 1024 blocks of 2 px each, and the hidden
    edges of the floor's underside, the sides and the sphere's inner faces
    cover the shapes with a grey that hides the colors and the black edges;
    the sphere and the stairs are a grey mass with a black outline. The
    culling mesh was not compared in a picture. The owner chose to keep the
    scene as the plan says (naive mesh, `x-ray`): it shows that the view is on
    and draws hidden edges; reading it closely is the live panel's manual
    check, and the naive-against-culling comparison is step 3's test.
