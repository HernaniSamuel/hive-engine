# Plan: M19 Sky

Status: Approved
ADRs: 0048
Implementer model: sonnet
Base: f2e1be8
Goal: a sky behind the world, with a gradient, clouds moved by the wind and a sun or a black hole,
whose values the game chooses while it runs.

You see:
Open the sandbox, on desktop or in a browser: a blue sky, clouds that drift, and a black hole with a
bright ring, the sky and the clouds bent around it. In the panel, unfold `sky`: every value is a
slider. `body hole` and `body bend` at 0 make it a sun; `body heading` and `body elevation` move it,
and the light on the blocks turns with it; fly up through the clouds. The hole is ahead and up when the
player lands (the landing levels the view), so the light now comes from in front: the sides of the
blocks that face the start are in shade, which is new. `sky.amount` at 0 gives the old
background back. Agents check the new scene `sky`, alone, `--hosted` and with
`--set sky.body_hole=0,sky.body_bend=0`, and that `terrain` and `editing` look as before.

Done when:
- A test: with `SkyAmount` 0 the picture is, byte for byte, the one of a scene without a sky.
- The scenes that exist today keep their flat background: `terrain`, `editing`, `chunk` and
  `mountains` differ from those of f2e1be8 by at most 1 of 255 in a channel (the light's direction is
  now a uniform), compared pixel by pixel with a throwaway script, its result in the commit body
  of step 1. No existing reference image changes.
- A module that asks for no sky setting runs unchanged, and `wire::ABI` is still 1.
- `--benchmark`, medians of three runs taken in turns with f2e1be8, on the development machine
  (RTX 3060, 1920×1080): `gpu.scene` without a sky within the runs' own spread. With
  `--set sky.amount=1` it is reported, on desktop and on the page (`scripts/web-benchmark.mjs`).
- The worst case, which the flight, looking down, does not show: a sky that fills 1920×1080, with
  clouds and a black hole of 10 degrees and bend 2 in the middle, takes at most 0.5 ms of `gpu.scene`
  over an empty scene on the same machine. An ignored test of `hive-render` prints it (step 3).
- `ui` with `--benchmark --panel` at most 15 % over f2e1be8, the group `sky` folded.
- The quality gate passes, and the owner has accepted `tests/golden/sky.png`.
- Manual: the owner does what "You see" says on desktop and in a browser.

Out of scope:
- Scattering in the air, fog, darkness on the way up, stars, clouds with volume or shadows, the
  light's color and strength, brightness beyond white (phase 3).
- Weather that differs from place to place: a request with a place (phase 3, ADR 0048).
- A cycle of day and night in the sandbox: no milestone; a game can already move the body.
- The floating tips of far mountains (issue #27): fog, phase 3.
- Quality levels for the sky: `sky.amount` at 0 turns it off, and one shader is all there is.

Defaults taken without asking:
- The sky is part of the scene pass, not a pass of its own, which would have to keep the depth buffer
  between passes. Its cost is the difference in `gpu.scene` with and without it.
- Every world of the sandbox has the sky in the window, and the turning hue is seen only at
  `sky.amount` 0. Screenshots, the benchmark and a recording in progress (red) stay flat.
- The group `sky` starts folded, unlike the others: 21 rows would push the rest off the screen and
  cost every run of the panel.
- Below the horizon the sky has the horizon's color.
- Clouds pass in front of a sun, and behind a black hole's disc and ring.
- Changing `cloud size` scales the pattern about the world's origin, so far from it the clouds rush by
  while the slider moves. The alternative, scaling about the camera, would give the same place other
  clouds depending on the way there.
- No open issue is worth solving first.

## Design

Layers 3 (`hive-render`), 4 (`hive`), 5 and 6 (sandbox), and `hive-api`. No new dependency. Native and
web run the same code. Contract 6 gains settings; contract 4 gains the group `sky`.

**The renderer** (new `sky.rs`, `sky.wgsl`; `scene.rs`, `frame.rs`). `Scene` gains two fields, plain
data, so that several views or worlds can each have their own:

```rust
pub sky: Option<SceneSky>,   // None: the clear color, and no draw
pub light: SceneLight,       // Default: today's fixed sun, strength 1

pub struct SceneLight { pub direction: [f32; 3], pub strength: f32 }  // towards the light, unit; 0..=1
pub struct SceneSky {
    pub amount: f32,                                  // 0..=1 over `Scene::clear`
    pub horizon: [f32; 3], pub zenith: [f32; 3],      // linear
    pub clouds: SceneClouds, pub body: SceneBody,
}
pub struct SceneClouds { pub cover: f32, pub height: f32, pub size: f32,
                         pub brightness: f32,         // linear; the setting is sRGB
                         pub drift: [f64; 2] }        // cells (blocks / size), along x and z
pub struct SceneBody { pub direction: [f32; 3], pub radius: f32,   // radians; 0: no body
                       pub color: [f32; 3], pub hole: f32, pub bend: f32 }
```

One triangle over the whole target at depth 0 (infinity, reverse-Z), test `GreaterEqual`, no depth
write, drawn right after the fill of the cubes and the meshes, so that it costs only the pixels no
block covers and the x-ray, boxes, borders and crosshair stay over it. It has a uniform of its own:
the camera's axes, scaled by the field of view and the aspect (sanitised as `view_projection` does, by
one shared function), the size of a pixel, and the sky. `sky` joins `SHADER_FILES` and hot reload.
`Scene` is public, so the new types say in their docs what a bad value gives, as `SceneCamera` does:
a sky with a number that is not finite is `None`, such a light is the default one, others are
clamped to the ranges below, and a
direction is normalized, straight up if it is shorter than 1e-3.

