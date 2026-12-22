# Plan: M5 Textured chunk

Status: Approved
ADRs: 0016, 0017 (builds on 0012, 0014)
Implementer model: sonnet
Base: 51293780570effee46ffa274168b150b91817cf9
Goal: blocks drawn with textures the game declares, one per face, from one
texture array.

You see:
The sandbox's chunk with 16×16 pixel-art textures: stone and dirt on the
floor, brick stairs, and a grass sphere whose blocks have a green top, a
grass-over-dirt side and a dirt bottom. All three `chunks` modes show them.
The panel's `render` group gains `textures`: off, the chunk has M4's flat
colors. On desktop, saving a texture's PNG changes the running picture.
Agents check with `--screenshot chunk`, `panel`, `wireframe` and `xray`.

Done when:
- The reference image `tests/golden/textured_blocks.png`, accepted by the
  owner, shows every face's texture upright and unmirrored.
- The four existing reference images pass unchanged: untextured blocks look as
  they did.
- With textures, the three chunk modes give the same picture (M4a's
  screenshot test, with a textured world).
- `MeshVertex` is still 32 bytes, and `mesh/culling/terrain` is under M4a's
  1 ms and at most 10% slower than at `Base:`; both numbers are in step 3's
  commit body.
- `scripts/check.sh` passes, including the wasm build, and the headless `hive`
  still depends on glam and `hive-world` only.
- Manual: the owner accepts the five textures; flies around the chunk on
  desktop and in a browser; edits a PNG while the desktop sandbox runs and
  sees it change; saves a broken PNG and sees the error on the panel with the
  old picture kept.

Out of scope:
- Transparent and cut-out textures (glass, leaves): need their own pass and
  order; a PNG with any alpha below 255 is refused, so no game relies on
  another meaning. No milestone has them yet: the owner places them, at the
  latest with phase 3's water.
- Textures on loose cubes (`Frame::cubes`): they stay flat-colored until a
  game needs them.
- Normal, roughness and emission maps: phase 3, PBR materials.
- Block models other than cubes, texture rotation or variation per block,
  animated textures: later, when a game needs them.
- Anisotropic filtering and filter quality levels: phase 3. Faces at a grazing
  angle blur in the distance until then.
- More than 256 textures (ADR 0016). Packing the vertex: phase 2.
- Moving the shaders to `hive-assets`: decided against (Design).

Defaults taken without asking:
- Filtering: nearest when magnified (crisp pixels), nearest within a mip level
  and linear between levels when minified. Mip levels are averaged in linear
  light, on the CPU, down to 1×1.
- A textured block does not use its `color`: the picture is shown as drawn.
  `color` stays the debug color, for blocks without textures and for
  `textures` off. No tint.
- `textures` is on by default in every build profile.
- PNGs of any color type and bit depth are accepted and converted to RGBA8;
  they are read as sRGB, whatever color profile the file names.
- One switch for all hot reload: `Config::shader_reload` becomes
  `Config::hot_reload`, with the same default (on in debug builds).
- The script that draws the textures is not committed: the PNGs are the source,
  to be edited by hand from then on.

## Design

**Orientation.** Seen from outside, a side face's texture has its top row
towards +Y. The top face is seen from above with −Z up in the picture, the
bottom from below with +Z up. With `u` to the right and `v` down:

| Face | +X | −X | +Y | −Y | +Z | −Z |
|---|---|---|---|---|---|---|
| u | −z | +z | +x | +x | +x | −x |
| v | −y | −y | +z | −z | −y | −y |

The vertex shader computes `(u, v)` from the position by this table; the
sampler repeats, so the whole and negative numbers it gives need no `fract`.
`mesh.wgsl` uses the chunk-local position, so a larger quad (greedy meshing)
will repeat its texture with no new vertex data. `cube.wgsl` uses the corner
in the unit cell. The quad coordinate of the wireframe is separate and
unchanged. ARCHITECTURE.md records the table.

