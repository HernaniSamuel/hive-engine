# Plan: M2 Camera and cube

Status: Approved
ADRs: 0009, 0010, 0011
Implementer model: sonnet
Base: 6e6dbc2
Goal: Fly camera, one lit cube, WGSL hot reload on desktop, shaders validated
with naga in `cargo test`, the first reference-image test.

You see:
`cargo run -p sandbox` opens a window with a grey cube, lit by a fixed sun,
on the hue-turning background of M0. A left click in the window (outside the
debug panel) captures the mouse: moving it turns the view at once, W/A/S/D
fly along the view, Space and Left Shift fly up and down, Left Control
flies four times faster; Escape releases the mouse. P pauses the hue (Space
did before), I toggles interpolation as before. The panel gains the sliders
`sandbox:speed` and `sandbox:sensitivity`. Editing
`crates/hive-render/src/cube.wgsl` (say, its ambient constant) and saving
changes the picture within a second, without a restart; a typo shows the
error on the panel and in the log while the last good shader keeps drawing,
and fixing it clears the error. `trunk serve examples/sandbox/index.html`
flies the same way in a browser (pointer lock on click), with no hot reload.
`cargo run -p sandbox -- --screenshot <scene>`: `cube` (the start view, no
panel; it replaces `clear`) and `panel` (the same with the debug panel).

Done when:
- `sh scripts/check.sh` passes; the `headless` gate passes with `hive`
  depending on glam (and still on no winit or wgpu).
- Every `.wgsl` file under `crates/` parses and validates with naga in
  `cargo test`; a source with a type error is rejected with a message that
  names its line; every `.wgsl` file of `hive-render` is in `SHADER_FILES`.
- Mouse look: the collector sums motion between `take`s; `take` puts the sum
  in `TickInput::look` and starts from zero; `pending_look` is the sum since
  the last `take`; `focus_lost` drops it. A test game shows that `present`
  receives the pending motion and the next tick receives the same motion.
- Capture rules, as a pure state machine with tests: a left press egui does
  not take captures and does not reach the game; Escape while captured
  releases and does not reach the game; losing focus releases; a reported
  loss or refusal of pointer lock releases; motion while not captured is dropped; when
  the window refuses both grab modes the state stays uncaptured.
- Projection (pure, no GPU): with the identity rotation a point on −Z at
  the near plane has depth 1, one far away tends to 0, a point to the right
  has positive x, one above has positive y.
- GPU tests: a cube in front of the camera covers the centre pixel with the
  shade the shader's constants give, ±2; a cube behind the camera draws
  nothing; of two overlapping cubes the nearer one wins; a camera inside a
  cube sees none of it (back faces culled); with no cubes the M1 clear tests
  pass unchanged.
- Shader reload (GPU, `Offscreen`): a valid new `cube` source changes the
  picture; a valid new `ui` source changes how an egui rectangle is drawn,
  for a texture format whose pipeline was already cached; an invalid source
  returns `ShaderError` and the next frame is drawn by the old pipeline; an
  unknown name is an error.
- File watcher: an unchanged file is never reported; a changed file is
  reported once, after its modification time and size stayed the same for
  one poll; a file deleted and created again (how some editors save) is
  reported once, after it reappears and is stable; while missing it is not
  reported.
- Sandbox: the `cube` scene's pixel (0, 0) is `(204, 143, 82, 255)` ±1 (the
  background of M1's `clear`), its centre pixel differs from it by more than
  30 in some channel (the cube); `panel` differs from `cube` in at least 1%
  of its pixels. Camera tests: W held for one tick moves `speed / tick rate`
  along the view; W and D together move the same distance (diagonals
  normalised); W and S together do not move; look motion to the right (+x) turns the view right and
  motion down (+y) turns it down, by `sensitivity` radians per unit; pitch
  stops at ±89°, in `tick` and in `present` alike, so pending motion past the
  clamp does not jump when the tick absorbs it; `tick` turns before it
  moves.
- Reference image (last step): `lit_cube` (320×180) matches
  `tests/golden/lit_cube.png`, which the owner accepted; the comparison's
  own tests: an identical image passes, 288 pixels (0.5%) off by 4 pass, 289
  fail, a size mismatch fails, a missing reference writes
  `lit_cube.new.png` and fails.
- Manual, desktop (owner), debug build: the "You see" above, hot reload of
  `cube.wgsl` and `ui.wgsl` included. Release build with the panel's `vsync`
  setting off: FPS on the panel above the monitor's refresh rate.
- Manual, web (owner): the flight in Chrome or Edge; capture on click;
  Escape releases and the next click captures again (not a game click);
  `trunk build --release examples/sandbox/index.html` succeeds (qa runs it
  if `trunk` is installed).

Out of scope:
- Shadows, specular light, more than one light, sky: phase 3.
- Textures: M5. Whether engine shaders and their hot reload move into
  `hive-assets`, which the crate map says owns them: M5's plan.
- Anti-aliasing (MSAA, TAA): phase 3.
- Hot reload on the web (no file system): not planned. Hot reload of game
  code: M12.