The fragment shader, for a pixel's unit direction `d`. It was tried in a prototype on the CPU, whose
picture held up; the constants are starting points, tuned by eye and kept in the shader:

1. *Bend.* `t` is the angle from `d` to the body, `e = bend * radius`. The direction the light came
   from is at the angle `t - min(e² / t, π) * fade` from the body, in the same plane, where `fade`
   falls from 1 at `min(4 e, 2)` to 0 at `min(8 e, 3)` radians, before the point opposite the body.
   This is the lens equation of a point mass. `d` becomes it. With `e` 0, `d` stays. With `e` over 0,
   `t` is taken as at least the angle of the pixel, so that the middle one does as its neighbours;
   under 1e-4, where the pixel gives no plane, any plane through the body serves.
2. *Gradient.* From the horizon's color to the zenith's by `1 - (1 - max(d.y, 0))³`.
3. *Sun*, by `t`, all times `1 - hole`. A disc of `radius`, its edge one pixel soft, of `color`, and
   outside it a glow added, `0.5 * color * exp(-(t - radius) / (0.8 radius))`. With `radius` 0 this
   and part 5 draw nothing.
4. *Clouds.* The point where the ray meets the plane at `height`, if it does (from below or above),
   over `size`, less the drift, gives cells. Five octaves of value noise, each half the size and the
   weight of the one before, hashed with `u32` arithmetic, never `sin`, so that every GPU agrees. An
   octave fades to its mean as a pixel's footprint on the plane, times the bend's stretching
   `1 + e²/t²` (1 where part 1 leaves `d` alone, `t` as part 1 takes it), grows from a quarter to a
   whole cell of it: no shimmer
   at the horizon or the ring.
   Where the noise, 0..=1, passes a threshold of `0.75 - 0.62 cover` over a width of 0.12 there is
   cloud, a grey of `brightness` mixed over what is behind by up to 0.95; `cover` 0 is
   no cloud at all and 1 no gap. Clouds fade with the distance by
   `exp(-1 / (15 |d.y|))`, and within a quarter of `size` of the layer's height, where the plane is
   seen edge-on.
5. *Hole*, by `t`, all times `hole`. The same disc in black over everything, and a ring added,
   `1.3 * color * exp(-((t - 1.15 radius) / (0.12 radius))²)`.
6. `mix(clear, sky, amount)`.

The cells' origin (the camera's x and z over `size`, less the drift) is reduced modulo 256, the
noise's period, in `f64` on the CPU, so that clouds do not lose detail far from the origin or after
hours.