**`hive-world`** (layer 1). `TextureId(u16)`, made only by a registry, with
`index()`. `BlockTextures { pos_x, neg_x, pos_y, neg_y, pos_z, neg_z:
TextureId }` with `all(id)`, `column(top, side, bottom)` and `by_face() ->
[TextureId; 6]` in `Face::ALL` order. `BlockProperties` gains
`textures: Option<BlockTextures>`. `RegistryBuilder::register_texture(name) ->
Result<TextureId, RegistryError>`, with ids from 0; `BlockRegistry` gives
`texture_name(id)` and `texture_count()`. New errors: `DuplicateTexture(name)`,
`TooManyTextures` (past `MAX_TEXTURES` = 256), and
`UnknownTexture(block name)` from `register` for an id this builder did not
give. `RegistryError`'s messages that say "block name" are reworded to fit a
texture too. It knows names, never pictures.

**`hive-assets`** (layer 1, new; depends on `png` only).

```rust
pub struct TextureImage { /* side, RGBA8 sRGB */ }
impl TextureImage {
    pub fn from_png(bytes: &[u8]) -> Result<Self, TextureError>;
    pub fn from_rgba8(side: u32, rgba: Vec<u8>) -> Result<Self, TextureError>;
}
pub struct TextureArray { /* side, one Vec<u8> per layer and mip level */ }
impl TextureArray {
    pub fn new(images: &[TextureImage]) -> Result<Self, TextureError>;
    pub fn replace(&mut self, layer: usize, image: &TextureImage) -> Result<(), TextureError>;
    // side(), layers(), mip_levels(), level(layer, mip) -> &[u8]
}
```

`TextureError`: `Decode(String)`, `Size { width, height }` (not square, not a
power of two, or over 256: checked from the header before the pixels are
decoded), `Length` (`from_rgba8`), `Transparent`, `SideMismatch { layer,
expected, found }`, `TooManyLayers`. An empty array is valid (no textures).
Shader sources and their reload stay in `hive-render`: each `.wgsl` depends on
the Rust layouts beside it. The crate map and the note under it change to say
so.

**`hive-mesh`** (layer 2). `MeshVertex` becomes `position: [f32; 3], face: u32,
color: [f32; 3], texture: u32`: the unused alpha makes room for the array
layer. `texture` is `TextureId::index`, or `NO_TEXTURE` (`u32::MAX`).
`BlockTable` gains `texture(id, face) -> u32` (a flat `Vec<[u32; 6]>`;
`NO_TEXTURE` for an unknown id, which stays magenta) and `color` returns
`[f32; 3]`. `push_quad(cell, face, color, texture)`. The `Mesher` trait does
not change.

**`hive-render`** (layer 3; now depends on `hive-assets`).

- `CubeInstance` becomes `center, size, color: [f32; 3], textures: [u32; 6]`,
  52 bytes, in face order: one layer number format for both painters. It is
  larger than the 32 bytes of M4, accepted for the debug drawing mode.
- New module `textures.rs`: bind group 1, shared by the cube and mesh
  pipelines, holding the `Rgba8UnormSrgb` array with its mip levels, the
  sampler, and a 16-byte uniform with the number of layers in use: 0 when the
  setting is off, or when no array or an empty one was set. With no textures
  the array is one 1×1 layer that is never shown, so there is one pipeline
  shape.
- `Renderer::set_block_textures(&TextureArray)`, the same on `Offscreen`:
  makes the array and its bind group anew. Called once at start and on each
  hot reload, which is rare enough not to need a partial update.
- `fs_main` and `fs_wireframe` of both shaders shade `base_color(...)`: the
  sampled texel where `texture` is below the uniform's layer count, else
  `color`. That one test covers `NO_TEXTURE`, the setting off, no array, and an
  id past the last layer. The sample is
  taken first and the choice is a `select`, since WebGPU allows
  `textureSample` only in uniform control flow. `fs_xray` does not sample.
- `RenderSettings::textures: bool`, listed as the toggle `textures`, honoured
  by both targets' `apply_settings`.