- Frustum culling: phase 2. Keeping cube instances on the GPU between
  frames instead of converting and uploading the list each frame (about
  1 MB per frame for M3's 32³ chunk): M3 or M4, if measured.
- Mouse wheel, gamepads, analog input other than look: the milestone that
  needs them. Unaccelerated pointer motion on the web (winit 0.30 does not
  request `unadjustedMovement`): not planned.
- Movement as a deterministic pure function (ADR 0004, item 8): M9.
- Camera-relative rendering for worlds far from the origin: the ADR that
  extends 0010 when worlds get that large.
- Reference-image tests on CI: once there is a remote.

Defaults taken without asking:
- Fixed light in `cube.wgsl` as constants, so hot reload can tune them: sun
  direction (towards the sun) `normalize(0.3, 1.0, 0.5)`, ambient 0.25,
  diffuse 0.75, flat per-face normals, all in linear RGB. The GPU shade test
  mirrors them in Rust constants, commented as copies: changing the shader's
  constants for good updates that test (and the reference image).
- Field of view 70° vertical, near plane 0.05 m; `Depth32Float`, reverse-Z,
  infinite far plane (ADR 0010); no MSAA.
- Cubes are instanced with generated vertices: the 36 corners come from
  `vertex_index` in the shader (no vertex buffer), and one instance per cube
  comes from an instance vertex buffer, grown to the next power of two.
  Counter-clockwise front faces, back faces culled: the cheap choice for
  M3's many cubes; a camera inside a cube sees nothing of it.
- `CubeInstance` is 32 bytes with no padding: `center: [f32; 3]`,
  `size: f32`, `color: [f32; 4]` linear, alpha always 1 and unused in M2.
- Look conventions (ADR 0009, 0010): yaw turns about +Y, pitch about the
  camera's X, no roll; `rotation = Quat::from_euler(EulerRot::YXZ, yaw,
  pitch, 0.0)`; motion +x decreases yaw (turns right), +y decreases pitch
  (looks down); pitch clamped to ±89°.
- Sandbox: the cube at the origin, size 1, sRGB grey 0.8; the camera starts
  at `(2.5, 2.0, 4.0)` looking at it. Speed `1..=50` m/s, default 5;
  sensitivity `0.0001..=0.01` radians per unit, default 0.002. W/S along the
  full view (pitch included), A/D along the camera's X, Space/Left Shift
  along world Y; the sum of the held directions is normalised, then scaled,
  and a zero sum (W with S, Space with Left Shift) means no movement
  (`normalize_or_zero`).
- Capture: `CursorGrabMode::Locked`, falling back to `Confined`, cursor
  hidden; if both fail, stay uncaptured and log once. The capturing click
  and the releasing Escape are the engine's, never the game's. Toggling the
  panel does not release; the panel gets no pointer events while captured.
- Hot reload: on by default in debug builds (`Config::shader_reload`, default
  `cfg!(debug_assertions)`); each shader's path is its source path at compile
  time (`CARGO_MANIFEST_DIR`), and a path that does not exist is logged once
  and not watched. The watcher polls every 250 ms. An error stays on the
  panel until the next successful reload of that shader.
- naga validation uses the capabilities wgpu grants a device created with
  no optional features (what the renderer and the browser give), not
  `Capabilities::all()`; the implementer reads them from wgpu and records
  the set under Decisions.
- Reference comparison: a pixel differs when a channel differs by more than
  3; the test fails when more than 288 of the 57 600 pixels (0.5%) differ.
  The reference is rendered and checked on the adapter the gate uses on the
  owner's machine.
- New metric `render.scene`: preparing and encoding the cubes.

## Design

**`hive` (layer 4), headless (ADR 0010).** Depends on `glam` in every build,
re-exported as `pub use glam as math`. `frame.rs`:
`Camera { position: Vec3, rotation: Quat, fov_y: f32 }` (default: origin,
identity, 70° in radians), `Camera::look_at(position, target) -> Camera`
(+Y up), `Camera::forward()`; `Cube { center: Vec3, size: f32, color: Color
}`; `Frame { clear_color, camera, cubes: Vec<Cube> }`, no longer `Copy`;
`Frame::reset()` restores the defaults and keeps the `Vec`'s capacity, and
`Runner::present` calls it instead of assigning `Frame::default()`.

Mouse look (ADR 0009): `Look`, `Copy + Eq + Default`, storing two `f32` as
bits; `Look::new(Vec2)`, `Look::delta() -> Vec2`, `Look::ZERO`.
`TickInput::look: Look`. `PresentInput { alpha: f32, look: Look }`;
`Game::present(&self, input: &PresentInput, frame: &mut Frame)`.
`InputCollector::look(delta: Vec2)` adds, `pending_look()`, `take` moves the
sum into the `TickInput`, `focus_lost` clears it. `Runner::input_look` and
`Runner::present` passes `PresentInput { alpha, look: pending }`;
`screenshot` presents with alpha 0 and no look.

**`hive`, client.** `capture.rs`: `CursorCapture`, a state machine with no
window (`on_left_press(egui_took) -> Grab`, `on_grab_failed`, `on_escape`,
`on_focus_lost`, `on_lock_lost`, `is_captured`), which `app.rs` applies with
`set_cursor_grab` and `set_cursor_visible`, and which decides whether a
motion event (`DeviceEvent::MouseMotion`, which winit's web backend sends
for every pointer move, locked or not) reaches `Runner::input_look`. On the
web the browser leaves pointer lock by itself on Escape and winit reports
nothing, so the app asks `hive_platform::window::pointer_lock_lost()` each
frame (below) and calls `on_lock_lost`; this is how the engine's state
follows the real lock. The app converts `Frame` into a `hive_render::Scene`,
reusing one `Vec<CubeInstance>`. Hot reload: the app keeps a
`hive_platform::watch::FileWatcher` over `hive_render::SHADER_FILES` when
`Config::shader_reload` is on, and on a change reads the file, calls
`Renderer::reload_shader` through `hive_platform::window::block_on` (wgpu's
error scopes are per thread; this keeps push and pop on one), logs the
outcome, and hands the last error per shader to the panel, which shows it
in red under "Shaders".

**`hive-render` (layer 3).** Depends on `glam` too. `scene.rs`:
`Scene<'a> { clear: [f32; 3], camera: SceneCamera, cubes: &'a [CubeInstance]
}`, `SceneCamera { position, rotation, fov_y }`, `CubeInstance`
(`#[repr(C)]`, derives `Pod`), and `view_projection(&SceneCamera, aspect:
f32) -> Mat4` (`Mat4::perspective_infinite_reverse_rh` times the inverse of
the camera's transform). `Renderer::render` and `Offscreen::render` take
`&Scene` in place of `clear`. `frame.rs`'s pass list becomes: the scene pass
(clear color and depth to 0, then the cubes with depth test `Greater`),
then the egui pass. The depth texture lives beside the target and follows
its size. `cube.wgsl` is the cube pipeline's shader. Step 5 builds the cube
pipeline in one private constructor shared by `Renderer` and `Offscreen`,
so they cannot draw differently and step 8 has one place to rebuild.
Shaders (step 8): `ShaderFile { name, path }` and `SHADER_FILES` (`cube`,
`ui`), embedded with `include_str!` as now;
`reload_shader(&mut self, name, source) -> impl Future<Output = Result<(),
ShaderError>>` on `Renderer` and `Offscreen`: inside a
`push_error_scope(Validation)` it builds the new module and, for `cube`,
the cube pipeline, and swaps them in only if the scope pops with no error.
For `ui` it validates the module the same way (with a pipeline for the
format in use), then replaces the painter's module and clears its
per-format pipeline cache, which `prepare` refills as before.

**`hive-platform` (layer 3).** `watch.rs`, no feature:
`FileWatcher::new(paths)`, `poll(now: Instant) -> Vec<usize>` (indices of
files changed and stable since the last report; checks at most every
250 ms; a missing file keeps its last known state and is reported once it
reappears and is stable) and `read_to_string(path)`. On native it reads
`std::fs::metadata`; on the web `new` watches nothing and `read_to_string`
returns `io::ErrorKind::Unsupported`. In `window.rs`:
`pointer_lock_lost() -> bool`, defined from what the document reports
alone: true once after each `pointerlockchange` in which
`pointerLockElement` went from set to none, and once after each
`pointerlockerror` (the browser refused a request, which winit does not
report); always false on native. Both release the capture, so the engine
is never left "captured" without a lock. The `cfg` lives here only.

**Contracts.** Contract 6 (Game API) changes: `present`'s signature,
`TickInput::look`, `Frame`'s camera and cubes, `hive::math`. Contract 5 gains
`render.scene`. ARCHITECTURE.md also gains the space and look conventions
(ADR 0010, 0009), the capture rules, the fixed pass list, and a note in the
crate map that until M5 shader hot reload lives in `hive-platform` (the
watcher), `hive-render` (the reload) and `hive` (the wiring).

Dependencies:
- `glam` 0.34.3, default features (`std`); pure Rust, no `cfg`-gated
  platform code. Used by `hive` (every build) and `hive-render`. Why: ADR
  0001, 0010. Step 1 confirms the `wasm32-unknown-unknown` build through
  the gate's `clippy-wasm`.
- `bytemuck` gains the feature `derive` (already compiled through egui's
  dependency, now declared): `CubeInstance` derives `Pod` and `Zeroable`.
- `web-sys` gains the features `Event` and `EventTarget` if the
  `pointerlockchange` and `pointerlockerror` listeners need them (no new
  crate).
- `naga` 31.0.1, feature `wgsl-in`: a dev-dependency of `hive-render`, the
  version wgpu 31.0.1 already locks, so nothing new is built. Why: the
  shader validation test (roadmap).
- `png` (already a workspace dependency): a dev-dependency of `hive-render`,
  to read and write reference images.

## 1. feat(hive): put a camera and cubes in the frame
- Status: done
- Changes: workspace `Cargo.toml` (glam); `crates/hive` (`Cargo.toml`,
  `frame.rs`, `lib.rs`, `runner.rs`, `client/app.rs`, `client/screenshot.rs`);
  `docs/ARCHITECTURE.md` (headless `hive` depends on glam only; space
  conventions).
- Tests: `Camera::default` looks along −Z; `look_at` from `(0, 0, 5)` to
  the origin is the identity rotation, and from above looks down;
  `Frame::reset` restores every default and keeps the cubes' capacity.
- Decisions:
  - `client/app.rs` and `client/screenshot.rs` are unchanged: they read only
    `frame.clear_color`, which stays `Copy`, and `Frame::default()` still
    exists, so losing `Frame: Copy` broke nothing there.
  - `glam` is declared as `glam = "0.34.3"` (default features) in the
    workspace and as a plain `glam.workspace = true` in `hive`; the facade
    re-exports it with `pub use glam as math` in `lib.rs`, beside the other
    re-exports. `hive-render` gains it at step 5, where it is first used.
  - `Camera::DEFAULT_FOV_Y` is a public associated constant (70 degrees as
    `70.0_f32.to_radians()`, which is `const` on Rust 1.95), so the sandbox
    and tests can name the default instead of repeating the number.
  - `Camera::look_at` builds the rotation from an orthonormal basis (right
    `= forward x Y`, up `= right x forward`, back `= -forward`) through
    `Quat::from_mat3`. Two degenerate inputs are defined instead of
    panicking or returning NaN: a target straight above or below the position
    (right falls back to +X, the roll being free) and a target equal to the
    position (looks along -Z). Both have tests.
  - `Camera` and `Cube` are `Clone + Copy + Debug + PartialEq`; `Frame` is
    `Clone + Debug + Default + PartialEq` (not `Copy`, because of the `Vec`).
    `Camera` implements `Default` by hand since `fov_y` defaults to 70
    degrees, not 0.
  - `Frame::reset` assigns each field to its default and calls `Vec::clear`,
    rather than `*self = Frame::default()`, which would drop the allocation;
    the test checks the capacity survives. The existing runner test that
    checks `present` resets a dirty frame now dirties the camera and cubes
    too, so it proves `Runner::present` calls `reset`.
  - The `hive` crate docs (`lib.rs`) no longer say "depends on no other
    crate at all": they name glam, and list the space conventions as an
    invariant.

## 2. feat(hive): carry mouse motion to ticks and to present
- Status: done
- Changes: `crates/hive` (`input.rs`, `collector.rs`, `game.rs`,
  `runner.rs`, `simulation.rs`, `lib.rs`, the test games in `client/`);
  `examples/sandbox` (the new `present` signature only);
  `docs/ARCHITECTURE.md` ("Simulation and presentation", look conventions).
- Tests: the collector's sum, `take`, `pending_look` and `focus_lost`; a
  test game recording what `present` and `tick` receive (pending motion,
  then the same motion on the next tick); `Look` round-trips its values and
  `TickInput` stays `Eq`.
- Decisions:
  - `Look` and `PresentInput` live in `input.rs` beside `TickInput`, and are
    exported from the crate root. `PresentInput` is `Clone + Copy + Debug +
    Default + PartialEq` (not `Eq`: `alpha` is a float); `Look` is `Clone +
    Copy + Debug + Default + Eq`, its two `u32` fields private, built with
    `Look::new(Vec2)` and read with `Look::delta`; both are `const fn`, so
    `Look::ZERO` is a plain constant. `Look::default() == Look::ZERO`.
  - Comparison is by bits: `0.0` and `-0.0` are different `Look`s, which the
    docs say. The collector's sum starts at `+0.0`, so a tick with no motion
    carries `Look::ZERO` and `TickInput::default()` comparisons in existing
    tests still hold.
  - `InputCollector::look` ignores a delta with a NaN or an infinity
    (`Vec2::is_finite`), as `set_param` ignores NaN: one broken device event
    must not poison the sum, and with it the game's view, for good. The plan
    did not say; no test of the capture depends on it.
  - The collector does not know about capture: whether motion counts is the
    app's decision (step 3), as ADR 0009 puts it. `Runner::input_look` only
    forwards.
  - `Simulation::present` takes `&PresentInput` too (the plan names only
    `Game::present` and `Runner::present`); it is a pass-through, and keeping
    `alpha: f32` there would have meant rebuilding the struct. `Game` imports
    `PresentInput` from the crate root.
  - `Runner::present` builds `PresentInput { alpha: clock.alpha(), look:
    collector.pending_look() }`. `screenshot` still calls `Runner::present`,
    which gives alpha 0 and a zero look there since nothing feeds the
    collector; its docs say so, and its test game now asserts both, instead
    of a separate code path as the plan's wording ("presents with alpha 0 and
    no look") might suggest.
  - Tests: the collector's three cases (sum and `take`, `focus_lost`, the
    non-finite delta); in `Runner`, the test game keeps the look it was
    presented with in a `Cell` (`present` is `&self`) and proves `present`
    sees the pending motion, repeated presents see the same, a frame owing no
    tick leaves it pending, the tick that follows receives exactly it, and
    afterwards it is zero; a second test proves a frame of three ticks gives
    the motion to the first only; a third that `focus_lost` empties what
    `present` and the next tick see. `Look` round-trips bit for bit (including
    `-0.0` and `f32::MAX`) and `TickInput: Eq` is asserted at compile time
    and by comparison.
  - The sandbox changed only in the `present` signature and its tests (a
    helper `at(alpha)` builds a `PresentInput` with no look).
  - ARCHITECTURE.md gets a "Look conventions" paragraph after the space
    conventions, rather than inside them, since it is about input.

## 3. feat(hive): capture the cursor for mouse look
- Status: done
- Changes: workspace `Cargo.toml` (`web-sys` features, if needed);
  `crates/hive-platform/src/window.rs` (`pointer_lock_lost`);
  `crates/hive/src/client` (`capture.rs`, `app.rs`, `debug.rs`);
  `docs/ARCHITECTURE.md` (capture rules beside the panel's input rules).
- Tests: the `CursorCapture` cases of "Done when". The web path is checked
  by hand (owner).
- Decisions:
  - `hive-platform` gains `wasm-bindgen` (already in `[workspace.dependencies]`,
    unused until now; no new crate in the lockfile) as an optional wasm32
    dependency behind the `window` feature: `Closure` for the two document
    listeners cannot be had through `web-sys` alone. `web-sys` gains `Event`
    and `EventTarget`, as the plan allowed.
  - `pointer_lock_lost` installs its listeners on its first call (lazily),
    instead of an init function nobody would have to remember; the app calls
    it at the start of every frame and window or motion event, which is before
    any lock request. State is three thread-local `Cell<bool>`s (`LOST`,
    `WATCHING`, `LOCKED`): the page has one thread, and the closures are
    leaked on purpose since they live as long as the page. `LOCKED` is how
    "set to none" is told from "none to set" on `pointerlockchange`.
  - The lock ending because the engine asked for it (our own release calls
    `exit_pointer_lock`) also sets the flag; `on_lock_lost` while uncaptured
    changes nothing, so the echo is harmless. One residual race, not handled:
    a click that captures again before that echo arrives is released by it,
    and the user clicks once more.
  - `CursorCapture` has the plan's methods, with `Grab` as `Capture | None`
    (the click was the engine's, or it goes on to the usual rules).
    `on_escape`, `on_focus_lost` and `on_lock_lost` return a `bool`: whether it
    was captured (for Escape: the engine took the key). `on_grab_failed`
    returns whether it is the first refusal, so the log says it once without
    a fourth `bool` in `App` (clippy `struct_excessive_bools`); `CursorCapture`
    is `Copy`, and `is_captured` takes `self`.
  - A press is optimistic: `on_left_press` already counts as captured, and
    `on_grab_failed` undoes it. On the web `Locked` always returns `Ok` (the
    answer comes later as `pointerlockerror`, which `on_lock_lost` handles).
  - The pointer-event filter `hidden_from_egui` lives in `capture.rs` with the
    rules, though it names winit's `WindowEvent` (the state machine itself does
    not). While captured egui gets no cursor, wheel, touch, gesture or button
    press events, but does get button releases: egui saw the capturing press
    (the app cannot know before egui answers that it is not egui's), and
    without the release it would think the button still down. Not asked by the
    plan; `app.rs` also pushes `egui::Event::PointerGone` on capture so the
    panel stops showing a hover.
  - Escape is handled at the top of `window_event`, before `feed_panel`: a
    non-synthetic press while captured releases and returns, so it reaches
    neither egui nor the game. Its release, and key repeats, reach the game
    afterwards, where the collector ignores them (a release of a button not
    held, a repeat). A synthetic Escape (Windows sends them on focus change)
    never releases.
  - Only the left button captures, and it is checked before the existing
    button routing, so the capturing click is dropped for the game and its
    release still passes (the collector ignores it).
  - Motion goes through `ApplicationHandler::device_event`
    (`DeviceEvent::MouseMotion`, `f64` pair to `Vec2` of `f32`), which the app
    did not implement before.
  - Cursor visibility: egui-winit sets the cursor only when its icon changes,
    and while captured the icon does not, so it does not unhide the cursor. A
    release sets `CursorGrabMode::None` and visible, ignoring the grab result
    (a lock the browser already left has nothing to report).
  - The tests are the `CursorCapture` cases of "Done when" (press taken or
    not by egui, press while captured, Escape both ways, focus loss, lock
    loss and its echo, both grab modes refused and the later retry, motion
    never counted outside the captured state across every way out) plus the
    event filter, built with `DeviceId::dummy()` (safe in winit 0.30.13). The
    app glue (`app.rs`) and `pointer_lock_lost` have no test: they need a
    window or a browser.

## 4. test(render): validate every wgsl file with naga
- Status: done
- Changes: workspace `Cargo.toml` (naga); `crates/hive-render`
  (`Cargo.toml`, a test module).
- Tests: walks `crates/` from the workspace root, parses and validates each
  `.wgsl` (`ui.wgsl` today) with the capabilities of the defaults; a broken
  source fails with its line in the message.
- Decisions:
  - The module is `crates/hive-render/src/shader_validation.rs`, declared
    `#[cfg(test)]` in `lib.rs`, and inside the crate (not an integration test)
    so that step 8 can check `SHADER_FILES` against the same walk.
  - Capabilities: `MULTISAMPLED_SHADING | CUBE_ARRAY_TEXTURES |
    LINEAR_INTERPOLATION`, read from `wgpu-naga-bridge` 31.0.1
    (`features_to_naga_capabilities`): with no optional feature requested,
    every capability comes from a feature and is off, except these three,
    which come from downlevel flags that a WebGPU-compliant adapter
    (`DownlevelFlags::compliant()`) has. Not `Capabilities::default()`, which
    lacks `LINEAR_INTERPOLATION`. Validation uses `ValidationFlags::all()`,
    as wgpu does when it creates a shader module.
  - `naga` is declared with `features = ["wgsl-in"]` only (its default is
    empty); wgpu already builds it that way, so the lockfile gains no package,
    only the edge from `hive-render`.
  - The walk starts at `CARGO_MANIFEST_DIR/..` (the `crates/` directory), so a
    shader added to any crate is covered with no list to update. It asserts
    that `hive-render/src/ui.wgsl` was found, so an empty or misrooted walk
    cannot pass silently; `examples/` has no shader and is not walked (the
    plan says `crates/`).
  - Messages come from naga's `emit_to_string_with_path` with the file's
    path, which carries `path:line:col` and the source excerpt, for parse and
    validation errors alike; all failing files are reported in one failure.
  - Tests of the checker itself: a valid source; a syntax error, a type
    error (caught by the parser's lowering) and a validation error (an
    unsized `uniform` array, which has a span; a vertex shader without
    `@builtin(position)` also fails validation but without a line, so it
    does not prove the message) each name their file and line; and `enable
    f16` is refused, which proves the capability set is not `all()`.