*Light.* `CameraUniform` grows from 80 to 96 bytes with a `vec4`: the direction and the strength, which
multiplies `DIFFUSE`. `SUN_DIRECTION` leaves `cube.wgsl` and `mesh.wgsl` and becomes the default of
`SceneLight`; `lines.wgsl` goes on reading only the matrix.

**The Game API** (`hive-api/src/setting.rs`). 21 variants at the end of `Setting`. Colors are sRGB
channels in 0..=1:

| Setting | Label in `sky` | Range | Default |
|---|---|---|---|
| `SkyAmount` | amount | 0..=1 | 0 |
| `HorizonRed`, `Green`, `Blue` | horizon red, ... | 0..=1 | 0.72, 0.84, 0.95 |
| `ZenithRed`, `Green`, `Blue` | zenith red, ... | 0..=1 | 0.16, 0.36, 0.72 |
| `CloudCover` | cloud cover | 0..=1 | 0.4 |
| `CloudHeight` | cloud height (m) | 0..=4096 | 800 |
| `CloudSize` | cloud size (m) | 50..=2000 | 400 |
| `CloudBrightness` | cloud brightness | 0..=1 | 0.95 |
| `WindX`, `WindZ` | wind x (m/s), wind z (m/s) | -100..=100 | 0 |
| `BodyHeading` | body heading (deg) | -180..=180 | -149.04 |
| `BodyElevation` | body elevation (deg) | -180..=180 | 59.75 |
| `BodySize` | body size (deg) | 0..=30 | 2 |
| `BodyRed`, `Green`, `Blue` | body red, ... | 0..=1 | 1, 0.85, 0.6 |
| `BodyHole` | body hole | 0..=1 | 0 |
| `BodyBend` | body bend | 0..=4 | 0 |

`CloudHeight` is an altitude of the world, and `BodySize` the disc's radius as an angle. The heading is
that of the sandbox's yaw: 0 is −Z and positive turns left. The elevation goes all the way round, past
the zenith and down the other side, so that an orbit is one growing number and never flips the heading;
the game wraps it, since a value out of range is clamped. The two defaults are the fixed light's
direction, (0.3, 1, 0.5), so that a game that asks only for `SkyAmount` keeps its light.

**The client** (`hive`, new `client/sky.rs`; `tuning.rs`, `settings.rs`, `scene.rs`).

- `SettingRequests` keeps the values of the tick before beside the latest: `reset` moves them.
  `Tuning::follow` also takes `alpha`, and gives the settings of the sky the value between the two,
  the angles by the short way round. What the player holds is laid over that and does not glide. The
  panel then shows the glided value as the game's.
- `SkySettings`, a settings struct like `ChunkSettings`, has the 21 sliders and joins every list of
  groups: the window's, the screenshot's and `Tuning::default`'s. It says what `SceneSky` and
  `SceneLight` are: colors to linear, angles to a direction. At `amount` 0 the sky is `None`. A
  picture taken with `alpha` 0, as a screenshot is, shows the sky of the tick before the last, as it
  does positions, so after one tick there is none yet.
- The light's direction goes from the fixed one to the body's by `amount`, normalized (the fixed one
  where the sum is shorter than 1e-3), and its strength is 1 for a body higher than 0.1 (the sine of its
  elevation), 0 for one lower than -0.1 and smooth between, mixed with 1 by `amount` too.
- `CloudDrift`, once a frame, adds the wind of that frame (glided or held) over `cloud size`, times the
  simulation's time since the last call, `(tick + alpha) / rate` in `f64`. Cells, not blocks, so that
  a change of size does not multiply hours of drift. The winds of the other ticks of a long frame are
  not seen (ADR 0048). While no tick runs (hidden, asleep, or a module at fault) the clouds stand
  still; the sandbox's P only stops its hue. A screenshot calls it once, after its ticks.
- `scene_of` takes the two. The panel folds a group at the start if it is `sky`.