**`hive`** (layer 4). `TextureDef { name: String, png: Vec<u8>, path:
Option<String> }`, `Setup::texture(&TextureDef) -> Result<TextureId,
SetupError>` and `BlockDef::textures: Option<BlockTextures>` (default `None`),
in every build; `TextureId` and `BlockTextures` re-exported, and `TextureError`
with the client. `SetupError` gains `TooManyTextures` and `UnknownTexture(block
name)` (in step 1, where `setup.rs` must map the registry's new errors); a
repeated texture name is its `DuplicateName`, whose message, like the others',
now mentions textures. `texture!(name, path)` takes a path relative to the
calling crate's `Cargo.toml` (`concat!(env!("CARGO_MANIFEST_DIR"), "/", path)`,
for `include_bytes!` and for `path`). `Simulation::textures()` gives the
definitions. In the client, `run` and `screenshot` decode them right after
`init` and return `RunError::Texture` / `ScreenshotError::Texture { name,
error }` on failure; the app keeps the `TextureArray` and hands it over when
the renderer arrives.

**Hot reload** (desktop, `hot_reload` on). A second `FileWatcher` over the
textures that have a path. A saved file is read
(`hive_platform::watch::read_bytes`, new), decoded, put in the array with
`replace` and uploaded. Any failure (unreadable, broken, another size) keeps
the old picture, is logged, and is listed on the panel under "Textures" until
that texture loads again, as shaders are under "Shaders".

Native and web: the same path for everything but hot reload.

Dependencies: no new one. `png` 0.18.1 (pure Rust, already built for wasm by
`hive`) is now also used by `hive-assets`.

## 1. feat(world): let a block name a texture for each face
- Status: done
- Changes: `registry.rs`, `lib.rs`; `textures: None` wherever
  `BlockProperties` is built (`hive`, tests, benchmark); `hive`'s `setup.rs`,
  whose match on `RegistryError` is exhaustive: the two new `SetupError`
  variants and the messages, unreachable by a game until step 5.
- Tests: texture ids follow declaration order; a bad, reserved or repeated
  name and a 257th texture are refused, leaving the builder unchanged; a block
  may share a texture's name; a block naming an id of a larger builder is
  refused; `by_face` order.
- Decisions:
  - `MAX_TEXTURES` is public in `hive-world`: `SetupError`'s message and the
    tests read the one number.
  - One `RegistryError` for both declarations, with `UnknownTexture`,
    `DuplicateTexture` and `TooManyTextures` after `TooManyBlocks`: each
    method still checks in the order of the variants. `register` checks the
    texture ids last, so the four earlier errors are unchanged.
  - The name and namespace checks moved to a private `check_name`, so blocks
    and textures cannot drift apart.
  - An id is unknown when its index is not below the builder's texture count.
    One of a builder with no more textures passes, as with `BlockId`: an id is
    only a number, and tagging ids with their builder is not worth it.
  - Texture names are a `Vec<String>` searched in order, with no map: at most
    256, searched only by declarations, and nothing looks a texture up by name.
  - `TextureId` and `BlockTextures` derive the traits of `BlockId`;
    `all`, `column` and `by_face` are `const fn`.
  - The messages of `SetupError::UnknownTexture`, `TooManyTextures` and the
    reworded `DuplicateName` are not tested: no game can raise them for a
    texture before step 5, which tests them.
  - ARCHITECTURE.md does not change: its `hive-world` row already says block
    registry, and no contract it describes changes. The table of orientation
    and the Game API come with the steps that use them.

## 2. feat(assets): decode PNG textures and make their mip levels
- Status: done
- Changes: `crates/hive-assets`; ARCHITECTURE.md (crate map row and status, the
  note on shaders), the comments in `shaders.rs` and `hive-platform` that leave
  this to M5.
- Tests: PNGs encoded in the test as grey, palette, RGB, RGBA and 16-bit decode
  to the same pixels; each `TextureError` has a case, truncated data included,
  and a huge size in the header is refused without allocating it; a black and
  white checkerboard's next level is the linear average (sRGB 188, not 128);
  the level count of 16 is 5 and of 1 is 1; `replace` changes one layer, all
  its levels, and refuses another side.
