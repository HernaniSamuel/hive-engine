# Plan: M1 Diagnostics and debug UI

Status: Approved
ADRs: 0006, 0007, 0008
Implementer model: sonnet
Base: 563ede47a1ef2ed4bd322f7c44fe68939e094b6a
Goal: `hive-diagnostics`, the quality-settings pattern, an egui debug panel,
and the sandbox's screenshot mode (render a fixed scene, save a PNG, exit).

You see:
`cargo run -p sandbox` opens the hue-turning window of M0 with a debug panel
in its top-left corner: FPS, frame time (mean and max over the last second),
a table of per-scope timings in name order (`frame`, `frame.work`,
`present`, `render`, `render.acquire`, `render.submit`, `render.ui`, `sim`,
`ui`) and the gauge `sim.ticks`; under "Settings", the `render` group with a `vsync` checkbox;
under "Game", the sliders `sandbox:saturation` and `sandbox:value`, which
change the clear color within a tick. The key left of `1` (`Backquote`
physically; `'` on ABNT2) hides and shows the panel. `trunk serve
examples/sandbox/index.html` shows the same in a browser.
`cargo run -p sandbox -- --screenshot <scene>` writes
`target/screenshots/<scene>.png` without opening a window, and exits. Scenes:
`clear` (the clear color at a fixed tick, no panel) and `panel` (the same
with the debug panel, its table filled with the real timings of the
screenshot's own frames). Agents use them from step 6 on.

Done when:
- `sh scripts/check.sh` passes; the layer test passes with `hive-render` and
  `hive` depending on `hive-diagnostics`.
- Metric names: `Metric::new` accepts `frame`, `render.ui`, `a_1.b2`, and
  panics on `""`, `Frame`, `.a`, `a.`, `a..b`, `a-b`; a `const` with a bad
  name fails to compile (a `compile_fail` doctest).
- `Metrics`, fed frames at known instants: mean and max exact; a metric
  recorded twice in a frame counts as the sum; frames older than 1 s, or
  beyond the newest 1024, are dropped; a metric absent from a frame does not
  count that frame as zero.
- Parameters: each `SetupError` case has a test; the first `TickInput`
  carries every default; a change reaches exactly the next tick; values are
  clamped to the range and NaN is ignored.
- GPU tests (`cargo test`, desktop): an offscreen frame cleared to
  `Color::from_srgb(0.2, 0.4, 0.6)` reads back `(51, 102, 153, 255)` ±1; an
  egui rectangle of `Color32::from_rgb(200, 100, 50)` reads back ±2 inside
  it and the clear color outside; a white egui rectangle at alpha 128 over
  black reads back 128 ±2 (blended in gamma space; linear blending would
  give about 188); a mesh clipped away leaves no pixel; a texture update
  sent with a skipped frame is drawn by a later frame.
- The `clear` scene's pixel (0, 0) is `(204, 143, 82, 255)` ±1; the `panel`
  scene differs from `clear` in at least 1% of its pixels; the PNG decodes
  back to the same size.
- Manual, desktop (owner), release build: the "You see" above; with `vsync`
  off, FPS goes above the monitor's refresh rate; `ui` plus `render.ui`
  stay under 1 ms mean; while a slider's number field has the text cursor
  (double-click it), Space edits the field instead of pausing the hue, and
  once the field loses focus Space pauses again.
- Manual, web (owner): the same in Chrome or Edge (`vsync` changes nothing
  there: the browser paces frames); `trunk build --release
  examples/sandbox/index.html` succeeds (qa runs it if `trunk` is installed).

Out of scope:
- GPU timings (timestamp queries): phase 3, with the render graph.
- A frame-time graph: M7.
- Metrics from worker threads: M7 (ADR 0008 says how).
- Reference-image tests: M2, on top of this milestone's offscreen rendering.
- Parameter kinds other than `f32` ranges (integers for a seed, toggles):
  M6, or whichever milestone first needs one (ADR 0007).
- Saving settings and parameters between runs, or setting them in `Config`:
  not planned; added when a game needs it.
- Screenshots on the web: not planned (no file system, no blocking).
- A build of `hive` without the panel, for shipping games: not planned yet.
- Game code reporting its own metrics: M12, with `hive-api`.
- Clipboard and links in egui: not needed by a debug panel.
- Who may change parameters in multiplayer: the multiplayer phase.

Defaults taken without asking:
- The settings types (contract 4) live in `hive-diagnostics`, the one layer
  every crate can see; the crate map's "Owns" changes accordingly.
- `hive-diagnostics` is a dependency of `hive` only with `client` in M1: the
  headless part records nothing yet, so it keeps depending on no crate.
- Statistics over the last second, at most 1024 frames (one second at
  1024 FPS; uncapped frame rates beyond that shorten the window).
- Panel visible at start; toggled by the physical `Backquote` key, which is
  not a `Button`, so no game can bind it.
- A button release always reaches the game, even when egui takes the event:
  the collector ignores releases of buttons not held, and a key pressed
  before egui took the focus must not stay down.
- `vsync` off means `PresentMode::AutoNoVsync` (immediate or mailbox,
  falling back to `Fifo`).
- Screenshots: 1280×720, scale 1.0, written relative to the current
  directory (agents run from the repository root); the path is logged.
- GPU tests request the default adapter, then the fallback (software)
  adapter; with neither they fail, naming the missing adapter, instead of
  skipping. So from M1 on, `cargo test` (and the gate) needs a machine with
  a GPU or a software adapter (WARP on Windows, lavapipe on Linux). Step 4's
  implementer checks the fallback adapter on the owner's machine and records
  the result under its Decisions. The GPU tests of `hive` are under
  `cfg(feature = "client")`, so the `headless` gate does not build them.
- Keyboard routing: keys reach the game unless an egui text field has the
  focus. Tab is never given to egui, so a game's Tab never moves the focus
  into the panel. The toggle key is never given to egui or to the game.
  Hiding the panel clears egui's focus, and no events go to egui while it
  is hidden.
- egui's platform output goes to `egui_winit::State::handle_platform_output`,
  which sets the mouse cursor; with clipboard and links off, the rest does
  nothing.
- The once-a-second log line of M0 stays: it is what the browser console
  and the agents' logs show.

## Design

**`hive-diagnostics` (layer 0, new).** Depends on `web-time` only (ADR 0008).
- `Metric(&'static str)`, `Copy + Ord + Hash`: `const fn new(name)` panics
  unless the name is `[a-z0-9_]+` segments joined by single dots, so a bad
  constant does not compile; `name()`.
- `Instant` (re-export of `web_time::Instant`); `Stopwatch::start()`,
  `elapsed() -> Duration`.
- `Metrics`: `record(metric, Duration)` (summed within a frame),
  `gauge(metric, u64)` (last value in a frame wins), `end_frame(now:
  Instant)` closes the frame and drops what left the window;
  `timings()` and `gauges()` iterate in name order, giving `TimingStats {
  mean, max, last: Duration, frames: u32 }` and `GaugeStats { last, max }`;
  `timing(metric)` reads one. The window holds the frames whose `end_frame`
  instant is less than 1 s before the latest one (strictly), and at most
  the newest 1024. `frames` counts the frames of the window in which the
  metric was recorded; `mean` is their sum divided by `frames` (`Duration`
  division, truncated to the nanosecond). Storage: a `Vec` of metrics kept
  sorted by name (inserted where it belongs when first seen), each a ring of
  up to 1024 samples tagged with their frame; no allocation per frame once
  every metric has been seen; a few dozen names, so lookups by binary search
  or linear scan are both fine.
- Settings (contract 4): `Quality { Off, Low, Medium, High, Ultra }` with
  `ALL`; `trait Settings { fn name(&self) -> &'static str; fn visit(&mut
  self, visitor: &mut dyn SettingsVisitor); }`; `trait SettingsVisitor {
  fn toggle(&mut self, label: &'static str, value: &mut bool); fn
  quality(&mut self, label: &'static str, value: &mut Quality); fn
  budget(&mut self, metric: Metric, value: &mut Duration); }`. A crate
  has one settings struct; whoever draws it (the panel) implements the
  visitor, so no crate knows the UI. A budget is keyed by the metric it
  limits, and the panel shows that metric red when its mean exceeds it.

**`hive` (layer 4), headless: parameters (ADR 0007).**
`Setup::param(&mut self, name: &str, range: RangeInclusive<f32>, default:
f32) -> Result<ParamId, SetupError>`; `ParamDef { name, min, max, default
}`; `ParamId(u8)`, handed out from 0. `SetupError` gains `InvalidRange(String)`
(non-finite bounds, `min > max`, or default outside) and `TooManyParams`
(> 32); `DuplicateName` now covers actions and parameters together. `TickInput`
gains `params: ParamChanges` (a `u32` mask and 32 values stored as `f32`
bits, so `TickInput` keeps `Eq`) and `param(id) -> Option<f32>`.
`InputCollector::new(actions, params)`, `set_param(id, value)` (clamps;
ignores NaN), `param_value(id)`; its first `take` carries every current
value. `Simulation::params()`; `Runner::input_param`, `Runner::param_value`,
and `Runner::step()`, which runs exactly one tick with the input the
collector holds (unlike `Simulation::step`, which is handed one; its docs
say so) and leaves the clock alone (so `alpha` stays 0 on a fresh clock): the
screenshot needs it, since `FixedClock` clamps a frame to 250 ms and a tick
below 4 Hz is longer than that.

**`hive-render` (layer 3).** Gains `egui` (re-exported as `pub use egui`, so
`hive` uses the same version), `bytemuck` and `hive-diagnostics`.
- Internally, the device (instance, adapter, device, queue, device-lost flag)
  is split from the target, and one private function encodes a frame into a
  view: the clear, then the egui pass.
- `Offscreen::new(width, height)` (async): a device with no surface and an
  `Rgba8UnormSrgb` texture whose `view_formats` list `Rgba8Unorm`;
  `render(...)` as `Renderer`'s; `read_rgba8()` (async): RGBA8, sRGB, rows
  top to bottom with the 256-byte row padding removed, done by copying to a
  buffer, mapping it and polling the device. Native only: it relies on a
  blocking poll, and `hive` awaits it only through `block_on`, which never
  runs it on the web; its docs say so.
- The egui painter (ADR 0006): `UiFrame<'a> { primitives: &'a
  [egui::ClippedPrimitive], textures: &'a egui::TexturesDelta,
  pixels_per_point: f32 }`.
  - Color: the egui pass draws through the plain (non-sRGB) view of the
    frame's texture, the 3D clear through its sRGB view. The surface is
    configured with both forms in `view_formats` (the web canvas already is;
    on desktop the plain form of the sRGB surface format is added). egui
    textures are `Rgba8Unorm`, and the shader ports the math of
    `egui-wgpu`'s `fs_main_gamma_framebuffer`: no conversion, premultiplied
    alpha blending (`One`, `OneMinusSrcAlpha`). If the adapter does not offer
    the plain form, the pass draws through the sRGB view with the math of
    `fs_main_linear_framebuffer` and logs it once. How "not offered" is
    detected is the step 7 implementer's decision, recorded under its
    Decisions (capabilities list no view formats; a backend that refuses
    likely fails `configure` with a validation error, which an error scope
    can catch); a test draws the fallback path offscreen through the sRGB
    view and checks the opaque rectangle.
  - Per frame: one vertex and one index buffer, grown to the next power of
    two when too small, each written once per frame with `write_buffer`
    (`bytemuck` casts egui's vertices); a uniform with the screen size in
    points, written per frame; each clipped mesh drawn with its offsets into
    the two buffers. The pipeline is built for the view format it draws to
    and cached by format (a desktop surface may be BGRA, the offscreen
    texture is RGBA).
  - Textures: one texture and bind group per egui `TextureId`, a sampler per
    `TextureOptions`, partial updates; a scissor per clipped mesh (clamped
    to the target; empty ones skipped); paint callbacks skipped with a
    one-time warning. `max_texture_side()` gives the device limit for egui's
    `RawInput`.
  - egui sends each texture set and free once, so every `render` call
    applies the sets before anything else and the frees before it returns,
    including every early return (`Skipped`, `Occluded`), through one
    crate-internal function of the painter. `Offscreen` never skips, so the
    skipped-frame test calls that function without drawing, then renders a
    later frame offscreen; `Renderer`'s early returns call the same
    function.
- `render(&mut self, clear: [f32; 3], ui: Option<UiFrame<'_>>, metrics:
  &mut Metrics)` records `render.acquire` (getting the surface texture,
  where `Fifo` waits; absent offscreen, which has no surface), `render.ui`
  and `render.submit`.
- `RenderSettings { vsync: bool }` (default on), `Settings` named `render`;
  `Renderer::apply_settings(&RenderSettings)` reconfigures the surface when
  the present mode changes.
- The crate's `//!` docs change with each step: no longer "depends on no
  HIVE crate" (step 8), no longer one `render(clear)` per frame (steps 7
  and 8), the present mode now a setting (step 8), and `Offscreen` (step 4).

**`hive-platform` (layer 3).** `window::block_on(future) ->
Option<Output>`: `pollster` on desktop, `None` on the web, where the page's
thread cannot block.

**`hive` client.** Gains `hive-diagnostics`, `egui-winit` and `png` under
the feature `client`. It uses egui as `hive_render::egui`, never as a
dependency of its own, the way it uses winit through `hive-platform`.
- `screenshot<G: Game>(game, &Screenshot) -> Result<Image, ScreenshotError>`;
  `Screenshot { width, height, tick_rate, ticks, debug_panel }`; `Image {
  width, height, rgba: Vec<u8> }` with `pixel(x, y)` and `to_png()`;
  `ScreenshotError { Setup, Render, Size, Unsupported }` (`Size`: zero or
  over the device's limit; `Unsupported`: the web, returned before any
  rendering). It calls `Runner::step` `ticks` times (exactly `ticks` ticks,
  `alpha` 0, at any tick rate), each recorded as a frame of the loop below
  with its real timings, then presents and renders offscreen. With
  `debug_panel` it renders twice and keeps the second image, so the panel
  also lists the `ui` and `render.*` timings of the first.
- The panel is a function of egui and plain data (metrics, settings,
  parameter definitions and values, tick rate and tick), shared by the
  window and by `screenshot`. With no frame in the window it shows "no
  frames yet" instead of FPS and timings. In the window, the panel runs only
  once the renderer exists (on the web it arrives a few frames late), so
  egui's first texture upload, sent once, is never lost. Every event goes
  to `egui_winit::State` first while the panel is visible; what egui
  consumes does not reach the game, except releases and keys outside a text
  field (see the defaults). Panel changes are applied after the panel runs:
  parameters through `Runner::input_param`, settings through
  `Renderer::apply_settings`. The app owns the `RenderSettings` value and
  applies it once more when the renderer arrives.
- The loop's metrics, each recorded in the frame it describes:
  `frame`, the time from the previous redraw's start to this one's (not
  recorded on the first frame, nor on the first after the loop wakes);
  `frame.work`, from this redraw's start to the return of `render`; `sim`,
  the time in `Runner::frame`, recorded only when at least one tick ran (at
  high frame rates most frames run none, which would drag the mean to
  zero); `sim.ticks`, a gauge of the ticks run this frame, recorded every
  frame; `present`; `ui` (building and tessellating the panel); `render`.
  `Metrics::end_frame` closes each frame. FPS is `1 / mean(frame)`.

**`examples/sandbox`.** Parameters `sandbox:saturation` (`0..=1`, 0.6) and
`sandbox:value` (`0..=1`, 0.8) replace the constants. `--screenshot <scene>`
(alone; any other argument is a usage error naming the scenes): `clear` runs
26 ticks at 30 Hz, so the frame shows hue 25 of 300 (with `alpha` 0,
`present` shows the previous tick's hue), the middle of the first sector,
orange: sRGB `(0.8, 0.56, 0.32)`, bytes `(204, 143, 82)`. A hue in the middle
of a sector keeps one ulp of float error from flipping the color to the
neighbouring sector. `panel` is `clear` with the panel. On success the
sandbox creates `target/screenshots/` (`create_dir_all`) and writes the
PNG; on the web `screenshot` returns `Unsupported` before any file is
touched (and the web has no arguments anyway).

**ARCHITECTURE.md**, by step: 1 — crate map row of `hive-diagnostics`
(skeleton; owns metrics, the stopwatch, settings types), contract 5; 2 —
contract 4; 3 — "Simulation and presentation" (parameters); 5 — a
"Screenshots" paragraph; 7 — a "Debug UI" paragraph (ADR 0006); 9 — "Where
to start reading" (the panel, `hive_diagnostics::Metrics`, `screenshot`).

Dependencies:
- `egui` 0.38.1, `default-features = false`, features `default_fonts` and
  `bytemuck`: a dependency of `hive-render`, which re-exports it for the
  panel in `hive`. Builds for `wasm32` (checked).
- `egui-winit` 0.38.1, `default-features = false` (drops clipboard and
  links, which pull in arboard, smithay-clipboard and webbrowser): winit
  events into egui, in `hive`. Uses winit 0.30.13, like `hive-platform`;
  builds for `wasm32` (checked).
- `bytemuck` 1.25.2: casts egui's vertices and indices to bytes for upload.
  Already in the tree through wgpu.
- `png` 0.18.1: encodes screenshots. Pure Rust; builds for `wasm32`
  (checked).
- `web-time` (already in the workspace): the clock of `hive-diagnostics`.
- `pollster` (already in the workspace): dev-dependency of `hive-render`,
  for the GPU tests.

## 1. feat(diagnostics): add metric names, the stopwatch and per-frame statistics
- Status: done
- Changes: `crates/hive-diagnostics` (new: `Cargo.toml`, `lib.rs` with its
  `//!` docs, `metric.rs`, `metrics.rs`); ARCHITECTURE.md (crate map,
  contract 5).
- Tests: name validation (accepted, rejected, the `compile_fail` doctest);
  `Metrics` statistics at constructed instants (mean, max, sum within a
  frame, the 1 s window, the 1024-frame cap, absent frames); `Stopwatch`
  advances across a sleep.
- Decisions:
  - `Stopwatch` lives in `metrics.rs`, not a file of its own: the plan lists
    only `metric.rs` and `metrics.rs`, and it is twenty lines used for
    recording.
  - `Metrics::frames()` (frames in the window) is added beyond the plan's
    list: the panel of step 9 needs it to tell "no frames yet" from a window
    in which only some metrics are absent, and it cannot be derived from
    `timings()`. Its tests are those of the window.
  - Timings and gauges are two stores with their own namespaces (one name may
    be both): a store is a `Vec` of series sorted by metric, found by binary
    search, so iterating in name order costs nothing. A series holds the open
    frame's pending value (`record` sums into it, `gauge` overwrites it) and a
    `VecDeque<(frame number, value)>` of closed frames; `end_frame` moves
    pending values into the deque, so a frame in which a metric was not
    recorded leaves no sample (absent, not zero).
  - The window is a deque of `(frame number, instant)` kept by `end_frame`:
    only the front can leave it (instants only grow), by age (`>= 1 s`
    before the newest, so strictly less stays) or by length (> 1024). Then
    every series drops samples older than the oldest remaining frame number.
    If `now` goes back, `saturating_duration_since` keeps the frame instead of
    panicking.
  - The sample deques are not preallocated to 1024: at 60 FPS that would waste
    about 24 KB per metric. They grow to the window's size once, then reuse
    their storage; the crate docs claim "no allocation once grown", not "once
    seen".
  - `TimingStats::last` is the value of the newest frame that recorded the
    metric, not of the newest frame. `GaugeStats` has `last` and `max` as in
    the plan. A metric with no sample left in the window disappears from
    `timings()`, `gauges()` and `timing()` instead of showing zeros.
  - Sums use `Duration::saturating_add`, so an absurd duration cannot panic
    the panel; the mean is `Duration / u32` (truncated to the nanosecond, as
    the plan says), the `u32` being at most 1024.
  - `Metric` derives `Ord` on its `&'static str`, which compares the text, so
    "name order" is byte order: `frame` < `frame.work` < `present`.
  - Name validation is a `while` loop over bytes with `assert!` (usable in
    `const fn` since Rust 1.57); the `compile_fail` doctest declares a
    `const` with `"Render.UI"`. The runtime rejection test uses
    `catch_unwind` over the plan's six bad names plus `.`, a space and a
    non-ASCII letter.
  - `Instant` is re-exported (`pub use web_time::Instant`) so callers of
    `end_frame` need no `web-time` dependency of their own. The crate has no
    `cfg`, as ADR 0008 asks.
  - The stopwatch test sleeps 5 ms and asserts at least that much elapsed;
    it runs on desktop only (the web has no test runner in the gate), and
    does not assert an upper bound, which would be flaky on a loaded machine.
  - ARCHITECTURE.md: the crate map row now reads "metric names, the
    stopwatch, per-frame statistics, settings types" and `skeleton`
    (settings types arrive in step 2), and contract 5 says where names and
    the recorder live. The layer test passes with no change to its table,
    which already had `hive-diagnostics` at layer 0.

## 2. feat(diagnostics): add the quality-settings pattern
- Status: done
- Changes: `crates/hive-diagnostics/src/settings.rs`; ARCHITECTURE.md
  (contract 4).
- Tests: a test settings struct with one field of each kind, visited by a
  recording visitor: labels, order, and a change made by the visitor lands
  in the struct; `Quality::ALL` is in order.
- Decisions:
  - Everything lives in one `settings.rs` (types, traits), re-exported from
    `lib.rs`: it is about 60 lines of code and the plan names that file.
  - `Quality::name()` (a `const fn` returning `"off"`, `"low"`, ...) is added
    beyond the plan: the panel's choice of five levels needs a label, and it
    is better defined once next to the enum than in the UI crate.
  - `Quality` derives `Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord,
    Hash` (declaration order is the quality order, so `Off < Ultra`) and has
    no `Default`: the right default is each feature's own choice.
  - The trait methods are exactly the plan's signatures (`name(&self)`,
    `visit(&mut self, &mut dyn SettingsVisitor)`, `toggle`, `quality`,
    `budget(Metric, &mut Duration)`), with the docs stating that a change made
    through the reference lands in the struct and that a budget has no label
    because the metric it limits names it.
  - Beyond the plan's test list, two tests: a second visit sees the first
    visit's changes (the visitor writes through the reference, not a copy),
    and `Quality::name` values. The recording visitor changes every value it
    sees (flips the toggle, sets `Ultra`, doubles the budget), so one visit
    proves both the order and the write-back.
  - ARCHITECTURE.md: contract 4 says where the pattern lives and how the panel
    uses it. The crate map row is unchanged ("settings types" was already
    there from step 1) and stays `skeleton`, like every other crate until its
    milestone finishes; the `lib.rs` docs no longer say "from the
    quality-settings step on".

## 3. feat(hive): let games declare parameters, changed on ticks
- Status: done
- Changes: `crates/hive/src/{setup,input,collector,simulation,runner}.rs`
  (a new `param.rs` if it reads better), `lib.rs` exports and docs;
  ARCHITECTURE.md.
- Tests: every `SetupError` of `param`; names shared with actions; the first
  `take` carries all defaults, the next none; a change shows once; clamping
  and NaN; through `Runner`, a game sees the change on the next tick;
  `Runner::step` runs one tick at 1 Hz and at 240 Hz and leaves `alpha` at 0.
- Decisions:
  - `ParamId`, `ParamDef`, `ParamChanges` and `MAX_PARAMS` live in a new
    `param.rs`, next to `input.rs` (which holds `ActionId`, `TickInput`): the
    plan allows it, and `input.rs` is already long. All three types are
    exported from `lib.rs`: `TickInput` has a public field of the first, and
    tools need the others.
  - `ParamChanges` is opaque (private mask and values; `get`, `is_empty`, and
    a crate-private `set`), unlike `ActionSet`'s public `insert`: only the
    collector may say a parameter changed, and the game reads it through
    `TickInput::param`. `TickInput::default()` has an empty one (no
    parameter changed), which ADR 0007 requires. A test pins its size to the
    ADR's 132 bytes.
  - Order of the checks in `Setup::param`: name, range, duplicate name, count.
    `InvalidRange` carries the parameter's name (the plan gives it a
    `String`); the numbers are in the game's own call. Infinite bounds are
    refused as well as NaN: a slider cannot span them. `min == max` is
    accepted. The `SetupError` texts no longer say "action name" or "action
    declared twice", since parameters share them.
  - `Setup::into_actions` became `into_parts` returning both lists, because
    `Simulation::new` needs both from the one consumed `Setup`.
  - `InputCollector::new(actions, params)` takes `&[ParamDef]` (the
    definitions, not only ranges), so it clamps by itself. `set_param` marks a
    change only when the clamped value differs bit for bit from the current
    one: a slider re-sent at the bound, or at the same value, does not make
    the game redo work. `set_param` and `param_value` panic on an id that is
    not from this game (documented under `# Panics`), like indexing, since
    a `ParamId` cannot be made outside the crate.
  - The "changed" mask starts with every declared parameter set, which is how
    the first `take` carries all current values (a change before it replaces
    the default in that same delivery). 32 parameters need a 64-bit shift to
    build the mask.
  - `Runner::step` returns nothing; `Runner::frame` now calls it for each tick,
    so the two cannot drift apart. `Simulation::step`'s docs say how it differs.
  - `Runner::param_value` returns the collector's current value (what the game
    will have seen after the next tick), not "the last delivered".
  - Tests of float values compare with `to_bits` (clippy `float_cmp`, as in
    the clock tests); the `Recorder` games of the `runner` tests declare a
    parameter `test:speed` (0..=10, default 5), while the `collector`
    fixture keeps no parameters so its `TickInput::default()` comparisons stay
    meaningful.
  - ARCHITECTURE.md: a paragraph in "Simulation and presentation". The `lib.rs`
    docs gain parameters and the limit of 32; its claim that the headless crate
    depends on no crate is unchanged.