**The sandbox** (`sandbox-game/src/sky.rs`). In the window's opening, and in a new opening `sky`, it
asks on every tick, in one `set_settings`, for `SkyAmount` 1, a wind of (8, 3) m/s and a black hole:
heading 25, elevation 28, size 4, hole 1, bend 2. Everything else is the engine's default. While R
records it asks for nothing. The scene `sky` is the terrain from (0, 140, 200), yaw 25 degrees and pitch
0.2 rad: the body in the upper half and the hills at the bottom. 1280×720, borders off.

## 1. feat(render): take the light's direction from the scene
- Status: done
- Changes: `hive-render` (`scene.rs`, `cube.rs`, `cube.wgsl`, `mesh.wgsl`, `frame.rs`), `hive`
  (`client/scene.rs` gives the default), ARCHITECTURE.md (the uniform, the scene pass).
- Tests: a cube and a mesh lit from another direction have the shades computed for it, the same in
  both; strength 0 leaves the ambient light on every face; a light
  that is not finite is the default one; with the default the existing reference
  images pass unchanged.
- Decisions:
  - `SceneLight` is in `scene.rs` with a private-to-the-crate `sanitised()`, which
    `CameraUniform::new` calls, so that no caller of the uniform can skip it.
  - "A light that is not finite is the default one" is read as the whole light:
    a bad strength discards a good direction, and the other way round, as the
    plan's "a sky with a number that is not finite is `None`" does for a sky.
  - The direction is measured and normalized in `f64`: the square of a finite
    but large `f32` is infinite, and normalizing in `f32` would give zero.
  - `SceneLight::default` computes `Vec3::new(0.3, 1.0, 0.5).normalize()`, the
    expression `SUN_DIRECTION` had, so the number's origin stays readable.
  - The uniform's second `vec4` is `xyz` the direction, `w` the strength, and
    its bind group entry is now visible to the fragment stage too, which shades.
  - The tests of the lit faces are in `texture_tests.rs`, whose `Block` already
    draws one block through both pipelines and whose `facing` cameras look at
    each of the six faces; two opposite directions, so that every face is lit
    by one of them. Clamping, short and huge directions are tested on
    `sanitised()` without a GPU.
  - Pixel comparison with f2e1be8 (a throwaway script, not committed; the
    baseline was rendered at 8fb2cb3, which differs from f2e1be8 only in
    `docs/`): `chunk`, `terrain`, `editing` and
    `mountains`, and `terrain` and `editing` with `--hosted`, all 1280x720,
    maximum channel difference 0, 0 pixels differing. No reference image
    changed.

## 2. feat(render): paint a sky with a sun or a black hole
- Status: done
- Changes: `hive-render` (`sky.rs`, `sky.wgsl`, `scene.rs`, `frame.rs`, `shaders.rs`, `renderer.rs`,
  `offscreen.rs`, `lib.rs`), `hive` (`client/scene.rs` gives `None`), ARCHITECTURE.md (the passes, the
  list of shaders). All parts of the shader but 4.
- Tests: `None` and `amount` 0 give the same bytes; a cube's pixels do not change when a sky is put
  behind it, and the crosshair and the borders stay over it; looking up gives the zenith's color and
  level the horizon's; the disc is `color` for a sun and black for a hole, where the camera's matrix
  puts the body, for three cameras, one rolled; with `bend` 0 the pixels past the glow are those with
  no body; the pixels at the body's middle and opposite it, and a sky with radius 0 and bend 4, are
  finite and near their neighbours; each bad value gives what its docs say; a broken camera gives a
  picture; a reload of `sky` swaps or is refused.