- Decisions:
  - One module each for the picture (`image.rs`, with the decoding), the array
    (`array.rs`, with the mip levels) and `TextureError` (`error.rs`).
  - `MAX_SIDE` and `MAX_LAYERS`, both 256 (ADR 0016), are public in
    `hive-assets`: the messages and later callers read them. `MAX_LAYERS` is
    not `hive-world`'s `MAX_TEXTURES`, since the crates share a layer and
    cannot depend on each other.
  - The decoder asks for `ALPHA | STRIP_16`, which leaves two layouts to
    handle (RGBA and grey with alpha). Alpha is judged on the 8-bit result, so
    a 16-bit alpha of 0xFF00 or more counts as opaque.
  - Text and ICC profile chunks are skipped: they change no pixel and would
    only allocate.
  - The decoder reads to the end of the file (`Reader::finish`), so a PNG cut
    off after its pixels, as one still being saved, is refused; the test cuts
    a file at every length.
  - `from_rgba8` checks size, then length, then alpha. A side of 0 is `Size`.
  - `TextureImage` has no accessors: only `TextureArray` reads it. Both types
    derive `Clone` and `PartialEq`, for tests and reload.
  - `replace` and `level` panic on a layer (or level) that does not exist, as
    indexing does: it is a caller's mistake, not bad input, and `TextureError`
    has no variant for it. A refused `replace` changes nothing.
  - An empty array has side 0 and 0 mip levels.
  - Mip means are carried in linear `f32` from one level to the next and
    rounded to sRGB bytes only on the way out, so rounding does not add up.
    The sRGB curve is IEC 61966-2-1, computed directly with no table: textures
    are few and small.
  - The huge-size test uses a 2^30 square header with no pixel data: getting
    `Size`, not `Decode`, shows the header alone refused it.
  - Interlaced PNGs have no test: the `png` encoder cannot write them.

## 3. feat(mesh): carry each face's texture in the vertex
- Status: done
- Changes: `mesh.rs`, `table.rs`, both meshers, `lib.rs`; `hive-render`'s vertex
  attributes and `mesh.wgsl`'s input, which read the new layout and draw as
  before; the color type in `client/chunks.rs`; ARCHITECTURE.md if it names
  the fields. The benchmark's block gets six textures.
- Tests: the vertex is 32 bytes with the attributes at the fields' offsets; in
  the shared mesher suite, a block with six different textures has each on its
  own face, and an untextured or unknown one has `NO_TEXTURE`; the reference
  images pass.
- Decisions:
  - `NO_TEXTURE` is public in `hive-mesh`, defined in `table.rs` beside what
    hands it out: the tests and callers of `push_quad` name it, not
    `u32::MAX`.
  - A `TextureId::index` becomes a `u32` with `try_from`, falling back to
    `NO_TEXTURE`: the fallback cannot happen (`MAX_TEXTURES` is 256), and this
    needs neither a cast nor a panic.
  - `mesh.wgsl` declares `texture` at location 3 and does not read it until
    step 4; the chunk origin moves to location 4, after the vertex's four.
  - `CubeInstance::color` stays RGBA until step 4 replaces it, so
    `client/chunks.rs` adds the alpha of 1 the table no longer holds.
  - The per-face test places the textured and the untextured block apart, so
    both meshers give all their faces, and runs a second time with an empty
    registry's table for the unknown ids.
  - The benchmark registers its six textures in every chunk's world, one per
    face, so the lookup returns real layers and not one constant.
  - ARCHITECTURE.md does not change: it names `MeshVertex` but none of its
    fields.
  - `mesh/culling/terrain` went from 248.1 µs at `Base:` to 269.6 µs, 8.7%
    slower: under 1 ms and inside the 10%, with little to spare. Medians of
    three runs each, alternating the two binaries on the same Windows machine
    (base 247.1, 248.1, 249.6 µs; this step 268.9, 269.6, 269.7 µs). The
    base's block has no textures, as the field did not exist there.