## 4. feat(render): render offscreen and read the pixels back
- Status: done
- Changes: `crates/hive-render` (device/target split, `Offscreen`,
  `RenderError` gains what readback needs, `//!` docs), dev-dependency
  `pollster`.
- Tests: the clear-color readback of "Done when"; a size of 1×1 and an odd
  width (row padding) read back whole.
- Decisions:
  - Where code lives: `device.rs` holds `Gpu` (instance, device, queue,
    device-lost flag, `check_lost`), the part split from the target;
    `frame.rs` holds `encode_frame(device, view, clear)`, the one private
    function that encodes a frame into any view (step 7 adds the egui pass
    there); `offscreen.rs` holds `Offscreen`. `Renderer` keeps its surface and
    formats and owns a `Gpu`; its field order keeps the old drop order (surface,
    then instance, device, queue). Both are `pub(crate)`.
  - `Offscreen::render(&mut self, clear)` returns `Result<Presented,
    RenderError>` like `Renderer`'s (always `Presented::Yes`), so step 8 can
    give both the same signature. It takes `&mut self` although it does not
    need it, for the same reason. It only submits; `read_rgba8` waits.
  - `Offscreen::size()` is added beyond the plan: step 5 needs the size to
    check the image it builds.
  - `RenderError` gains `Size { width, height, max }` (a zero side or one over
    the device's `max_texture_dimension_2d`; step 5 maps it to
    `ScreenshotError::Size`, so the check is not clamping as `clamp_size`
    does), `Readback(BufferAsyncError)` and `Poll(PollError)`. `Offscreen::new`
    checks the size after creating the device, since the limit comes from it.
  - Adapter: the default adapter, then `force_fallback_adapter`; with neither,
    `RenderError::Adapter` carries the first error, and both are logged.
    Checked on the owner's machine: the default is the NVIDIA GeForce RTX 3060
    (Vulkan), the fallback is "Microsoft Basic Render Driver" (WARP, DX12,
    `DeviceType::Cpu`). All the new tests were run with the fallback forced (a
    temporary edit, reverted) and pass, so a machine with no GPU runs them.
  - Texture: `Rgba8UnormSrgb`, usage `RENDER_ATTACHMENT | COPY_SRC`,
    `view_formats` listing `Rgba8Unorm` (the plain view the egui pass of step 7
    draws through); `texture_binding_view_dimension: None`, a field wgpu 31
    requires, inferred from the texture. The 3D clear draws through the sRGB view.
  - Readback: rows are copied at `width * 4` rounded up to 256 bytes
    (`COPY_BYTES_PER_ROW_ALIGNMENT`), then the padding is stripped. The
    buffer is created per call and not kept: a screenshot reads once or twice,
    and it keeps `Offscreen` without mutable state.
  - `read_rgba8` is `async` as the plan says, so it needs a way to await
    wgpu's mapping callback without a dependency: a small private one-value
    channel (`oneshot`, a `Mutex` slot and a `Waker`, about 40 lines) whose
    receiver is the future. After `map_async` it calls
    `Device::poll(wait_indefinitely)`, which runs the callback on native, so
    the await is ready at once. A `PollError::CantWait` (the browser) is
    ignored, since awaiting then waits for the browser; that path is untested
    and documented as native only. Other poll errors are `RenderError::Poll`.
    A mapped range that cannot be read is logged and reported as `Readback`
    (`BufferAsyncError` has no fields), which cannot happen after a successful map.
  - Tests compute the linear clear value from `(0.2, 0.4, 0.6)` with a local
    `srgb_to_linear`, since `Color::from_srgb` lives in `hive`, which this
    crate cannot depend on. They are `#[cfg(test)]` unit tests of
    `offscreen.rs` using `pollster::block_on` (dev-dependency, already in the
    workspace). With no adapter at all they panic naming it, as the plan says.
  - Beyond the plan's two tests (the clear-color readback; 1×1 and odd width),
    the tests are: every pixel is checked, not one (a stripped-padding bug
    leaves zero pixels); a width of 101 (404-byte rows, padded to 512) with 7
    rows; a second frame replaces the first (white then black, exact);
    zero and over-limit sizes are `Size`; `size()`; and `padded_row_bytes`
    as a pure function.
  - The crate's `//!` docs gain `Offscreen` and say it never skips and blocks
    on readback; "depends on no HIVE crate" and "one `render(clear)` per
    frame" stay true until steps 7 and 8, which change them. ARCHITECTURE.md
    is not touched (the plan lists no change for this step; `hive-render` is
    still "skeleton").