## 5. feat(render): draw lit cubes with a depth buffer
- Status: done
- Changes: workspace `Cargo.toml` (bytemuck `derive`); `crates/hive-render`
  (`Cargo.toml`, `scene.rs`, `cube.wgsl`, `frame.rs`, `renderer.rs`,
  `offscreen.rs`, `metrics.rs`, `lib.rs`); `crates/hive/src/client`
  (Frame → Scene); `docs/ARCHITECTURE.md` (pass list, `render.scene`).
- Tests: the projection cases; the GPU cases of "Done when" (centre shade
  from the mirrored constants, behind the camera, depth order, inside a
  cube, no cubes).
- Decisions:
  - glam 0.34 removed `Mat4::perspective_infinite_reverse_rh` (the name the
    plan and ADR 0010's design use; its changelog: the `Mat4` projections
    deprecated since 0.31 are gone). `view_projection` calls
    `glam::camera::rh::proj::directx::perspective_infinite_reverse`, the
    module whose clip space is WebGPU's (depth 0 to 1, +Y up) with a
    right-handed view space; same matrix, new path. The ADR's decision is
    unchanged.
  - Files not named by the plan: `cube.rs` (the `CubePainter`: pipeline,
    camera uniform, instance buffer; the one constructor `CubePainter::new`
    both `Renderer` and `Offscreen` call, with the color format as its only
    argument, which step 8 rebuilds from) and `depth.rs` (`DepthBuffer`, with
    `DEPTH_FORMAT = Depth32Float` and `DEPTH_CLEAR = 0.0`). Keeping them out
    of `frame.rs` leaves that file as the pass list only.
  - `Renderer` keeps `depth: Option<DepthBuffer>` and asks
    `DepthBuffer::view_for(slot, device, size)` for each frame, with the size
    of the acquired surface texture: the buffer follows what is really drawn
    to, not a size the renderer tracks beside it. `Offscreen` creates its
    buffer once (its texture never changes size) and goes through the same
    `view_for`.
  - `GrowBuffer` of the egui painter (`ui.rs`) is now `pub(crate)` with a
    `pub(crate)` `buffer`, `new` and `reserve`, and the instance buffer uses
    it: the same "next power of two, never shrinks" rule, one implementation.
    Starts at 64 cubes (`INITIAL_CUBES`), so the sandbox and the tests never
    reallocate; the test with 129 cubes crosses it.
  - `encode_frame` takes the two painters as separate arguments
    (`&mut CubePainter`, `&mut UiPainter`); a struct to carry them was tried
    and clippy (`needless_pass_by_value`) showed it only added a type.
    `FrameTarget` gains `depth_view`.
  - `RENDER_SCENE` is recorded on every frame, with or without cubes: the
    scene pass (clear, depth clear) always exists, unlike the ui pass. It
    covers `CubePainter::prepare` (uniform and instance upload) and encoding
    the pass. It is a public constant beside the other three.
  - The depth is stored as `Discard`: nothing reads it after the scene pass
    (the ui pass has no depth attachment). Cleared to 0 (infinity under
    reverse-Z), the test is `Greater`, writes are on.
  - Nothing is uploaded and no draw is issued for an empty cube list (a
    `write_buffer` of zero bytes is a validation error); the camera uniform is
    then also not written, since nothing reads it.
  - `view_projection` takes a rotation that is not finite or has (almost) no
    length as the identity, and normalizes any other: a game's bad quaternion
    must not blank the picture with NaN. glam 0.34's `Quat` has no
    `try_normalize`, so the test is `is_finite() && length_squared() >
    f32::MIN_POSITIVE`. The view matrix is the inverse rigid transform built
    from the conjugate rotation (`Mat4::from_rotation_translation(inv, inv *
    -position)`), not `Mat4::inverse`. Mat4 is not `Pod` without glam's
    `bytemuck` feature, so the uniform is written from `to_cols_array()`; no
    feature added.
  - `NEAR_PLANE = 0.05` is a `pub(crate)` constant of `scene.rs`; the plan
    gives the value, the projection tests use the constant.
  - Shader: the cube's corners come from arithmetic on `vertex_index`, not
    from constant arrays (naga/WGSL want a `var` to index a constant array
    with a runtime value): face `i / 6`, axis `face / 2`, sign `face % 2`; for
    the positive face of axis `a` the next two axes cyclically are `across`
    and `up` with `across x up = normal` (so the triangles are
    counter-clockwise from outside), and a negative face swaps them. The six
    shades test (a camera on each side of a cube, the centre pixel) proves the
    winding and the normals of all six faces at once. `normal` and `color`
    are `@interpolate(flat)`. The sun is `normalize(vec3(0.3, 1.0, 0.5))` as a
    WGSL `const` (naga evaluates it at compile time).
  - The instance layout is attributes `0 => Float32x3, 1 => Float32, 2 =>
    Float32x4` over `CubeInstance` (32 bytes, `repr(C)`, `Pod`); a test pins
    the size and alignment.
  - `Scene` is `Clone + Copy + Debug`, `SceneCamera` `Clone + Copy + Debug +
    PartialEq`, `CubeInstance` adds `Pod + Zeroable`. `hive-render` does not
    re-export glam: `hive` and `hive-render` use the same workspace version.
  - In `hive`, `client/scene.rs` has `scene_of(&Frame, &mut Vec<CubeInstance>)
    -> Scene`, used by `app.rs` and `screenshot.rs`, so the window and the
    screenshot convert alike; `App` keeps the `Vec`. A test checks each field
    arrives and that the `Vec` is replaced, not appended.
  - Test helpers added to `test_support.rs`: `linear_to_srgb_byte`,
    `origin_camera`, `clear_scene`; the M1 clear tests only changed their
    call to `render(&clear_scene(..))` and pass unchanged.
  - GPU tests (64x64 target in `cube.rs`): the centre shade (constants
    mirrored in the test, marked as copies), all six faces, behind the
    camera, two cubes in both orders (nearer wins) plus the farther one
    showing beside the nearer, inside a cube, 129 cubes (buffer growth), and
    `render.scene` recorded without cubes. In `depth.rs` a test that
    `view_for` keeps a buffer of the same size and replaces one of another.
    `hive` gets a screenshot test that a game's cube reaches the picture.
  - The step does not touch the sandbox, so it draws no cube yet; to see the
    result the sandbox's `present` was temporarily given a camera, a grey
    cube, a red one and a ground (a 20 m cube), screenshotted as `clear` and
    `panel`, then restored with `git checkout`. The picture showed the cube
    with three distinct grey shades (top lightest, left mid, right
    darkest), correct perspective, the red cube beside it, the ground
    hiding what is behind it, and the `render.scene` row (0.022 ms) on the
    panel.