## 4. feat(render): draw block faces from a texture array
- Status: done
- Changes: `textures.rs`, `cube.rs`, `mesh.rs`, `scene.rs`, both shaders,
  `frame.rs`, `renderer.rs`, `offscreen.rs`, `settings.rs`, `lib.rs`; in `hive`,
  `client/chunks.rs` and `client/scene.rs` fill `CubeInstance::textures`;
  ARCHITECTURE.md (scene pass, orientation table);
  `tests/golden/textured_blocks.png`.
- Reference image: one 320×180 picture made of two 160×180 renders of the same
  block side by side: left from the (+X, +Y, +Z) corner, right from the
  (−X, −Y, −Z) corner, so the six faces show, three a half. Each face has its
  own test texture (made in the test, with an asymmetric mark of strong
  contrast, since the right half gets only ambient light), magnified so mip
  levels play no part. As in M4b, the
  implementer stops with `textured_blocks.new.png` written and everything else
  passing; the main session shows it to the owner and moves it only on their
  word. The step compares the hardware and software adapters and records how
  many pixels differ.
- Tests: the corner texels of each face land where the table says, in the cube
  and the mesh pipeline; a textured cube and a one-block mesh draw the same
  pixels; `textures` off, an array never set, an empty one, and an id past
  the last layer each give the pixels of the untextured block; a far
  checkerboard is mid-grey, so mip levels are uploaded and used;
  `set_block_textures` twice shows the second, and called with the setting off
  leaves textures off; the reload tests still refuse a broken `cube` or `mesh`.
- Decisions:
  - Group 1 is one type, `BlockTextureGroup` (`textures.rs`), owned by each
    target beside its painters and lent to the scene pass through `Painters`:
    both pipelines bind the same group, and `hive_world::BlockTextures` already
    has the obvious name.
  - The layer count is written only when the array or the setting changes, not
    every frame. The group keeps both, so the order of `set_block_textures` and
    `apply_settings` does not matter.
  - `CubeInstance::textures` reaches the shader as two `Uint32x3` attributes
    (faces +X, −X, +Y and −Y, +Z, −Z): a vertex format holds at most four
    numbers.
  - `face_uv` and `base_color` are copied in `cube.wgsl` and `mesh.wgsl`, as
    the light and the edge test are: there is no include in WGSL, and a test
    compares the pixels of the two.
  - A layer past the array's last is passed to `textureSample` as it is: WGSL
    clamps the index, and the `select` discards that texel.
  - `set_block_textures` returns nothing: a `TextureArray` already keeps the
    device's limits (256 layers, side 256), so there is no error to give.
  - `hive-render` has `hive-assets` as a normal dependency and does not
    re-export it: the caller that builds a `TextureArray` depends on the crate.
  - The toggle `textures` is listed after `wireframe`, the order of the struct's
    fields.
  - The GPU tests are one module of their own, `texture_tests.rs`, since they
    compare the cube and mesh pipelines and belong to neither. Their copy of the
    orientation table is written as vectors, and the camera built from it must
    be a rotation, so a mirrored row fails.
  - The reference image's textures are 8x8, one color a face (+X red, −X green,
    +Y blue, −Y orange, +Z purple, −Z teal) with a white "F", which reads
    differently turned or mirrored. It is drawn with the mesh pipeline, the
    game's default; another test holds the cube pipeline to the same pixels.
  - `test_support::textured_block_mesh` declares textures up to the highest
    layer asked for, since a `TextureId` comes only from a registry.
  - One test added that the step does not name, in `client/chunks.rs`: a cube
    of a chunk carries each face's layer, which no `hive-render` test covers.
  - Hardware and software (fallback, WARP) adapters on the development machine,
    on the 57 600 pixels of `textured_blocks`: 20 differ by more than 3 in a
    channel (the golden test allows 288), 243 at most: single pixels on an
    edge of an "F", where the two take another texel. Another 37 972 differ by
    1: the clear color, (26, 26, 31) against (25, 25, 31).
  - From the review: the texture is created with
    `texture_binding_view_dimension: D2Array`. Left to infer it, the GL backend
    takes one layer (the placeholder, an array of one texture) as `D2` and
    refuses the array view. No test covers it, as the tests use the default
    adapter; checked by hand with the texture tests forced onto GL, which also
    needed the offscreen target's `view_formats` taken out for the run.
    `Offscreen` has asked for that since before this step, and GL refuses it,
    so `Offscreen` still does not work on GL.
  - From the review: the textured wireframe has its own test, on a point of
    the face off its sides and both diagonals, since the other wireframe tests
    use untextured blocks.