- Decisions:
  - `SceneClouds` and every field of `SceneSky` exist and are sanitised now,
    though the clouds are painted in step 3, so that `Scene` changes once.
  - `SceneSky::sanitised` returns `Option<Self>`, and an `amount` that clamps
    to 0 gives `None`: nothing is drawn, so "the same bytes" holds exactly. A
    shader mixing 0 of the sky over the clear color could differ by rounding
    from the clear of the pass.
  - The ranges the renderer clamps to are those of the plan's table of
    settings; colors (linear) and `brightness` to 0..=1, the radius to 0 to 30
    degrees; `drift` is only required to be finite.
  - A clear color channel that is not finite is 0 in the sky's uniform, so that
    it does not turn a sky that covers it into NaN.
  - `scene::sanitised_camera` is the one shared function; `view_projection`
    calls it. The aspect comes from the target's size and needs no check.
  - The direction of a body and of the light share `scene::unit_or_up`.
  - The uniform is 8 `vec4` (128 bytes), its scalars in the `w` of the vectors
    (`sky.wgsl` says which), visible to the fragment stage only.
  - The angle from the body is `atan2(|d x b|, d . b)`, not `acos`, which loses
    its precision near 0, where the disc's middle is.
  - A pixel's angle, for the disc's soft edge, is the size at distance 1 times
    the cosine of the angle from the camera's axis.
  - The sun's glow is added only outside the disc's coverage (`1 - disc`), and
    the fade is a `smoothstep`; the bend's `d` stays both under 1e-4 rad from
    the body and where the fade is 0, so that the point opposite never needs
    the plane's direction.
  - The sky's triangle is not counted in `render.triangles`, which is about the
    blocks' geometry.
  - The tests are in `sky_tests.rs`, a module of their own like
    `seam_tests.rs`. Added to the plan's: the mix at amount 0.5, the ring and
    the glow, and the bend compared row by row with the lens equation. "Past
    the glow" is 0.3 rad from a body of 1 degree, where the glow is under what
    an `f32` of the sky's colors holds, so the bytes are equal exactly.
  - The test of an unknown shader name used `sky`; it uses `fog`.
  - From the review: the disc test runs on a square and on a 256x144 target,
    with cameras of 40, 70 and 100 degrees, the body's place and radius growing
    with the view, so that the sky's axes are tied to the aspect and the field
    of view. It fails with the aspect dropped or inverted, or `fov_y` ignored.

## 3. feat(render): draw clouds in the sky
- Status: done
- Changes: `hive-render` (`sky.rs`, `sky.wgsl`), ARCHITECTURE.md. New `tests/golden/sky.png`, 320×180,
  gradient, clouds and a black hole (38 KB in the prototype; the limit is 50). The gate fails until the
  owner accepts it, so the step stops there for them.
- Tests: the reference image; with `cover` 0 the bytes are the same whatever the clouds' size,
  brightness and drift, and with 1 there is no gap overhead; a drift of 256 cells gives the same
  picture, and moving the camera by a vector the same as drifting by its opposite over `size`; a cloud
  covers a sun and not a hole, and the middle of a sun under clouds is finite; from above the layer
  the clouds are below the horizon and none
  above; the reduced origin (a pure function) is right 2^40 blocks from the origin.
  The ignored test of "Done when", which prints the time of the worst case.