## 6. feat(sandbox): fly around a lit cube
- Status: done
- Changes: `examples/sandbox/src/main.rs` (camera state: position, previous
  position, yaw, pitch; the actions and parameters of the defaults; Space →
  P for pause; scene `clear` → `cube`); `CLAUDE.md` (scene names).
- Tests: the sandbox cases of "Done when"; `present` shows the latest yaw
  and pitch plus the pending look through the same clamp (not
  interpolated) and interpolates position; existing tests renamed with the
  scene.
- Decisions:
  - `README.md` is also edited (not in the plan's list): its sandbox
    paragraph said Space pauses, which this step makes false, and it now
    names the flight keys.
  - The sandbox imports glam only through `hive::math` (`Vec3`, `Quat`,
    `EulerRot`), so its `Cargo.toml` is unchanged and it still depends on
    `hive` alone.
  - Actions, in the order `init` declares them: `sandbox:pause` (P),
    `interpolate` (I), `forward` (W), `back` (S), `left` (A), `right` (D),
    `up` (Space), `down` (Left Shift), `fast` (Left Control). Parameters are
    declared after the two existing ones (`saturation`, `value`, then `speed`
    `1..=50`, default 5, and `sensitivity` `0.0001..=0.01`, default 0.002), so
    the existing indices hold.
  - Two free functions hold the view maths so the tick and `present` cannot
    differ: `turned(yaw, pitch, look, sensitivity)` (yaw minus `x *
    sensitivity`, pitch minus `y * sensitivity` clamped to `MAX_PITCH`, 89
    degrees) and `orientation(yaw, pitch)` (`Quat::from_euler(YXZ, yaw,
    pitch, 0)`); a third, `wish_direction`, sums the held keys and calls
    `normalize_or_zero`. Opposite keys cancel exactly (the two vectors are
    negatives), so W with S is a zero vector, not a rounding residue.
  - `yaw` is wrapped to `0..TAU` by `rem_euclid` on every turn, so a long
    session does not lose `f32` precision; the rotation is the same. Pitch
    needs no wrap.
  - The start yaw and pitch are computed in `Sandbox::new` from the
    direction to the origin (`atan2` and `asin`, inverting the view vector of
    `orientation`) instead of written as numbers, so the start position is
    the one constant; a test checks the start view looks at the cube.
  - The tick order is: previous values saved, actions, parameters, hue, then
    turn, then move (the plan's "turn before it moves"); the speed and
    sensitivity of a tick are the ones that tick's parameters just set.
    `present` uses the sensitivity as of the last tick, so the one frame
    between a slider change and the next tick shows pending motion at the old
    sensitivity.
  - The `I` toggle also switches off the position interpolation, not only the
    hue's: the plan says only "interpolates position", but a toggle named
    interpolation that left the camera smooth would hide, at a low tick rate,
    what it is for. Orientation is never interpolated, either way.
  - Speed of a tick is `speed * fast / tick_hz`, with `tick_hz` stored from
    `setup.tick_rate()` in `init` (a `u32` like the rate, converted to `f32`
    at use); `FAST_FACTOR = 4`, from the plan.
  - The screenshot scenes keep M1's 26 ticks, renamed `SCENE_TICKS`, so the
    background of `cube` is exactly the background of M1's `clear`
    (`(204, 143, 82)`), as "Done when" asks.
  - Tests: the two scene tests keep their corner and 1% checks, plus the
    centre pixel of `cube` differing by more than 30 from the background; the
    movement tests drive a `Runner` (button events and `input_look`, one
    `step` per tick), so they go through the collector as the window does,
    and read the camera through `present`. The clamp test pushes 200 radians
    of motion both ways and checks `present`'s view, the tick's pitch, and
    that the view after the tick equals the view shown before it.
  - Rotations are compared by `abs(dot) > 1 - 1e-6`, not by
    `Quat::angle_between`, whose `acos` turns a rounding error of 1e-7 into
    5e-4 near equality (found when the first version failed); turn sizes use
    `angle_between` with a 1e-3 tolerance, where it is well-conditioned.
  - Screenshots, looked at: `cube` shows the cube in the middle of the orange
    background with three shades (top lightest, front mid, right darkest) and
    correct perspective; `panel` is the same with the panel, now with the four
    sliders and a `render.scene` row (0.019 ms).

## 7. feat(platform): watch files for changes
- Status: done
- Changes: `crates/hive-platform` (`watch.rs`, `lib.rs` docs, which drop "no
  file access yet").
- Tests: the watcher cases of "Done when", on temporary files, with
  `File::set_modified` and explicit `Instant`s instead of sleeping.
- Decisions:
  - `read_to_string` is a free function of `watch`, not a method: it needs no
    watcher state, and the app reads a file after `poll` named its index.
    `FileWatcher::new` takes `impl IntoIterator<Item = impl AsRef<Path>>`, so
    the app can pass `SHADER_FILES` paths (`&str`) and tests `&PathBuf`.
  - Polling `std::fs::metadata`, no notification crate (`notify`): the same
    code on every OS, no new dependency, and four checks a second on a few
    files costs nothing. `POLL_INTERVAL` (250 ms, the plan's value) is a
    public constant so the app and the tests share it.
  - A file's version is its modification time and its size together (`Stamp`),
    so an edit that keeps one of them is still seen; a file system that
    reports no modification time falls back to the size alone.
  - Per file the watcher keeps `reported` (version last reported, or present
    at `new`), `candidate` (a new version seen once) and `was_missing`. A
    version is reported when it is seen twice in a row at two checks; a
    different one in between restarts the wait. A change undone before it is
    reported (back to `reported`) is never reported. `was_missing` makes a
    file deleted and recreated with the same time and size (possible on a
    file system with coarse timestamps) still count as one change; while
    missing, the last known version stays the reference and nothing is
    reported. A file missing at `new` is reported once when it appears.
  - The throttle uses `saturating_duration_since`, and a call that is too
    early does not move `last_check`, so a caller polling every frame still
    checks every 250 ms and not later. The first call always checks.
  - On the web `new` creates no entries and `poll` returns an empty list;
    `stamp` returns `None` there (never called) so `poll` has no `cfg`. The
    watcher is not behind the `window` feature (the plan says no feature):
    a headless tool may want it too.
  - Tests use a directory of their own under `std::env::temp_dir()` named by
    process id and test, removed on drop, instead of adding `tempfile` (not in
    the plan's dependency list). The tests are `cfg(not(wasm32))`, as they
    need files. Modification times are set with `File::set_modified` and the
    `Instant`s are `start + POLL_INTERVAL * n`, so no test sleeps.
  - `lib.rs` docs: the "no file access yet" line is replaced by what the
    crate still leaves out (decoding and caching assets, `hive-assets`, M5),
    and `watch` is added to "What it does". `docs/ARCHITECTURE.md` already
    lists "file access" for this crate; its hot-reload text is step 9's.

## 8. feat(render): reload shaders while running
- Status: done
- Changes: `crates/hive-render` (`shaders.rs`: `ShaderFile`, `SHADER_FILES`,
  `ShaderError`; `reload_shader` on `Renderer` and `Offscreen`; the `ui`
  painter's module swap and cache clear); the naga test also checks that
  `SHADER_FILES` lists every `.wgsl` of the crate.
- Tests: the reload cases of "Done when" (a `cube` source that outputs a
  constant red; a `ui` source that does the same, after a frame has cached
  the pipeline; a source with a type error; an unknown name).
- Decisions:
  - The code lives in one new file, `shaders.rs`, which the plan names for
    `ShaderFile`, `SHADER_FILES` and `ShaderError`, and which also holds the
    embedded sources (`CUBE_SOURCE`, `UI_SOURCE`, `include_str!` moved out of
    `cube.rs` and `ui.rs`), `create_module`, `checked` (the error scope) and
    `reload` (the one function `Renderer::reload_shader` and
    `Offscreen::reload_shader` both call, so they cannot differ).
  - `reload_shader` is an `async fn` on both types, not a function returning
    `impl Future`: same thing to callers, and the bodies are the same one-line
    call to `shaders::reload`.
  - `SHADER_FILES` is `&[ShaderFile]` (a slice constant), so adding a shader
    is one entry. Paths are `concat!(env!("CARGO_MANIFEST_DIR"), "/src/x.wgsl")`:
    absolute, the source path at compile time as the plan says; a test reads
    each and checks it equals the embedded source.
  - The error message is not wgpu's error text: for a bad module wgpu's scope
    says only "Concrete error is available via `get_compilation_info`". So
    `checked` reads the module's compilation info and `ShaderError::Invalid`
    carries one `line:column: text` per error (lines of the source given, from
    1); an error with no place in the source (a pipeline that needs an entry
    point the module lacks) has no such message and falls back to the scope's
    own text. `build_pipeline` and `UiPainter::build` therefore return the
    module with the pipeline, so `checked` can ask it.
  - `ShaderError` has two variants, `Unknown(name)` and `Invalid(message)`;
    derives `Clone, Debug, PartialEq, Eq` so the app can keep the last error
    per shader and the panel test can compare. It implements `Display` and
    `Error`. The unknown name is decided by the `match` on the name in
    `reload`, before the device is touched.
  - `CubePainter` keeps its pipeline layout and color format (new fields) so a
    reloaded shader gets a pipeline of the same shape; `build_pipeline` makes
    it and `set_pipeline` swaps it, in two calls because the error scope sits
    between them. The camera uniform, bind group and instance buffer are kept.
  - `UiPainter::replace` clears the pipeline cache as the plan says and then
    inserts the pipeline that was built to validate the module, for the format
    in use: it is a pipeline for that format from the new module anyway, and
    dropping it would only compile it a second time on the next frame. Other
    formats come back through `prepare`, as before. The ui module is validated
    with the format the egui pass draws in (`ui_format`, which on the web may
    be the sRGB fallback; the entry point differs by format).
  - Only validation errors are scoped (`ErrorFilter::Validation`); an out of
    memory error is the device's to report, as at every other allocation.
  - The "every `.wgsl` of the crate is in `SHADER_FILES`" check is a second
    test in `shader_validation.rs` (it already walks the files), over the
    files under `hive-render`, comparing canonical paths so the separators
    `concat!` mixes on Windows do not matter.
  - Tests are in `shaders.rs` on `Offscreen`: the red sources are the shipped
    sources with one `return` replaced (`edited` fails if the text is gone, so
    a shader edit cannot turn them into no-ops). Beyond the plan's four cases:
    the shipped source reloads to an identical picture; a source that is valid
    WGSL but has no `fs_main` is refused (proves the pipeline is inside the
    scope, not just the module); a refused `ui` source leaves the old
    rectangle; a good reload right after a refused one works (no error leaks
    out of the scope); the type error's message starts with the line of the
    mistake. The `ui` tests pass the textures to the first frame and an empty
    delta to the second, as egui sends them once.
  - `lib.rs` docs gain a "Shader reload" bullet. `docs/ARCHITECTURE.md` waits
    for step 9, which the plan assigns the hot reload text.

## 9. feat(hive): hot-reload shaders on desktop
- Status: done
- Changes: `crates/hive` (`Config::shader_reload`, `client/app.rs`,
  `client/panel.rs`); `examples/sandbox/src/main.rs` (its `Config` literal
  gains `..Config::default()`, so the new field takes its default);
  `docs/ARCHITECTURE.md` (hot reload, and where it goes at M5).
- Tests: the panel shows a shader error and hides it after a success (panel
  function on plain data). The reload itself is checked by hand (owner).
- Decisions:
  - `Config::shader_reload` is a plain `bool` (default `cfg!(debug_assertions)`,
    as the plan's defaults say); `Config` stays `Eq`. `run` hands it to
    `App::new` as a sixth parameter. On the web the app never creates the
    watcher (`shader_reload && !IS_WEB`), so a debug build in the browser
    logs no warning about missing paths (`Path::is_file` is false there for
    every path); the field's docs say it has no effect on the web.
  - The watcher and its files are `ShaderWatch` in `app.rs`: `FileWatcher`
    reports an index, so it keeps the `ShaderFile` of each index beside it.
    Paths that are not files at startup are logged once (`warn`) and left out
    of both lists (the plan says "not watched"; the watcher alone would
    report a missing file when it appears), and with none left there is no
    `ShaderWatch`. A file created after startup is therefore not picked up
    until the next run: a source tree does not gain shader files while the
    program runs, and `SHADER_FILES` is checked against the tree by a test.
  - `reload_shaders` runs at the top of each `redraw`, after the sleep check
    and before the frame's present and render, so a saved shader shows in the
    next frame drawn, and a sleeping (minimized) window reloads on waking.
    The watcher's own 250 ms throttle makes the per-frame call cheap, and the
    renderer not existing yet means no poll (an edit made meanwhile is
    reported at the first poll after it exists).
  - A file that cannot be read (deleted again, not UTF-8) is an error like a
    compile error: logged, kept for the panel as `cannot read <path>: <io
    error>`, and cleared by the next good reload of that shader. A `None` from
    `block_on` (web only, where `ShaderWatch` does not exist) is skipped.
  - The panel's data: `PanelData::shader_errors: &[ShaderFailure]`, with
    `ShaderFailure { name: &'static str, message: String }` and
    `ShaderFailures`, the last failure of each shader (`fail` replaces,
    `succeed` clears, `as_slice` lists in the order of first failure). The
    type lives in `panel.rs` and not in `app.rs` so that the one rule the
    plan asks for (an error shows until that shader's next success, and only
    that one's) is tested on plain data, with the drawing. Messages are
    `ShaderError`'s `Display` text, which keeps the compiler's
    `line:column: text` lines.
  - The panel draws a "Shaders" collapsing header, open by default, after
    "Game", only when there is a failure; per failure the shader's name in
    bold and the message in monospace red (`SHADER_ERROR`, an alias of
    `OVER_BUDGET`: one red for "this needs attention"). `DebugPanel::run`
    takes the slice; `screenshot` passes `&[]` (no hot reload there).
  - Tests added (`panel.rs`): an error is drawn in red after a failure, a
    success of another shader does not clear it, a success of its own does
    (the header and the message are gone), and no failure draws no header;
    a second failure of a shader replaces its first, and clearing an absent
    one is harmless. `app.rs` has no test: it needs a window and a GPU
    (the plan leaves the reload to the owner, below).
  - `docs/ARCHITECTURE.md`: a "Shader hot reload" paragraph (the watcher, the
    scoped rebuild, the error on the panel, what the naga test guards), the
    crate-map note that until M5 the pieces live in `hive-platform`,
    `hive-render` and `hive`, "file access and watching" in the
    `hive-platform` row, and an entry point.
  - Manual check for the owner (debug build, `cargo run -p sandbox`): save
    `crates/hive-render/src/cube.wgsl` with a changed `AMBIENT` or sun value
    and the cube changes within a second; add a typo and the panel shows
    "Shaders / cube" and the line:column message in red, the log has an
    `error`, and the last good picture keeps drawing; fix it and the section
    disappears and the log says `shader cube reloaded`. The same with
    `ui.wgsl` (the panel's own colors, say). Also try an editor that saves by
    deleting and recreating the file.

## 10. test(render): compare the lit cube with a reference image
- Status: done
- Changes: `crates/hive-render` (`Cargo.toml`: `png` dev-dependency;
  `test_support.rs`: `assert_matches_golden`, the `lit_cube` test);
  `tests/golden/lit_cube.png`; `CLAUDE.md` (reference images are plain
  PNGs, ADR 0011) and `docs/ROADMAP.md` (M5 decides LFS for assets only).
- Tests: the comparison's own cases; `lit_cube`: 320×180, the cube of size 1
  at the origin seen from `(1.8, 1.4, 2.4)` so three faces show three shades,
  clear sRGB `(0.1, 0.1, 0.12)`.
- Owner stop: the implementer never writes the reference. The first run
  writes `lit_cube.new.png` and fails; the step is last so that nothing
  depends on it, and `/build-milestone` stops after its review to show the
  image to the owner, who accepts it by moving it over `lit_cube.png`. Only
  then does the gate pass and the step get committed.
- Decisions:
  - The comparison and the `lit_cube` test are in `test_support.rs`, as the
    plan says, the first as `assert_matches_golden(name, width, height,
    rgba)` (a panic) over `compare_with_golden(dir, ...)` (an `Err` message),
    so the comparison's own tests can point it at a temporary directory
    instead of `tests/golden/`, and read the message. Their `TempDir` is a
    few lines under `std::env::temp_dir()` named by process id and test, since
    no `tempfile` dependency is planned.
  - Constants (from the plan's "Reference comparison"): a pixel differs when a
    channel differs by more than `GOLDEN_CHANNEL_TOLERANCE = 3`; the picture
    fails over `pixels / GOLDEN_DIFFERING_DIVISOR` (200) differing pixels, which
    is 288 for 320x180 and scales with other sizes (integer division, so a
    tiny picture tolerates none). The comparison tests use that size.
  - Beyond the plan's cases: a difference of 3 in every channel of every
    pixel passes (the per-channel boundary); a reference that is not a PNG,
    or not 8-bit RGBA, is an error and does not write `.new.png` (the picture
    is not what is wrong); a match deletes a stale `<name>.new.png`, so an
    old rejected picture does not wait beside an accepted one; a rejected
    picture is checked to be the one written (decoded and compared).
  - ADR 0011's 50 KB limit is enforced: a reference over it fails the test
    (`GOLDEN_MAX_BYTES`), with no `.new.png`. The first picture is 1 033 bytes.
  - The comparison creates `tests/golden/` when it writes a `.new.png`: the
    directory does not exist until the owner accepts the first picture, and
    Git does not keep empty ones.
  - `golden_dir` goes up two ancestors of `CARGO_MANIFEST_DIR` instead of
    joining `../..`, so the paths in the failure message have no `..`.
  - `lit_cube` builds its camera with a local copy of `hive::Camera::look_at`
    (this crate cannot depend on `hive`), as `srgb_to_linear` is already
    copied here. Cube colour is sRGB grey 0.8, the sandbox's, converted to the
    linear value `CubeInstance` takes. It renders through `Offscreen` with no
    panel, so the picture is the cube shader, the view and the depth test only.
  - Seen in the first `lit_cube.new.png`: background `(26, 26, 31)` (the
    clear: sRGB 0.1, 0.1, 0.12), the cube about 60 px wide in the middle with
    its top `(194, 194, 194)`, the +Z face to the left `(159, 159, 159)`
    and the +X face to the right `(141, 141, 141)`; the shades match the
    light of `cube.wgsl` (the sun's `y` dominates, then `z`, then `x`). Not
    accepted by the implementer: `tests/golden/lit_cube.png` does not exist
    and `lit_cube` fails until the owner moves the `.new.png` over it.
  - `CLAUDE.md` says reference images are plain PNGs of at most 50 KB (ADR
    0011) and that the M5 LFS rule is for other binary assets; the roadmap's
    M5 line says LFS is decided for assets, reference images staying plain.
    `docs/ARCHITECTURE.md` says nothing of reference images, so it is
    unchanged.