## 5. feat(hive): let a game declare textures for its blocks
- Status: done
- Changes: `setup.rs`, `simulation.rs`, `lib.rs` (`texture!`), `client.rs`,
  `client/app.rs`, `client/screenshot.rs`, `Cargo.toml` (`hive-assets` under
  `client`); ARCHITECTURE.md (Game API); the sandbox's `BlockDef`s compile
  with `None`.
- Tests: `SetupError`s of `texture` and of a block with a foreign id; `texture!`
  embeds the file's bytes and names an existing path; a screenshot of a
  textured world shows its texels, and the three modes give the same picture
  with the wireframe off and on; a bad PNG is `ScreenshotError::Texture` with
  its name, and the same game starts headless.
- Decisions:
  - `TextureDef` is in `setup.rs` beside `BlockDef`; `Setup` keeps the
    definitions in a `Vec` indexed by `TextureId`, pushed only after the
    registry accepts the name, since the registry holds names only.
  - `Setup::into_parts` returns a `pub(crate)` struct `Declared`: a tuple of
    four, three of them vectors, reads badly. One function, `setup_error`, maps
    `RegistryError` for `block` and `texture` alike.
  - `Runner::textures` is `pub(crate)` and built only with `client`: the plan
    gives the public accessor to `Simulation`, and the client holds a `Runner`.
  - The decoding shared by `run` and `screenshot` is `client/textures.rs`, a
    file the step does not list, so neither owns it. It names a picture that
    does not decode before one of another size; the second is the first whose
    size differs from the first texture's. `TooManyLayers` cannot happen
    (`Setup` declares at most 256), so it has no name of its own.
  - `texture!` takes any expression as the name and a literal as the path
    (`concat!` needs one). It is defined in `lib.rs`, with no module of its
    own. Its test embeds the crate's `Cargo.toml`: the macro does not read the
    file as a PNG, so no binary fixture is committed.
  - The test textures are encoded in the tests with `Image::to_png`.
  - `a_textured_block_shows_its_texels_upright_in_every_mode` looks at one
    face (+Z) through the Game API; the table's other faces are covered by
    `hive-render`'s tests of step 4.
  - The three-modes test with textures is beside the untextured one, on the
    same `Shapes` world (now with a `textured` flag), with the wireframe off
    and on, not x-ray: `fs_xray` does not sample. On the default adapter of the
    development machine no pixel differs between the modes.
  - The messages of `SetupError` left untested by step 1 are tested here.
  - From the review: `run`'s `RunError::Texture` has its own test, in
    `client.rs`, which calls `run`: it returns before the event loop, so it
    needs no window. The hand-over to the window's renderer is left to the
    manual check.

## 6. feat(sandbox): texture the test blocks
- Status: done
- Changes: `examples/sandbox/assets/textures/` (`stone`, `dirt`, `brick`,
  `grass_top`, `grass_side`, 16×16), `main.rs`; `crates/hive/tests/assets.rs`
  (the size test of ADR 0017); `.gitattributes` (`*.png binary`); CLAUDE.md
  (the rule on binary assets, the scene descriptions).
- The owner sees the textures and the `chunk` screenshot before the commit, as
  with a reference image.