- Decisions:
  - The uniform grows to 9 `vec4` (144 bytes): `clouds` (the pattern's origin,
    the layer's height above the camera in cells, the cover); the clouds' grey
    goes in the free `w` of `zenith`. The size is applied on the CPU and the
    shader works in cells.
  - `sky.rs::cloud_origin` reduces the position and the drift modulo 256 each
    before subtracting them, so that a large one does not take the other's
    precision. Its tests are in `sky.rs`, beside it, and need no GPU.
  - The noise is the PCG hash of the lattice point and the octave. The lattice
    of octave k is masked to `256 << k`, so that every octave repeats only
    after 256 cells of the first one.
  - "No cloud at cover 0 and no gap at 1" is forced, since the noise can pass
    0.75 and fail 0.13: the density is multiplied by `smoothstep(0, 0.1, cover)`
    and mixed to 1 by `smoothstep(0.9, 1, cover)`. A cover between 0.1 and 0.9
    is the plan's threshold alone.
  - The threshold's width of 0.12 goes from the threshold up, with
    `smoothstep`.
  - A pixel's footprint is its angle times the distance along the ray over
    `|d.y|`, the longer side of it on the plane, times the bend's stretching.
    A faded octave is not computed, which also keeps coordinates too large for
    an `i32` out of the lattice near the horizon.
  - The fade within a quarter of a cell of the layer's height is a `smoothstep`.
  - `bent` returns the source and the stretching; the stretching is 1 wherever
    it returns `d`.
  - Decided by the owner, after the step's report: no lone pixel shows at the
    middle of a sun that bends the sky.
  - From the review: for that, a ray under a pixel from a body that bends is
    bent as one a pixel away (`t` is taken as at least the pixel's angle, for
    the fade, the bend and the stretching), and under 1e-4 rad in any plane
    through the body. Parts 1 and 4 of the Design say so. Sending the middle to
    `-body`, the limit of far closer rays, left it bare under clouds wherever
    the Einstein radius is under, or little over, a pixel, whatever the disc's
    size; doing so only past a pixel still did at little over one (bend 0.2 on
    the test's sun).
  - Decided by the owner: clouds are sampled along the bent ray, for a sun too,
    so they cover one only as far as the bend lets them. The test of a cloud
    covering a sun has bends of 0, 0.01, 0.05 and 0.2, where it does, and 2,
    where the middle shows the bare disc.
  - `the_worst_case_of_the_sky` looks straight up from (0, 140, 200), where
    every pixel computes all five octaves, and prints three runs, in turns, of
    the median of 200 `gpu.scene` times with and without the sky. On the RTX
    3060: 0.005 ms empty, 0.314 ms with the sky, 0.31 ms more (limit 0.5).
  - The reference image is 320x180, the sandbox's view and body of the scene
    `sky` with the engine's default colors and clouds, without terrain (32 KB).
  - Added to the plan's tests: the shader's period has no seam where the
    reduced origin wraps, and no cloud is seen from the layer's own altitude.
  - From the review: the edge-on fade is tested 4 blocks under and over the
    layer, against 100 blocks, where it ends, and the fade to no cloud by a
    cover of 0.01, against 0.1, with cells of 50 blocks so that the view holds
    some noise past the threshold.

## 4. feat(hive): let games ask for the sky
- Status: done
- Changes: `hive-api` (`setting.rs`), `hive` (`settings.rs`, `world.rs`, `client/sky.rs`,
  `client/tuning.rs`, `client/scene.rs`, `client/app.rs`, `client/screenshot.rs`,
  `client/panel/settings.rs`), ARCHITECTURE.md (contract 6, the settings a game asked for, the panel's
  groups), README (the names for `--set`).
- Tests: the first seven settings keep their numbers on the wire; a value glides between two ticks, an
  angle from 170 to -170 passes 180, `EchoLevel` does not glide, a held value stands still; the
  default heading and elevation give the fixed light's direction within 1e-3, and `amount` 0 exactly
  it; the light's strength above, at and below the horizon; a constant wind drifts the same in one
  frame or in ten, a drift stands while no tick runs and does not jump when the size changes; the list of
  every value's name; a screenshot, after two ticks or more, of a game that asks for a sky differs from
  one that does not, linked and hosted alike.
- Decisions:
  - `tuning::place` stays the one list of where each setting is drawn: a setting
    of the sky is one whose group is `sky`. It is what glides, and what
    `SkySettings` visits, so there is no second list of the 21.
  - `SkySettings` keeps one value per `Setting`, indexed like `SettingRequests`,
    the slots of the other groups unused, so that neither the struct nor the
    conversion maps between two numberings.
  - `SettingRequests::reset` keeps what it took away as `before`; the world
    gives it as `setting_before`, within the crate.
  - `Tuning::follow` glides as `from + (to - from) * alpha`, and an angle by
    `(to - from + 180) mod 360 - 180` wrapped into -180..=180, so that a value
    that stays is exactly the game's and no slider seems changed.
  - `Runner::time` (in the crate, feature `client`) is `(tick + alpha) / rate`,
    with `Simulation::rate` behind it.
  - `CloudDrift` counts its time from 0, not from its first call, so that the
    screenshot's one call has the wind of all its ticks; a time that did not
    grow moves nothing. It lives in `client/sky.rs`.
  - `App::settle` advances the drift, being what runs once a frame after the
    values are in force.
  - `scene_of` takes "the two" as one pair, `(&SkySettings, &CloudDrift)`, and
    asks them for the sky and the light.
  - `light` returns `SceneLight::default()` itself at amount 0, not a blend that
    rounding could move.
  - The group `sky` is after `audio` in every list, so before `jobs` on the web
    and before `parameters`.
  - Lints: `App::draw` was split out of `redraw`; `screenshot::picture` expects
    `too_many_lines`; `Setting::default_value` expects `match_same_arms`, since
    equal numbers of different settings are not one value; the settings of
    range 0..=1 share one arm.
  - `CloudBrightness` is a grey: linear from sRGB as a channel of a color is.
  - The fixture of hosting has an option `sky`, which asks for `SkyAmount` 1,
    for the screenshot test of a hosted game.
  - Tests added to the plan's: the panel starts with `sky` folded and, unfolded,
    holds nothing while the values glide; a screenshot with a wind has its
    clouds moved; the conversion to the renderer's units, and the body's
    direction for headings and elevations.
  - From the review: a test of the app's frames, apart from the panel's, has a
    game asking for a wind and for clouds higher on each tick, so that
    `App::settle` failing to glide by the runner's `alpha` or to advance the
    drift fails it. It reads both from the `SceneSky` the app would draw.

## 5. feat(sandbox): a blue sky with a black hole
- Status: done
- Changes: `sandbox-game` (`sky.rs`, `lib.rs`), `sandbox` (`desktop.rs`: the scene `sky`), README,
  CLAUDE.md (the list of scenes). The commit body has the numbers of "Done when".
- Tests: the window's opening asks for the sky in every world and the other openings but `sky` ask for
  none; nothing is asked for while recording; the scene `sky` is the same linked and hosted.
- Decisions:
  - `sandbox-game/src/sky.rs` holds what is asked (one `set_settings` of the
    eight values), the scene's view and `Sky` (`Flat` or `Asked`), a field of
    `Sandbox` set by the window's opening and by `sky`. The ask is the last
    thing of `tick`, after the pilot, so that the tick that starts a recording
    is already red. A flight played with F keeps the sky.
  - `Opening::Sky` moves the camera in the terrain only; the shapes and the
    rooms keep their start view, under the sky.
  - `--record` opens its game with the opening `view`, not `window`, so it has
    no sky at all, before R as well. "While R records" is for a game of the
    window given a `Recording`, which no launcher makes today; it is tested so.
  - `a_hosted_scene_is_the_linked_one` takes `editing` and `sky`, with the one
    limit of 1 pixel in 1000. Measured: 22 pixels differ in `editing`, 0 in
    `sky`.
  - Added to the plan's tests: the camera of the opening `sky` in each world,
    and that the scene `sky` has the picture's settings of `terrain`.
  - Numbers of "Done when", on the RTX 3060 (driver 621.40) at 1920x1080,
    medians of three `--benchmark` runs taken in turns with f2e1be8 (release,
    built from a `git archive` of it). `gpu.scene` without a sky: 0.1045 ms at
    f2e1be8 (0.1044 to 0.1048), 0.1045 ms now (0.1044 to 0.1050). With
    `--set sky.amount=1`: 0.1625 ms, 0.058 ms more; the mean frame goes from
    0.45 to 0.51 ms.
  - On the page (`web-benchmark.mjs benchmark ticks=1800`, three runs each, in
    turns, both of this step's build): median frame 10.00 ms and median work
    0.50 ms with and without `set=sky.amount=1`. The page's `gpu.scene` jumps
    between two levels from run to run, so it does not give the sky's cost:
    1.567, 0.923 and 0.901 ms without it, 1.033, 1.827 and 1.824 ms with it.
  - The worst case (`the_worst_case_of_the_sky`, three runs): 0.31 ms of
    `gpu.scene` over an empty scene, under the 0.5 ms allowed.
  - `ui` with `--benchmark --panel`, the group `sky` folded: 0.0092 ms at
    f2e1be8, 0.0091 ms now (limit 15 % over).
  - `chunk`, `terrain`, `editing` and `mountains`, and `terrain` and `editing`
    with `--hosted`, differ from f2e1be8 in 0 pixels at the end of the
    milestone. The only reference image of the branch is the new
    `tests/golden/sky.png`, accepted by the owner. `wire::ABI` is 1.