## 5. feat(hive): render a game to an image
- Status: done
- Changes: `crates/hive-platform/src/window.rs` (`block_on`);
  `crates/hive/src/client/screenshot.rs` (`Screenshot` with
  `debug_panel`, ignored until step 9 so the sandbox's literal of step 6
  keeps building, `Image`, `screenshot`, `ScreenshotError`); `png`;
  ARCHITECTURE.md.
- Tests: a test game's clear color after N ticks is the image's color; a
  zero size is `ScreenshotError::Size`; `to_png` decodes back (`png`'s
  decoder) to the same size and pixels.
- Decisions:
  - `block_on` lives in `hive-platform`'s `window.rs` next to `spawn`, under the
    existing `window` feature (which already enables `pollster` on desktop). On
    the web it drops the future unpolled and returns `None`; `screenshot` maps
    `None` to `Unsupported`, though the `IS_WEB` check at its top returns that
    first, before any device is requested, so the `None` arms are only a second
    line of defence.
  - `png` 0.18.1 is added to `[workspace.dependencies]` with its default
    features, and to `hive` as an optional dependency enabled by `client`, so
    the `headless` gate still sees no new crate in the headless tree.
  - The public types are exported from `hive`'s `lib.rs` under `client`:
    `screenshot`, `Screenshot`, `Image`, `ScreenshotError`. `Screenshot` is
    `Copy` with public fields (the sandbox builds it as a literal, as the plan
    says); `debug_panel` is documented as ignored until step 9.
  - `Image::to_png` returns `io::Result<Vec<u8>>`, not `png::EncodingError`, so
    the `png` crate stays out of `hive`'s public API (`png` converts its error
    into `io::Error`); the sandbox writes the file with `std::fs` anyway. The
    PNG is 8-bit RGBA with no colour-space chunk: a viewer assumes sRGB, which
    is what the bytes are.
  - `Image::pixel(x, y) -> [u8; 4]` panics outside the image (documented), like
    slice indexing, since a wrong coordinate is a bug of the caller.
  - `ScreenshotError::Size` carries `{ width, height, max }` as
    `RenderError::Size` does; a `From<RenderError>` sends `Size` there and every
    other error to `Render`, so the zero-size and over-limit checks stay in
    `Offscreen::new` (one place, with the device's real limit).
  - Order inside `screenshot`: `Unsupported` check, `Runner::new` (setup
    errors), `Offscreen::new` (size errors), then the ticks. The device is made
    before the ticks so a bad size fails at once instead of after a long run of
    ticks.
  - Tests are GPU tests (`cargo test`, through `Offscreen`, hence the software
    adapter fallback of step 4), in the module's `tests`: a test game that
    clears to an sRGB grey growing 10 levels per tick, checked at 1, 30 and 240
    Hz (1 Hz is the case a clock-driven loop would get wrong) and at three
    pixels; zero ticks; zero sides and `u32::MAX` as `Size`; a refused `init`
    (a duplicate name) as `Setup`; `pixel`'s row-major order and its panic; and
    the PNG round trip over 7x5 pixels whose every byte differs, so a swapped
    channel or row shows. The game asserts `alpha` is 0 in `present`.
  - Not tested: `Unsupported` on the web (the gate has no web test runner) and
    `Render` (needs a machine with no adapter).
  - ARCHITECTURE.md: a "Screenshots" paragraph after the `client` feature one in
    "Simulation and presentation". "Where to start reading" waits for step 9,
    as the plan says.

## 6. feat(sandbox): add the screenshot mode
- Status: done
- Changes: `examples/sandbox/src/main.rs` (scene `clear`, argument
  parsing); CLAUDE.md, "Seeing the result" (the command line).
- Tests: argument parsing (scene, unknown scene, mixed arguments); the
  `clear` scene's pixel of "Done when".
- Decisions:
  - Only the scene `clear` exists in this step; `panel` needs the debug panel
    and arrives with step 10 (the plan's step 10 already lists it). The
    sandbox's `Scene` enum has `ALL`, `name`, `from_name`, `spec`, so a scene
    is one variant and one `spec` arm. The "You see" and CLAUDE.md name `clear`
    only, for now.
  - `parse_command` returns `Command::{Run(TickRate), Screenshot(Scene)}` and
    delegates to the existing `parse_tick_rate` when `--screenshot` is absent,
    so `--tick-rate` behaves as before. When `--screenshot` appears it must be
    the only flag and be followed by exactly one scene; anything else is a
    usage error ("takes only a scene and no other argument"), also when
    `--screenshot` comes after `--tick-rate`. A missing or unknown scene names
    the scenes.
  - Scene constants: 1280x720 and 30 Hz as the plan's defaults say; the rate is
    written as `SCREENSHOT_HZ` rather than `TickRate::DEFAULT`, so a scene's
    picture does not move if the default does. `CLEAR_TICKS` is 26, with the
    arithmetic in its docs: `alpha` 0 shows the hue of tick 25, the middle of
    the first sector.
  - The path is printed with `writeln!(io::stdout(), ..)`, not logged: the
    sandbox has no `log` dependency (a new dependency is not in the plan) and
    no logger is installed on this path (`hive::run` installs it, `screenshot`
    does not); `println!` is linted against, and the path is the command's
    result, which a caller reads from stdout. The path is relative
    (`target/screenshots\clear.png` on Windows, since `Path::join` uses the
    platform separator).
  - `take_screenshot` returns `Box<dyn Error>` and `main` propagates it, so a
    failure (no adapter, no write access) prints through the existing `Debug`
    path of `main`'s `Result` and exits non-zero, like a usage error. On the
    web `screenshot` returns `Unsupported` before the file system is touched,
    as the plan says; the web has no arguments, so the branch is unreachable
    there and carries no `cfg`.
  - Tests: parsing is pure (window, scene, unknown, missing, four mixed
    forms, case sensitivity). The pixel test is a GPU test through
    `hive::screenshot` and checks three pixels (corner, centre, opposite
    corner, ±1) and the size, so a picture that is not one flat color shows.
    It does not write a file: `take_screenshot` is covered by the manual run,
    whose image was opened (flat orange, as expected).
  - CLAUDE.md, "Seeing the result": the command, that it prints the path, and
    the scene list, replacing the sentence that said only "renders a named
    scene".

## 7. feat(render): paint egui over the frame
- Status: done
- Changes: `crates/hive-render/src/ui.rs` and `ui.wgsl` (credited to
  `egui-wgpu`), `UiFrame`, `render` gains `ui` (`hive` passes `None` until
  step 9), surface `view_formats` with both forms, `//!` docs; `egui`,
  `bytemuck`; ARCHITECTURE.md ("Debug UI").
- Tests: offscreen, with an `egui::Context` run on a fixed `RawInput`: the
  opaque and the half-transparent rectangles, the clipped mesh, and the
  skipped frame of "Done when"; a texture freed and set again in a later
  frame draws.
- Decisions:
  - Where code lives: `ui.rs` (the painter, `UiFrame`, its unit and GPU tests)
    and `ui.wgsl` in `hive-render`; `frame.rs` gains `FrameTarget` (the sRGB
    view for the clear, the view and format for the egui pass, the size) and
    `encode_frame(gpu, painter, target, clear, ui)`, which now runs the clear
    pass and then, only when `prepare` found something to draw, a `Load` pass
    for egui (two passes, since the two views have different formats). Each
    of `Renderer` and `Offscreen` owns one `UiPainter` (`pub(crate)`).
  - Dependencies: `egui` 0.38.1 (`default-features = false`, `default_fonts`,
    `bytemuck`) and `bytemuck` 1.25.2 are added to `[workspace.dependencies]`
    and to `hive-render`, as the plan lists. `pub use egui` is in `lib.rs`.
    `Cargo.lock` gains egui, epaint and their dependencies.
  - Shader: `ui.wgsl` is `egui.wgsl` of egui-wgpu 0.38.1 without the dithering
    and the software texture filtering (flags that make the output depend on a
    setting, not needed by a debug panel), so the uniform is the screen size in
    points padded to 16 bytes and the texture bind group is a texture and a
    sampler. Both fragment entry points are kept: `fs_main_gamma_framebuffer`
    for a plain target, `fs_main_linear_framebuffer` for the fallback, chosen
    by `TextureFormat::has_srgb_suffix` of the view format when a pipeline is
    built (which is also where the fallback is logged, once per format).
    Blending is egui-wgpu's (premultiplied color; alpha `OneMinusDstAlpha`,
    `One`, so an opaque target stays opaque).
  - Meshes: every mesh's vertices and indices are gathered into two reusable
    `Vec<u8>` (so each buffer is written once with `write_buffer`, as the plan
    says) and each draw binds its own byte range of the buffers
    (`set_vertex_buffer`/`set_index_buffer` on a slice, indices stay relative
    to their mesh), not `base_vertex`. The buffers start at 16 KiB and grow to
    the next power of two (`grown_capacity`, a pure function), never shrink.
    A mesh with no indices, a clip rectangle with nothing left, or a texture
    egui never set is skipped before upload (the missing texture is logged
    once). Paint callbacks and `Primitive::Clear` (which egui 0.38 has and the
    plan does not mention) are skipped with one warning; `Clear` needs a second
    pipeline and no widget of the panel produces it.
  - Scissor: a pure `scissor_rect(clip, pixels_per_point, target)` rounds each
    edge to the nearest pixel (egui-wgpu does), clamps to the target and gives
    `None` when empty or NaN. A `pixels_per_point` that is not positive and
    finite draws nothing.
  - Textures: one `Rgba8Unorm` texture per `TextureId` (usage
    `TEXTURE_BINDING | COPY_DST`), one sampler per `TextureOptions`, a bind
    group per texture rebuilt when a patch changes the options. A patch of a
    texture never set, or past its edges, is logged and ignored instead of
    reaching wgpu (whose validation error panics by default); a zero-sized
    image is ignored. Frees drop the texture (no `destroy()`, so wgpu keeps it
    until the GPU is done with it).
  - Texture changes and early returns: instead of one function called from every
    early return, `Renderer::render` is a thin wrapper: `check_lost`, then
    `apply_sets`, then `draw_frame` (the old body, with all its early returns),
    then `apply_frees`, whatever `draw_frame` returned. No path can skip the
    frees, and the sets are applied before any surface work. The plan's
    "before anything else" is thus only preceded by `check_lost`, a flag test:
    on a lost device wgpu calls would only raise errors, and the loss is fatal.
    `Offscreen::render` does the same around its (never skipped) frame. The
    skipped-frame test calls `apply_sets` and `apply_frees` on the offscreen's
    painter with no drawing, which is exactly what the wrapper does for a
    `Skipped` or `Occluded` result. `UiFrame::textures` is a shared reference
    as the plan says, so the caller clears the `TexturesDelta` afterwards (egui
    asserts in debug builds that none is dropped unapplied); the docs say so.
  - Plain-view fallback detection: `Renderer::new` (async) sets the egui format
    to the plain form of the sRGB view (`remove_srgb_suffix`) and, when that
    differs from the view format, configures the surface once inside
    `push_error_scope(Validation)`; a refusal, which wgpu reports as a
    validation error from `Surface::configure`, makes the egui pass use the
    sRGB view and logs it. The surface capabilities list no view formats, so
    this is the only way to know. The configuration the surface ends up with
    comes from a pure `surface_view_formats(format, view_format, ui_format)`
    (desktop: the plain form; web: the sRGB form; fallback: nothing extra),
    tested for each. With a window of no size at creation the probe configures
    at 1x1 (`render` still draws nothing until a real size arrives); the crate
    docs say so, since they claimed a zero-size surface is never configured.
    On the NVIDIA/Vulkan machine the plain view is accepted (the sandbox logs
    no warning). Not tested: the refusal itself, which I could not provoke
    (wgpu only checks that the views differ from the format by sRGB-ness, which
    the plain form always does); the offscreen test of the sRGB view covers the
    fallback's drawing, not its detection.
  - `max_texture_side()` is on both `Renderer` and `Offscreen`, as `u32` (the
    device's `max_texture_dimension_2d`); the caller converts for egui.
  - `Offscreen` has an `ui_format` field (the plain form), `pub(crate)` with
    `gpu`, `painter` and `FORMAT`, so the tests can force the sRGB fallback and
    reach the painter, with no test-only API. `Renderer` gets `painter` and
    `ui_format` fields; `hive` passes `None` as `ui` in its two calls (app.rs,
    screenshot.rs), as the plan says.
  - Tests: GPU tests in `ui.rs` against `Offscreen`, with egui's own `Context`
    on a `RawInput` of fixed size, tessellated by egui, so they check what
    `hive` will send. They are: the opaque rectangle (inside and outside, away
    from the antialiased edge, orange within 2 and clear within 1); the
    half-transparent white over black reads 128 +-2 (and 188 would fail); the
    opaque rectangle through the sRGB view; a clip rectangle off the target and
    an empty one leave every pixel at the clear color, and a clip rectangle cuts
    a mesh; the skipped frame, with its control (the same later frame with the
    textures never applied draws nothing); a texture freed and set again (draws,
    freed: nothing, mesh still naming it: nothing, set again: draws); a patch of
    a texture (left red, right green); a patch of an unknown texture; a frame of
    3000 rectangles that grows the buffers, then a smaller one that reuses them;
    a scale of 2 (points to pixels, in mesh and clip); a scale of 0. Pure tests:
    `grown_capacity`, `scissor_rect` (rounding, clamping, empty, NaN), the
    vertex size 20, `surface_view_formats`. The clip test's second half (an empty
    rectangle) shows the second frame with no texture delta, since the first
    already applied it.
  - Shared test helpers moved from `offscreen.rs` to a `#[cfg(test)]`
    `test_support.rs` (`offscreen`, `read`, `srgb_to_linear`, the clear-color
    constants, `assert_all_pixels_near`), since both test modules need them;
    the offscreen tests only changed their imports and `render`'s new argument.
  - GPU tests create devices one at a time: with 16 test threads, about 15-40%
    of the runs of `hive-render`'s tests hung forever (every test thread stuck
    before its first frame, including ones that only create a device), where
    the 8 offscreen tests of step 4 alone never did in 20 runs. A static mutex
    in `test_support` serializes `Offscreen::new` in tests (`try_offscreen`);
    with it, 40 runs of the `ui` tests and 25 of the whole crate at 16 threads
    passed. This is an empirical workaround, not a fix: the cause is not found.
    It looks like concurrent instance and device creation in the Windows
    graphics stack, but it may as well be concurrent shader or pipeline creation
    (`Offscreen::new` also builds the egui pipeline, so the mutex covers that
    too) or something in the first frame (which the mutex does not cover); 40 and
    25 clean runs cannot prove a 15-40% failure rate, let alone a rarer one, is
    gone, and it may differ on other machines. From the review: `hive`'s
    screenshot tests (5 tests, each creating a device) take the same kind of
    turn, with a static mutex held for the whole `screenshot` call, device and
    first frame included (the `shoot` helper in `screenshot.rs`'s tests): cheap,
    and the same approach, though they were never seen to hang.
  - From the review: the doc of `Renderer::new` and of the `size` field now say
    that a zero-size window is probed once at 1x1 and that `render` draws
    nothing until a real size arrives, as `lib.rs` already did. The probe of
    the plain view (an error scope with `ErrorFilter::Validation` around
    `Surface::configure`) stays as it is and is untested on DX12, Metal, GL and
    the web canvas: a backend that refuses with another error kind, or panics,
    would not be caught, and adding scopes for kinds no backend is known to
    produce would be speculation. The web run at the end of M1 (the plan's manual
    check) is where this gets confirmed.
  - Looked at, not committed: a temporary test (removed) rendered an egui window
    with a label, a checkbox and a slider over the clear color to a 320x120
    image: the window, its title, the text, the check mark and the slider's
    number field are drawn, with legible antialiased text, so the font atlas
    upload and the uv sampling work end to end, not only the white pixel of
    the rectangle tests. The sandbox window was also started for 20 s: the
    surface is configured with the plain view on NVIDIA/Vulkan, no warning or
    validation error, frames run.
  - The plan's "Changes" says `hive` passes `None` until step 9; this step's
    diff to `hive` is only those two arguments, so nothing the sandbox draws
    changes (its `clear` screenshot is still the flat orange).

## 8. feat(render): report frame timings and take render settings
- Status: done
- Changes: `crates/hive-render` (`render` gains `metrics`, `RenderSettings`,
  `apply_settings`, `//!` docs; `Renderer` and `Offscreen` change together),
  dependency on `hive-diagnostics`; `hive` gains `hive-diagnostics` under
  `client`, and its window loop and `screenshot` pass a `Metrics` along
  (shown in step 9).
- Tests: an offscreen frame records `render.ui` and `render.submit`;
  `RenderSettings` visits one toggle named `vsync`; the present mode chosen
  for each `vsync` value (a pure function).
- Decisions:
  - Where code lives: `hive-render` gains `metrics.rs` (the three `Metric`
    constants) and `settings.rs` (`RenderSettings`, its `Settings` impl and the
    private `present_mode(vsync)`), both re-exported at the crate root
    (`RENDER_ACQUIRE`, `RENDER_UI`, `RENDER_SUBMIT`, `RenderSettings`) so that
    `hive` tests and budgets can name them. `hive-diagnostics` is a path
    dependency of `hive-render` (always) and of `hive` (optional, in the
    `client` feature, so a headless build is unchanged).
  - What each metric covers: `render.acquire` is `get_current_texture` only,
    recorded whenever it is called, including a `Timeout` or `Outdated`
    result (the wait is what it measures); `Renderer` only. `render.submit` is
    `queue.submit` plus `queue.present` (window) or `queue.submit` alone
    (offscreen). `render.ui` is the CPU work of the debug UI: texture sets
    (before the frame), mesh upload and pass encoding (in `encode_frame`,
    through a new `draw_ui` helper) and frees (after it). The pieces are
    recorded separately and `Metrics::record` sums them within the frame.
    `render.ui` is recorded only when a `UiFrame` is given, so a hidden panel
    does not fill the window with zeros and a mean never counts frames with no
    UI; the plan's test line ("an offscreen frame records `render.ui` and
    `render.submit`") is read as a frame with a UI, and the test also checks the
    other half (without a UI no `render.ui`, with a `render.submit`, and no
    `render.acquire` offscreen). A frame skipped before acquiring (no size)
    records nothing; one skipped after acquiring records the acquire.
  - `encode_frame` takes the `&mut Metrics` and records `render.ui` itself, so
    the window and the offscreen paths cannot time it differently; `Renderer`
    and `Offscreen` record the sets, the frees and the submit around it.
  - The surface's present mode is a `Renderer` field (`present_mode`), initial
    value `present_mode(RenderSettings::default().vsync)` = `Fifo`, so the
    renderer behaves as before until `apply_settings` is called. `apply_settings`
    reconfigures the surface only when the mode changes; with no size yet it
    just stores the mode, which the next `resize` configures with.
  - `present_mode(false)` is `AutoNoVsync`, not `Immediate`: wgpu resolves it to
    `FifoRelaxed`, `Immediate` or `Mailbox` (whichever the surface has) and to
    `Fifo` where there is none (the web), so unchecking vsync never makes
    `configure` fail. The docs of the field say tearing may follow.
  - `Offscreen` takes no settings: it has no present mode, and `RenderSettings`
    has no other field. `RenderSettings` derives `Clone, Copy, Debug, PartialEq,
    Eq` so the app can keep one value and compare it.
  - `hive`: `App` owns a `Metrics`, passes it to `render` and closes the frame
    with `end_frame(Instant::now())` after each redraw's render (the loop's
    own metrics and the panel are step 9). `screenshot` creates a local
    `Metrics` and passes it; nothing reads it until step 9, which also has the
    plan's "render twice" for `debug_panel`. `hive_platform::time::Instant` is
    `web_time::Instant`, the type `end_frame` takes, so no conversion.
  - Tests: the render tests of `ui.rs` and `offscreen.rs` only gained the new
    argument; one new GPU test in `ui.rs` (it needs a `UiFrame`, which the
    helpers there build) renders with and without a UI and reads the metrics
    back; it creates its device through `test_support::offscreen`, so it takes
    the same device-creation guard as the others. Pure tests in `settings.rs`:
    the settings are named `render` and visit exactly one toggle `vsync`
    (default on) and no other field; a visitor changing the toggle lands in the
    struct; the present mode for each value. `apply_settings` needs a window
    and is not unit tested; its mode choice is the tested pure function.
  - The sandbox `clear` screenshot was rendered again and is still the flat
    orange: nothing drawn changes in this step.