- Tests: the sandbox's textures decode and its scenes render; the size test
  finds the workspace's `assets/` directories, passes, and names a file over
  64 KB given to its checking function.
- Decisions:
  - Textures are named after their blocks (`sandbox:stone`, ...), plus
    `sandbox:grass_top` and `sandbox:grass_side`: textures and blocks have
    names of their own. Grass's bottom is the dirt texture. Declared stone,
    dirt, brick, grass_top, grass_side.
  - The blocks keep M4's colors, now what `textures` off shows.
  - The pictures are RGB PNGs (no alpha channel), each under 1 KB, drawn
    by a seeded script that is not committed: two-or-three-tone noise for
    dirt and grass; stone is three greys close in brightness in wide connected
    patches, with two short cracks, since per-pixel noise read as gravel to the
    owner; four courses of 8-wide bricks, offset by half, with
    mortar; grass_side is the dirt picture under grass hanging 3 to 6 rows.
    All repeat without a seam. The mortar is darker than real mortar, since
    mip levels average it with the brick and the stairs looked pale pink.
  - `.gitattributes` says `*.png binary` for every PNG, reference images too.
  - The size test walks the workspace for directories named `assets` at any
    depth, skipping `target` and hidden directories (`.git`, agents'
    worktrees), and requires that it found the sandbox's textures, so it
    cannot pass by finding nothing. Its checking function takes paths and
    sizes, so the failing case needs no large file.
  - The sandbox cannot depend on `hive-assets`, so its tests show the textures
    decode by taking screenshots, which fail otherwise, and check 16x16 from
    the PNG header.
  - No test reads which textures each block names: a game's `World` does not
    give block properties, and adding that is out of this step. The `chunk`
    scene test checks grass (green top; on a side green above and dirt below);
    stone, dirt and brick are checked by looking.
  - The `chunk` scene test no longer expects green where the sphere's centre
    is seen: that pixel is a grass side, mostly dirt. It looks at a top face
    and at two heights of an exposed side face.
  - README's description of the sandbox changes too, though the step does not
    list it: "each block type in its own color" became false.

## 7. feat(hive): reload a texture when its file is saved
- Status: done
- Changes: `hive-platform`'s `watch.rs` (`read_bytes`), `client.rs`
  (`hot_reload`), `client/app.rs`, `client/panel.rs` (the failure list, now for
  any named asset); ARCHITECTURE.md (hot reload).
- Tests: the reload function (bytes in, array changed or error out, no window)
  for a good PNG, a broken one and one of another size, the array unchanged by
  the last two; the panel lists "Textures" only while there is a failure, apart
  from "Shaders"; the web build has no watcher.
- Decisions:
  - The reload function is `textures::reload(array, layer, png)`, beside
    `decode` in `client/textures.rs`, a file the step does not list: the two are
    where pictures meet the array.
  - `TextureWatch` is in `client/app.rs`, beside `ShaderWatch`. Its `reload`
    takes the clock, the array and the failure list, so a test drives it from a
    saved file to the changed layer with no window; `App` only uploads.
  - As for shaders, a texture file that does not exist at start is logged once
    and not watched (`watchable`, shared by both): one missing later, as when an
    editor deletes and recreates it, is still followed.
  - Several files saved in the same check make one upload, of the whole array.
    Textures are polled only once the renderer exists, as shaders are.
  - "The web build has no watcher" is `watches_files(hot_reload, web)`, tested
    natively with both values: no test runs on wasm. `FileWatcher` watches
    nothing there anyway.
  - `ShaderFailure(s)` became `ReloadFailure(s)`, with an owned `name`: a
    texture's is not `&'static str`. The panel holds one list per kind and draws
    both with one function.
  - `read_bytes` and `read_to_string` share nothing but the web's error, moved
    to `no_file_system`.
  - `setup.rs`, not listed: `TextureDef::path` now names the switch and says
    what happens to a missing file. `texture!`'s docs already matched.
  - Not run in a window: the manual check (edit a PNG with the sandbox open, and
    save a broken one) is the owner's.