## 9. feat(hive): show the debug panel
- Status: done
- Changes: `crates/hive/src/client/{panel,debug}.rs`, `app.rs` (metrics,
  routing, toggle, settings), `screenshot.rs` (`debug_panel` takes
  effect); `egui-winit`; ARCHITECTURE.md.
- Tests: the panel function on a fixed `RawInput` lists every metric it is
  given, a slider per parameter, and, for a test settings struct with a
  toggle, a quality and a budget, a checkbox, a choice of the five levels
  and a budget field, with a metric over its budget marked; with an empty
  `Metrics` it shows "no frames yet"; a screenshot with `debug_panel`
  differs from one without; routing as a pure function: a consumed mouse
  press is dropped, a release always passes, a key passes unless a text
  field has the focus, Tab never reaches egui, the toggle key reaches
  neither.
- Decisions:
  - Where code lives: `panel.rs` is the panel (`show`, `PanelData`, the
    visitors, and the loop's metric constants `FRAME`, `FRAME_WORK`, `SIM`,
    `SIM_TICKS`, `PRESENT`, `UI`, `RENDER`, since the panel is their reader);
    `debug.rs` is what runs it (`DebugPanel`: the `egui::Context`, visibility,
    one run; `PanelFrame`; `FrameTimer`; the four pure routing functions).
    `app.rs` connects them to winit, `screenshot.rs` to the offscreen target.
    The window and the screenshot share `DebugPanel::run` and `FrameTimer`, so
    they cannot measure or draw differently.
  - Dependency: `egui-winit` 0.38.1 with `default-features = false` is added to
    `[workspace.dependencies]` and, optional under `client`, to `hive`, as the
    plan lists. `Cargo.lock` gains it and its few dependencies (`profiling`,
    `raw-window-handle`, ...); the `headless` gate still passes.
  - The panel is an `egui::Window` titled "HIVE debug", anchored top left with
    an 8-point offset, not resizable, not collapsible. Contents: FPS and the
    mean and max of `frame`; a grid of every timing (mean and max, in ms with
    three decimals, in name order, the over-budget row red); a grid of the
    gauges (last, max); `tick N at R Hz`; a "Settings" header with each
    settings group's name and its fields; a "Game" header with a slider per
    parameter. A header is left out when it would be empty. The window has a
    minimum width of 300 points so changing digits do not make it jitter.
  - `PanelData` has two lifetimes (`'a` for the borrows, `'s` for the
    `&mut dyn Settings` it holds): with one, a caller's local array of settings
    references would stay borrowed for as long as the array's own lifetime.
  - Budgets are read in a pre-pass over the settings (`Budgets`, a visitor that
    only collects), because the table that marks them is drawn above the
    settings that hold them. A metric is red when its mean (not its last or its
    max) exceeds the budget, as the plan says. The red is `OVER_BUDGET`
    (255, 96, 96): visible at a glance on the dark panel and still readable.
  - Widgets: a `toggle` is a checkbox; a `quality` is a label and five
    `selectable_value`s (not a combo box, so all five levels are drawn and
    testable); a `budget` is a `DragValue` in milliseconds (0 to 1000, two
    decimals, suffix " ms") and the label `<metric> budget`. A budget is written
    back only when the field's `f64` changed bit for bit, so the round trip
    through milliseconds never drifts an untouched value, and a NaN typed into
    the field (`"nan"` parses) is refused by `Duration::try_from_secs_f64`
    instead of panicking.
  - "No frames yet" is `Metrics::frames() == 0`. A window that has frames but
    no `frame` yet (the first one has no predecessor) shows "FPS: no frame time
    yet" and the table without the `frame` row; the plan's text says only the
    first case.
  - Parameters: `DebugPanel::run` reads each value from `Runner::param_value`
    into a buffer, the panel edits a copy, and every value that differs bit for
    bit goes to `Runner::input_param` after the panel ran (`changed`, a pure
    function with a test). So a slider that was not touched sends nothing, and
    the collector's own clamp and "same value is no change" rule apply.
    `ParamId::new(index as u8)` is used for the index: a game has at most 32.
  - The tick rate shown (`tick N at R Hz`) is given to `DebugPanel::new`
    (`run` passes `config.tick_rate` to `App::new`) instead of adding
    `Runner::tick_rate()` to the headless API for a display.
  - Animations are off (`animation_time = 0` on every style): a debug panel
    that fades in would be half-drawn in a screenshot taken a few frames in.
  - Metrics of the loop, as the plan says, with these precisions. `FrameTimer`
    records `frame` (gap between two redraw starts, not on the first frame, nor
    on the first after `forget`) in `begin`, and `frame.work` (start of the
    redraw to now, taken after `render` returns), the gauge `sim.ticks` and
    `end_frame` in `end`. `sim` is recorded only when a tick ran. `ui` is
    recorded inside `DebugPanel::run` (build, parameter delivery and
    tessellation), so the window and the screenshot time it the same way. A
    redraw that does not show the panel records no `ui` and no `render.ui`
    (absent, not zero).
  - Redraws with no renderer (the web, for its first frames) and hidden ones
    (occluded, polled every 100 ms) are still frames: `end_frame` is called as
    before, since `Metrics` has no way to drop a frame's pending values, and
    dropping the call would add the next frame's values to them. What changes
    is that `frame` is not recorded for a hidden redraw nor for the first one
    after (the timer keeps no start when the redraw ended hidden, and
    `refresh_sleep` calls `forget` when the loop sleeps), so the FPS never
    shows a 100 ms hidden interval. Hidden frames do record their other metrics
    (cheap, and they age out of the window within a second of the window
    coming back). The panel does not run while hidden or before the renderer
    exists (the first texture upload, sent once, then meets a renderer).
  - Input routing: the window gives every event to `egui_winit::State` first
    while the panel is shown and a renderer exists, except Tab and the toggle
    key (`key_to_egui`). Whether a key press reaches the game is
    `key_to_game(code, down, text_field_focused)`, with
    `Context::text_edit_focused` (not `egui_wants_keyboard_input`, which is true
    for any focused widget, so a clicked slider or checkbox would take Space
    from the game, against the manual test in "Done when"). A mouse press
    reaches the game unless egui `consumed` it. Releases always pass. Synthetic
    key events still never reach the game (as before) but do reach egui, which
    ignores synthetic presses itself.
  - Toggle: a non-repeat press of the physical `Backquote` flips visibility.
    Hiding clears egui's focus (`Memory::stop_text_input`), drops the events egui
    has not read, and sets the window's cursor back to the default (egui is no
    longer there to set it). Showing sets egui's `focused` from
    `Window::has_focus`, since it received no `Focused` event while hidden. The
    same is done when the renderer arrives, because events before it are not
    given to egui; the egui state is made in `resumed`, with the window, and
    given `max_texture_side` when the renderer arrives.
  - The platform output goes to `State::handle_platform_output` (cursor), as the
    plan says; with clipboard and links off the rest does nothing.
  - `RenderSettings` is owned by `App`; a changed value is applied with
    `Renderer::apply_settings` right after the panel ran and before `render`,
    and once when the renderer arrives. The app's `panel_visible` flag lives in
    `DebugPanel` (a fourth `bool` in `App` trips clippy's `struct_excessive_bools`).
  - `PanelFrame` holds what `render` takes (`ui()` gives the `UiFrame`) and
    clears its `TexturesDelta` on drop. `render` applies the deltas on every
    call, so the clear only matters on the fatal path, where an unapplied
    delta would turn egui's debug assertion into a panic that hides the real
    error.
  - Screenshot: the plan's "each tick recorded as a frame of the loop" (which
    step 5 did not do) is here: each tick is a frame with `frame`, `sim`,
    `frame.work` and `sim.ticks` 1; then the render frames record `present`,
    `ui`, `render`, `render.*`, `frame.work` and `sim.ticks` 0. The metrics
    exist whether or not `debug_panel` is set; without it there is one render
    and the picture is as before (tested).
  - Deviation: with `debug_panel` the picture is rendered three times, not
    twice. egui sizes a new window, and a table's columns, from the previous
    frame, so the first run is only a layout and the second, which first lists
    the `ui` and `render.*` rows, is drawn with columns sized for fewer rows
    (visible in the first screenshot: `render.submit` overlapped its value).
    The third is the finished panel. `PANEL_RENDERS` says so; the `Screenshot`
    docs and ARCHITECTURE.md follow. Rendering is about a millisecond.
  - Screenshot input for egui: a screen of the picture's size in points at
    scale 1, `focused`, `max_texture_side` of the device and `time` equal to the
    render number in seconds. The settings shown are `RenderSettings::default()`
    (the offscreen has no present mode, so nothing applies them).
  - The frame rate in a screenshot is that of its own frames (thousands of FPS,
    since ticks cost nothing): real, as the plan says, not a stand-in.
  - Tests: `panel.rs` runs the panel on a fixed `RawInput` (640x480, after one
    layout run, since egui draws a new window from its second frame) and reads
    the text it drew from `FullOutput.shapes` (egui text is shapes, not
    widgets): every metric and gauge listed with its numbers; "no frames yet";
    FPS with no `frame`; a slider per parameter with its value; a checkbox, the
    five levels and a budget field for a test settings struct; red for a metric
    over its budget and not for one within, nor one with no budget; a click on
    the checkbox (found by the label's position) flips the setting and
    nothing else; an untouched budget of 123 457 ns survives three frames.
    `debug.rs`: the routing functions (each rule of the plan), `changed`, and
    `FrameTimer` (no gap before the first frame, gap measured, `keep = false`
    and `forget` drop it, `end` without `begin`). `screenshot.rs`: a GPU test
    (through the `shoot` guard) that an 800x500 picture with the panel differs
    from one without in more than 5% of its pixels, in the title bar, and not at
    the opposite corner; and that the picture without the panel keeps its
    color. The `Window::show` of egui is not run by any test of `app.rs`: it
    needs a window, so the event routing is tested as pure functions and the
    wiring was checked by running the sandbox for 20 s (frames at the monitor's
    rate, no error) and by the manual checks of "Done when".
  - Looked at: a temporary test (removed) rendered a game with two parameters
    at 1280x720 and 26 ticks with the panel. The picture (opened) shows the
    window in the top-left corner over the orange clear color with the title,
    "3525 FPS / frame 0.284 ms mean, 7.364 ms max", the table of eight timings
    (`frame`, `frame.work`, `present`, `render`, `render.submit`, `render.ui`,
    `sim`, `ui`) in name order with aligned columns, the gauge `sim.ticks`,
    `tick 26 at 30 Hz`, the `Settings` header with `render` and a checked
    `vsync`, and the `Game` header with two sliders (0.60 and 0.80) named
    `tuned:saturation` and `tuned:value`. `render.acquire` is absent, as
    offscreen has none.

## 10. feat(sandbox): tune the clear color from the debug panel
- Status: done
- Changes: `examples/sandbox/src/main.rs` (parameters, scene `panel`, docs).
- Tests: saturation 0 gives a grey clear color on the next tick; the
  defaults reach the game on the first tick; `clear` is unchanged; `panel`
  differs from `clear` as "Done when" says.
- Decisions:
  - The game keeps the two values in `saturation` and `value` fields, updated
    in `tick` from `TickInput::param` (which is `Some` only on the first tick
    and on the tick after a change). `present` reads the fields, so a change
    shows within a tick and is not interpolated (the hue is; a slider drag
    already moves in small steps).
  - `Sandbox::new` starts the fields at the defaults (`DEFAULT_SATURATION`,
    `DEFAULT_VALUE`, the old `SATURATION` and `VALUE` renamed), not at a
    placeholder: the window may present before the first tick, and a grey
    flash there would be wrong. `init` declares the parameters with the same
    constants, so the first tick confirms what the fields already hold. Both
    parameters range over `0..=1`, the whole range of an HSV component.
  - `hue_color` takes saturation and value as arguments instead of reading
    constants, so it is a pure function of its inputs; the old tests go through
    a `default_color` helper.
  - The ids from `init` are kept in `Params { saturation, value }`, beside
    `Actions`, in an `Option` like it (`None` before `init`; `ParamId::new` is
    crate-private to `hive`, so the game cannot make one up).
  - `Scene::Panel` is the `clear` spec with `debug_panel: true`: the same size,
    rate and ticks, as the plan says (`CLEAR_TICKS` is documented as shared by
    both). `Scene::spec` no longer matches per scene: only the flag differs.
  - Tests: no test of the tick path through a window (it needs one). "Defaults
    reach the game on the first tick" starts the game with both fields at 0, so
    only the first tick can make them 0.6 and 0.8 (with the defaults as initial
    values the test would pass without the tick). "Saturation 0 gives grey on
    the next tick" first checks that the color is not grey before the tick that
    sees the change, then that it is grey (r, g and b within 1e-6, clippy refuses `==` on floats; the value 0.8)
    after. A value-0 test shows the other parameter is wired to the right
    field. The GPU tests (`clear` orange, `panel` differs) share a static
    mutex, as the ones of `hive`, since the sandbox's test binary now has two
    of them that may run in parallel. The `panel` test asserts at least 1% of
    pixels differ, the top-left corner differs and the opposite corner is equal.
  - Looked at: `--screenshot clear` is the flat orange (204, 143, 82). `--screenshot
    panel` is the same orange with the "HIVE debug" window in the top-left
    corner: FPS and frame time, the table of eight timings and `sim.ticks`,
    `tick 26 at 30 Hz`, "Settings" with `render` and a checked `vsync`, "Game"
    with the sliders `sandbox:saturation` 0.60 and `sandbox:value` 0.80. The
    `ui` row shows 4.4 ms mean: the screenshot has only three panel frames, and
    the first builds egui's fonts, so the mean is not representative of the
    window's steady state (the "under 1 ms" check of "Done when" is a manual
    one in the window).
