# Plan: M0 Window

Status: Approved
ADRs: 0001, 0002, 0003, 0004, 0005
Implementer model: sonnet
Base: 33d679f
Goal: Workspace with `hive`, `hive-platform`, `hive-render`, `examples/sandbox`;
a test that checks the layer rule; the main loop with a fixed simulation tick
apart from frames, and input turned into commands (ADR 0004).

You see:
`cargo run -p sandbox` opens a window; `trunk -C examples/sandbox serve`
shows the same in a browser (click the canvas once to give it the keyboard).
The window is cleared to a color whose hue turns once every 10 s, computed by
the simulation at 30 Hz and interpolated between ticks. Space pauses and
resumes it; I turns interpolation off and on (both are actions applied on a
tick). Once a second the log (the browser console on the web) prints ticks,
frames and the most ticks run in one frame. `cargo run -p sandbox --
--tick-rate 2` makes it plain: the hue still turns in 10 s, but each tick
moves it 18°, so with interpolation off the color jumps twice a second and
with it on it glides, and Space takes effect up to half a second late. No
screenshots: the screenshot mode arrives in M1, so the visible checks of this
milestone are manual.

Done when:
- `sh scripts/check.sh` passes, including the new `headless` gate (step 6).
- The layer test passes on the workspace, and its unit tests show it fails on
  each of: a same-layer dependency, an upward dependency, a game depending on
  an engine crate other than `hive`/`hive-api`, `hive-api` depending on a HIVE
  crate, a crate missing from its table, and a mismatch with the crate map of
  ARCHITECTURE.md.
- Clock tests at 30 Hz: 1000 frames of 1 ms, and 4 frames of 250 ms, give
  exactly 30 ticks; 7 frames of 143 ms (1001 ms) also give 30; a single 5 s
  frame gives 7 from an empty accumulator (the 250 ms clamp), and 8 with
  20 ms left over from earlier frames: 8 is the most one frame can run.
- `trunk -C examples/sandbox build --release` succeeds (qa runs it
  if `trunk` is installed, otherwise lists it as a manual check).
- Manual, desktop (owner): the "You see" above; resizing and maximizing give
  no error in the log; while minimized the log stops (the loop sleeps), and
  after restoring the hue continues from where it stopped; the log shows
  30 ticks/s and frames/s within 10% of the monitor's refresh rate.
- Manual, web (owner): the same in Chrome or Edge; after switching to another
  tab for 10 s and back, no log line shows more than 8 ticks in one frame;
  in Firefox with `dom.webgpu.enabled = false` the page shows the "WebGPU is
  not available" message instead of a blank canvas.

Out of scope:
- Per-scope timings, debug panel, screenshot mode: M1.
- Camera, mouse look (analog fields of `TickInput`), shader hot reload: M2.
- Device-loss recovery (recreating the device and its resources): phase 3,
  with the render graph, when passes own GPU resources. M0 treats it as fatal.
- Game state that survives a module reload (save/restore entry points, rule 5
  of ADR 0003), and replacing the Rust `Game` trait by a module boundary: M12.
- Key rebinding at run time, numpad keys, extra mouse buttons, text input:
  not planned yet; added to the roadmap when a game needs them (ADR 0005).
- A simulation that keeps ticking while no frames run (minimized window,
  hidden tab): the dedicated server, phase 4. In M0 single player pauses.
- Publishing the web build: once the repository has a remote (ROADMAP).

Defaults taken without asking:
- winit 0.30.13, the latest stable (0.31 is in beta); the upgrade is planned
  later, as ADR 0001 asks.
- wgpu with default features: Vulkan, DX12, Metal and GLES on desktop;
  WebGPU only on the web, since the `webgl` feature stays off (ADR 0002).
- Trunk 0.22 builds and serves the web sandbox. It is a tool the owner
  installs (a prebuilt binary, or `cargo +stable install trunk --locked`; the
  pinned 1.95.0 is too old to compile it), not a dependency.
- Fixed timestep with an accumulator (Glenn Fiedler, "Fix Your Timestep"),
  frame time clamped to 250 ms, as that article does, so a stall or a hidden
  tab drops time instead of running hundreds of ticks.
- Tick rate 1..=240 Hz: at 240 Hz a clamped frame already runs 60 ticks, and
  no game needs more.
- Present mode `Fifo` (vsync, supported everywhere); `wgpu::Limits::default()`
  (the WebGPU baseline); no optional GPU features.
- Rendering goes through an sRGB view of the surface on desktop and web, so
  the same `Color` looks the same on both (web canvases offer no sRGB
  surface format, only an sRGB view format).
- The layer rule applies to every dependency kind, dev-dependencies included.
- `hive-api` (Boundary) may be a dependency only of `hive` and of games;
  ARCHITECTURE.md says only who hosts and who uses it.
- Logging through the `log` facade; `env_logger` on desktop (level `info`,
  `RUST_LOG` overrides), `console_log` and a panic hook on the web.

## Design

**Where input lives.** ARCHITECTURE.md gives "input" to `hive-platform`, but
`Button`, actions and their collection are Game API (ADR 0005) and
`hive-platform` cannot depend on `hive`. So `hive` owns them, along with the
winit → `Button` translation; `hive-platform` only delivers winit's events.
The crate map's "Owns" column changes accordingly (steps 1 and 3).

**`hive` (layer 4).** Two parts, split by the Cargo feature `client`
(default on):

- Always built (headless, ADR 0004 item 9): the Game API, the simulation and
  its loop. No window, GPU or clock access; time comes in as `Duration`s.
  - `TickRate` (Hz, `NonZeroU32`, `DEFAULT` = 30, `new(hz)` accepts 1..=240);
    `tick_duration()` is `1e9 / hz` integer nanoseconds (30 Hz → 33 333 333 ns:
    30.0000003 ticks/s, a drift nobody can see).
  - `FixedClock::new(rate)`, `advance(elapsed: Duration) -> u32` (ticks to
    run; `elapsed` clamped to 250 ms first; integer arithmetic, so tests are
    exact), `alpha() -> f32`: how far the present lies between the last two
    ticks, in `[0, 1)`. The integer ratio can round to 1.0 in `f32` (a
    remainder of one nanosecond less than a tick), so it is clamped to the
    largest `f32` below 1.
  - `Tick(u64)`; `Button` (plain enum: A–Z, the top-row digits 0–9, Space,
    Enter, Escape, Tab, Backspace, the four arrows, left and right Shift,
    Control and Alt as separate buttons, F1–F12, mouse Left/Right/Middle);
    `ActionId(u8)`; `ActionSet([u64; 4])` (256 actions); `TickInput { tick,
    down, pressed, released }` with `down(id)`, `pressed(id)`, `released(id)`
    (ADR 0005).
  - `Setup::action(&mut self, name: &str, default: Button) ->
    Result<ActionId, SetupError>`; `Setup::tick_rate()`. `SetupError`:
    `InvalidName` (not `namespace:name` with both parts non-empty
    `[a-z0-9_]`), `DuplicateName`, `DuplicateButton`, `TooManyActions` (> 256).
  - `Color { r, g, b: f32 }`, linear; `Color::from_srgb(r, g, b)`.
    `Frame { clear_color: Color }`, reset to `Frame::default()` (black) before
    each `present`.
  - `trait Game: 'static { fn init(&mut self, setup: &mut Setup) ->
    Result<(), SetupError>; fn tick(&mut self, input: &TickInput); fn
    present(&self, alpha: f32, frame: &mut Frame); }`. `tick` is the
    simulation; `present` is presentation and gets `&self`, so it cannot
    change the state. Rules 1 to 4 of ADR 0003 hold from now on: handles
    (`ActionId`), fixed entry points, plain data, batch-friendly input (one
    `TickInput` per tick). Rule 5 waits for M12: until then the game keeps
    its state in `self`, including the previous tick's values it needs for
    interpolation.
  - `Simulation<G: Game>`: `new(game, rate) -> Result<Self, SetupError>`
    (runs `init`), `step(&mut self, input: &TickInput)` (calls `tick`,
    advances the tick number), `present`, `tick()`, `actions()` (names and
    default buttons).
  - `InputCollector`, built from `actions()`: `button(button, down: bool,
    repeat: bool)`, `focus_lost()`, `take(tick) -> TickInput`. It ignores
    repeats and unbound buttons; `take` returns the sets and clears `pressed`
    and `released`. `focus_lost` sets `released` and clears `down` for every
    held action, so the next `TickInput` shows them released.
  - `Runner<G>` (the loop, headless): owns a `Simulation`, a `FixedClock` and
    an `InputCollector`. `input_*` methods forward to the collector;
    `frame(elapsed) -> u32` runs `clock.advance(elapsed)` ticks, each with
    `collector.take(tick)` then `simulation.step`, so the first tick of a
    frame gets the frame's presses and the rest only `down`, and with no tick
    the events wait for the next; `present(&self, &mut Frame)` resets the
    frame and calls the game with `clock.alpha()`.
- `client` only: `Config { title: String, tick_rate: TickRate }` and
  `run<G: Game>(game: G, config: Config) -> Result<(), RunError>`. On desktop
  it returns when the window closes; on the web it returns once the event
  loop is started. `run` initializes logging; on the first `resumed` (and
  only then) creates the window and starts creating the renderer, which
  arrives through a winit user event (on the web from `spawn_local`; on
  desktop from `pollster::block_on`, sent the same way). On that event it
  rereads `inner_size()` and calls `resize`, since the canvas may have been
  laid out meanwhile. Sizes are physical pixels; `Resized` and
  `ScaleFactorChanged` both resize. Each `RedrawRequested` is one frame:
  elapsed time since the last frame (`hive_platform::time::Instant`),
  `runner.frame`, `runner.present`, then `renderer.render` if the renderer is
  ready (before that, frames tick and present but draw nothing), then
  `request_redraw` for the next frame, unless the loop sleeps.

  The loop sleeps while the window has a zero size or winit reports
  `Occluded(true)`: it stops requesting redraws, so it uses no CPU and the
  simulation pauses. A non-zero `Resized` or `Occluded(false)` wakes it: the
  last-frame instant is reset, so the time asleep is not counted, and
  redraws resume. winit sends no `Occluded` on Windows or Wayland, so when
  `render` reports `Occluded` the loop does not sleep but slows down: it asks
  for the next redraw 100 ms later (`ControlFlow::WaitUntil`) and resets the
  last-frame instant on each of those frames, so the simulation pauses but
  the loop notices on its own when the surface draws again. A hidden browser
  tab stops redraws without an event; the 250 ms clamp bounds the first
  frame after it.

  Once a second, `log::info!` of the interval, ticks and frames in it, and
  the most ticks run in one frame. The winit `KeyCode`/`MouseButton` →
  `Button` translation lives here; other keys and buttons are ignored.

  Fatal errors (no surface, adapter or device; device lost) end `run` with an
  error after `hive_platform::show_fatal_error(msg)`. On the web, any failure
  to create the surface, adapter or device logs the underlying error and
  shows "WebGPU is not available in this browser. HIVE needs a browser with
  WebGPU turned on, such as a current Chrome, Edge, Firefox or Safari."
  (ADR 0002): without `navigator.gpu`, wgpu already fails at the surface.

**`hive-platform` (layer 3).** Every `cfg(target_arch = "wasm32")` of M0
lives here; `hive` and `hive-render` have none.
- Always built: `time::Instant` (re-exported from `web-time`, because
  `std::time::Instant` panics on `wasm32-unknown-unknown`);
  `init_logging()`, idempotent.
- Feature `window`: re-exports `winit`; `window_attributes(title)` (on the
  web, a canvas appended to the page body, focusable, and focused once
  created); `run_event_loop(event_loop, app)` (`run_app` on desktop,
  `spawn_app` on the web); `spawn(future)` (`pollster::block_on` on desktop,
  `wasm_bindgen_futures::spawn_local` on the web); `show_fatal_error(msg)`
  (logs it; on the web also writes it into the page in a `<p id="hive-error">`).

**`hive-render` (layer 3).** Depends on no HIVE crate. Its pass list is one
clear pass until the render graph (contract 3).
- `Renderer::new<W>(window: Arc<W>, width, height) -> Result<Renderer,
  RenderError>` (async), where `W: wgpu::WindowHandle + HasDisplayHandle +
  Debug + Send + Sync + 'static` (winit's `Window` is, on desktop and web;
  checked with wgpu 31 on both targets). The `Instance` is created with
  `InstanceDescriptor::new_with_display_handle(Box::new(window.clone()))`,
  which X11 and Wayland need, and the surface from `window.clone()`.
  `Renderer` is not generic: it keeps a boxed closure that captures the `Arc`
  and creates a surface from the instance, used again to recreate a lost
  surface.
- `resize(width, height)`: size clamped to `max_texture_dimension_2d`; a
  zero width or height leaves the surface unconfigured, and `render` draws
  nothing until a non-zero size arrives.
- `render(clear: [f32; 3]) -> Result<Presented, RenderError>`, linear RGB.
  `Presented` is `Yes`, `Skipped` or `Occluded`. The surface status decides
  the action through a pure function `surface_action(SurfaceStatus) ->
  SurfaceAction`, where `SurfaceStatus` mirrors `CurrentSurfaceTexture`
  without its texture, and `SurfaceAction` is one of `Draw`,
  `DrawThenReconfigure`, `Skip`, `SkipOccluded`, `ReconfigureAndSkip`,
  `RecreateAndSkip`, `LogAndSkip`: `Success` → `Draw`; `Suboptimal` →
  `DrawThenReconfigure`; `Timeout` → `Skip`; `Occluded` → `SkipOccluded`
  (reported as `Presented::Occluded`); `Outdated` → `ReconfigureAndSkip`;
  `Lost` → `RecreateAndSkip`; `Validation` → `LogAndSkip`. A device-lost callback sets a flag, and the
  next `render` returns `RenderError::DeviceLost`.
- `surface_formats(&[TextureFormat]) -> (format, view_format)`, pure: the
  first offered sRGB format, viewed as itself (desktop, no view format
  needed); else the first format with an sRGB view form (`add_srgb_suffix`
  differs), with that view (the web); else (only float formats) the first
  format as is.

**`examples/sandbox` (layer 5).** Depends only on `hive`. Actions
`sandbox:pause` (Space) and `sandbox:interpolate` (I). `Sandbox { hue,
previous_hue, turn: u32, paused, interpolate: bool }`, starting unpaused with
interpolation on: `turn` = 10 × tick
rate (from `Setup::tick_rate()`), so a turn takes 10 s at any rate; `hue`
counts ticks into the turn. `tick` stores `previous_hue`, toggles `paused`
and `interpolate` on `pressed`, then advances `hue` by one mod `turn` unless
paused. `present` uses `hue` alone without interpolation, and otherwise goes
from `previous_hue` to `hue` the short way across the wrap (`turn - 1` → 0);
the result becomes HSV (saturation 0.6, value 0.8, as sRGB) and
`frame.clear_color`. Native `main` reads `--tick-rate <hz>`; an invalid value
makes `main` return an error ("--tick-rate expects 1 to 240"), exit code 1.
`index.html` for Trunk, with CSS making the canvas fill the page.

**Layer test.** `crates/hive/tests/layers.rs` runs `cargo metadata --no-deps`
(`cargo_metadata` crate) and checks every workspace member against a table of
crate → layer holding every crate of ARCHITECTURE.md's crate map, planned
ones included (the map's `examples/sandbox` is the package `sandbox`). The
check is a pure function over (crate, its HIVE dependencies) pairs, so unit
tests feed it violating inputs. The test also reads the crate map table of
ARCHITECTURE.md and fails if it and the table disagree, so neither can change
alone.

**Gate.** `scripts/check.sh` gains a `headless` gate: `cargo clippy -p hive
--no-default-features --all-targets -- -D warnings`, then fails if `cargo
tree -p hive --no-default-features -e normal` contains `winit` or `wgpu`.

**ARCHITECTURE.md**, by step: 1 — `hive` skeleton, owns "app loop, Game API,
input actions, wiring"; "Simulation and presentation" names the default tick
rate, `TickRate` and `Game`; contract 6 points to `hive::Game`. 2 —
"Dependency rule" names the layer test and the two defaults above. 3 —
`hive-platform` skeleton, owns "window, events, time, logging, file access,
native/web differences". 4 — `hive-render` skeleton. 5 — "Simulation and
presentation" names `Runner`. 6 — the `client` feature and the headless build.
7 — `examples/sandbox` skeleton; "Where to start reading" lists `hive::run`,
`hive::Game`, `hive::Runner`, `examples/sandbox`.

Dependencies (in `[workspace.dependencies]`; all checked to build for
`wasm32-unknown-unknown` with Rust 1.95, except native-only ones):
- `wgpu` 31.0.1, default features (`hive-render`): ADR 0001.
- `winit` 0.30.13, default features (`hive-platform`, feature `window`): ADR 0001.
- `log` 0.4.35 (all crates): logging facade.
- `web-time` 1.1.0 (`hive-platform`): `Instant` on the web.
- `env_logger` 0.11.13, `pollster` 1.0.3 (`hive-platform`, desktop only).
- `wasm-bindgen` 0.2.130, `wasm-bindgen-futures` 0.4.80, `web-sys` 0.3.107
  (features `Window`, `Document`, `Element`, `HtmlElement`), `console_log`
  1.1.0, `console_error_panic_hook` 0.1.7 (`hive-platform`, web only).
- `cargo_metadata` 0.23.1 (`hive`, dev-dependency): the layer test.

## 1. feat(hive): add the game api and the fixed-tick simulation
- Status: done
- Changes: `crates/hive` (headless part: everything above `Runner` except
  `InputCollector`; no HIVE dependencies), `docs/ARCHITECTURE.md`.
- Tests: `FixedClock`: the cases of "Done when", including the 5 s frame
  after a 20 ms remainder; `alpha` stays below 1
  with a remainder of one nanosecond less than a tick; a zero `elapsed` gives
  no tick. `TickRate::new` rejects 0 and 241. `Setup`: each `SetupError`, ids
  in declaration order, `tick_rate()` as given. `ActionSet`: ids 0, 63, 64
  and 255. `Simulation`: a test game records ticks and inputs; `step`
  advances `tick()` and hands the game the input given.
- Decisions:
  - Modules of `crates/hive/src`: `clock` (`TickRate`, `FixedClock`), `input`
    (`Tick`, `Button`, `ActionId`, `ActionSet`, `TickInput`), `setup`
    (`Setup`, `SetupError`, `ActionDef`), `frame` (`Color`, `Frame`), `game`
    (`Game`), `simulation` (`Simulation`); all re-exported at the crate root.
    One concept per file, so the later steps (collector, runner, window) add
    files instead of growing these. No `client` feature yet: it arrives with
    step 6, when there is something to gate.
  - `TickRate::new` returns `Option`, not a `Result`: there is one way to fail
    and the sandbox's message ("expects 1 to 240") is its own. `MIN_HZ` and
    `MAX_HZ` are public constants, so callers can print the range.
  - `FixedClock` keeps integer nanoseconds in `u64`: the clamp bounds `elapsed`
    to 250 ms, so the sum cannot overflow. `alpha` divides in `f64`, then
    narrows to `f32` and clamps to `f32::from_bits(1.0_f32.to_bits() - 1)`.
  - The plan says a remainder of one nanosecond less than a tick rounds to
    1.0 as an `f32`; at 30 Hz it does not (1 ns is 3e-8 of a tick, above half
    the 6e-8 gap below 1.0, so it rounds down). It does at rates of 29 Hz and
    below, so the `alpha` test uses 20 Hz, where the clamp is what is tested.
  - `SetupError` variants carry the offending value (`InvalidName(String)`,
    `DuplicateName(String)`, `DuplicateButton(Button)`), so a log message
    names what to fix. `TooManyActions` carries nothing: the limit is a
    property of the whole list, not of one name, and the 257th action is only
    where the count overflowed. It implements `Display` and `Error`.
  - `Setup::action` checks in this order: name format, duplicate name,
    duplicate default button, 256 limit. `Setup::new` and
    `Setup::into_actions` are `pub(crate)`: only `Simulation` builds a `Setup`.
  - `ActionDef { name, default }` is the public type of `Simulation::actions()`;
    the plan only says "names and default buttons".
  - `ActionId` has a private field and a `pub(crate)` constructor, so a game
    cannot invent an id; `index()` is public. `ActionSet` is `Default` with
    public `contains`, `insert`, `remove`, `is_empty`, so a game's own tests
    can build a `TickInput` by hand; `TickInput` has public fields (plain
    data, ADR 0005) and a `Default`.
  - `Simulation::tick()` is the count of ticks run, which is the number of the
    next one, and `step` does not check `input.tick` (the caller numbers it).
    `Simulation::game()` gives read-only access, for tests (the sandbox's
    tests in step 7 need the ids its game stored).
  - `Button` variants are named `A`..`Z`, `Digit0`..`Digit9`, `F1`..`F12`,
    `ArrowUp`.., `LeftShift`.., `MouseLeft`..; position-based like winit's
    `KeyCode`, which step 6 translates from. The enum has `#[allow(missing_docs)]`
    because each variant is its own name; rustfmt puts one per line.
  - `Color::from_srgb` uses the IEC 61966-2-1 curve with `powf`; it is
    presentation, so platform differences in `powf` do not matter.
  - Tests of float results compare `to_bits` or a tolerance, because the
    workspace's clippy denies `float_cmp`. The 257th-action tests fill
    `Setup::actions` directly, since the 66 buttons cannot give 256 distinct
    defaults.
  - ARCHITECTURE.md: `hive` is marked `skeleton` already (the plan's list of
    changes says "`hive` skeleton"), though the loop arrives in step 5.

## 2. test(hive): check the layer rule of the architecture
- Status: done
- Changes: `crates/hive/tests/layers.rs`, `cargo_metadata` dev-dependency,
  `docs/ARCHITECTURE.md`.
- Tests: the workspace passes; the six violating inputs of "Done when"
  fail, each with a message naming the crates involved.
- Decisions:
  - The checker is `check(table, crates) -> Vec<Violation>` and the map
    comparison is `check_against_map(table, map_rows)`, both pure, with a
    `Violation` enum whose `Display` names the crates. Tests assert the exact
    variant and that the message contains the crate names. It all lives in the
    test file, not in a `hive` module: the rule is a property of the workspace,
    not API.
  - `Layer` is `Level(u8) | Boundary`, because `hive-api` has no number. Games
    are `Level(5)`; the "only `hive` and `hive-api`" check applies to that
    layer.
  - Violations beyond the six of "Done when", needed by the defaults: a crate
    other than `hive` or a game depending on `hive-api`
    (`ApiUsedByEngineCrate`), and a game depending on another game (caught as
    `SameLayer`).
  - A crate unknown to the table is reported once, whether it is a workspace
    member or only a dependency of one, and its own edges are not checked.
  - "HIVE dependency" means a dependency whose name is a workspace member;
    external crates are ignored. Dependencies are deduplicated across kinds
    (normal, dev, build) with a `BTreeSet`.
  - The table is keyed by package name: the map's `examples/sandbox` is read
    as `sandbox` (prefix `examples/` stripped). The map reader takes table rows
    whose first cell starts with a number or is `Boundary` and whose second
    cell is a crate; it asserts it found at least as many rows as the table,
    so a changed map format fails loudly instead of comparing nothing.
  - `cargo metadata` runs with `--no-deps` from the workspace root found via
    `CARGO_MANIFEST_DIR/../..`, so it needs no network and no cwd assumption.
  - The reader of the map and the `Violation` messages have unit tests too
    (`crate_map_parser_reads_layers_and_package_names`, the four map-comparison
    tests) so that the second half of the test cannot silently pass.
  - ARCHITECTURE.md's "Dependency rule" now also states that `hive-api` is a
    dependency only of `hive` and games; the plan lists this default as taken
    without asking.

## 3. feat(platform): add time, logging, windows and the event loop
- Status: done
- Changes: `crates/hive-platform`, `docs/ARCHITECTURE.md`.
- Tests: `Instant` advances across a short sleep (desktop). The rest wraps
  platform APIs and is checked by the sandbox's manual checks; the web half
  compiles in the `clippy-wasm` gate. Caveat (from review): `window` is off by
  default and no crate enables it until `hive` gets its `client` feature in
  step 6, so until then no gate compiles `window.rs` (clippy, wasm clippy or
  rustdoc); step 3 was checked by hand with `--features window` on both
  targets, and step 6 brings it under the gate.
- Decisions:
  - Layout: `lib.rs` (always built: `time` as an inline module re-exporting
    `web_time::Instant`, and `init_logging`) and `window.rs` behind the
    feature `window` (`window_attributes`, `run_event_loop`, `spawn`,
    `show_fatal_error`, `pub use winit`). The feature is off by default, so
    `hive`'s headless build (step 6) never compiles winit; `hive` will enable
    it from its `client` feature.
  - `window` also switches on `pollster` (native), `wasm-bindgen-futures` and
    `web-sys` (web): they exist only for the window helpers, so they are
    optional dependencies in the target tables, not built for a headless
    build. `wasm-bindgen` is not a direct dependency: no code here needs it.
    The workspace's `web-sys` entry carries the four features of the plan.
  - `init_logging` uses a `std::sync::Once`, and ignores the error of
    `try_init`/`console_log::init_with_level`: if the application installed a
    logger first, it wins.
  - `window_attributes` on the web sets `with_append(true)` and
    `with_focusable(true)`; the "focused once created" of the plan is winit's
    own `WindowAttributes::active` (true by default), which calls
    `canvas.focus()` on creation, so no extra code is needed.
  - `run_event_loop` returns `Result<(), EventLoopError>` on both targets
    (`Ok(())` right after `spawn_app` on the web), so callers have one
    signature; it is generic over the user event type `T` because the
    renderer arrives through a user event (step 6). `spawn` takes
    `Future<Output = ()> + 'static` on both targets, for the same reason: one
    signature that the web's `spawn_local` forces.
  - `show_fatal_error` on the web styles the `<p>` inline (fixed, over the
    canvas): the page's CSS makes the canvas fill the page, and a message
    below it would be off screen. Failures to build the element are ignored,
    since the error is already logged.
  - Tests: only what runs headless without a display: `Instant` over a 20 ms
    sleep (`>=`, never an upper bound, to avoid a flaky test) and
    `init_logging` called twice. The window helpers wrap APIs that need a
    display or a browser; they are type-checked on both targets by clippy
    (checked here with `--features window`, native and wasm32).
  - ARCHITECTURE.md: `hive-platform` marked `skeleton`, "Owns" as in the
    plan's list ("file access" is named though not built yet, since the plan
    says so).

## 4. feat(render): clear the window to a color
- Status: done
- Changes: `crates/hive-render`, `docs/ARCHITECTURE.md`.
- Tests: `surface_formats` with `[Bgra8UnormSrgb, Bgra8Unorm]` and with
  `[Bgra8Unorm, Bgra8UnormSrgb]`, both giving `Bgra8UnormSrgb` viewed as
  itself;
  with only `Bgra8Unorm` (view `Bgra8UnormSrgb`) and only `Rgba8Unorm`
  (view `Rgba8UnormSrgb`), the web cases; with `Rgba16Float` before
  `Bgra8Unorm` (`Bgra8Unorm` chosen); with only `Rgba16Float` (kept as is).
  `surface_action` for each of the seven statuses. Size clamping with zero
  width, zero height, and sizes over the limit.
- Decisions:
  - Layout of `crates/hive-render/src`: `lib.rs` (docs and re-exports),
    `surface.rs` (the pure, tested part: `surface_formats`, `clamp_size`,
    `SurfaceStatus`, `SurfaceAction`, `surface_action`) and `renderer.rs`
    (`Renderer`, `Presented`, `RenderError`, the only code that touches the
    GPU). The split keeps everything testable without a GPU in one file.
  - `surface_formats` returns `Option<(format, view_format)>`, `None` for an
    empty list; the plan's signature has no failure case, but wgpu can in
    principle offer no formats, and `Renderer::new` turns `None` into
    `RenderError::NoSurfaceFormat` instead of panicking. When the format is
    its own view, `view_formats` of the configuration stays empty; otherwise
    it lists the sRGB view (the web case).
  - `clamp_size(width, height, max) -> Option<(u32, u32)>` is the pure form of
    "zero leaves the surface unconfigured, larger sizes are clamped to
    `max_texture_dimension_2d`"; each side is clamped on its own (no aspect
    ratio is kept). The plan only names the behavior of `resize`.
  - `RenderError` has `Surface`, `Adapter`, `Device` (each wrapping wgpu's
    error, also as `source()`), `NoSurfaceFormat` and `DeviceLost`; `Display`
    and `Error` are implemented by hand, since no error-derive dependency is in
    the plan's list.
  - `Renderer` is not `Send` (the surface factory closure has no `Send`
    bound): on the web a wgpu surface belongs to the page's thread anyway, and
    step 6 sends it through winit's user event, which needs no `Send`. If step
    6 finds otherwise, it adds the bound here.
  - The surface is created by a boxed `Fn(&Instance)` closure that owns the
    `Arc` of the window, as the plan says; a lost surface (`RecreateAndSkip`)
    calls it again, and a failure there is `RenderError::Surface`, fatal.
  - `render` on an unconfigured surface (zero size) returns `Skipped` without
    asking the surface for a texture. A texture acquired as `Suboptimal` is
    drawn and presented first, then the surface is configured again.
  - Configuration constants: `PresentMode::Fifo` and `alpha_mode: Auto` (the
    plan's default and wgpu's own); `desired_maximum_frame_latency: 2` is the
    value `Surface::get_default_config` uses; `SurfaceColorSpace::Auto`, which
    gives sRGB for the formats chosen. The device is requested with
    `DeviceDescriptor::default()` plus a label: no features, `Limits::default()`.
  - The clear color is written through a view of `view_format`, as `a: 1.0`;
    the `f32` components widen losslessly to wgpu's `f64`.
  - The device-lost callback logs the reason at `error` and sets an
    `AtomicBool` (`Release`/`Acquire`); `render` checks it first. It also fires
    with reason `Destroyed` when the renderer is dropped, which nobody
    observes since the flag dies with it.
  - The adapter is requested with `compatible_surface` and default power
    preference; the chosen adapter's info is logged once at `info`, with the
    surface format.
  - ARCHITECTURE.md: `hive-render` marked `skeleton`; its "Owns" cell gained
    "surface" next to "wgpu device", since the crate owns the surface.
  - Tests are the plan's, one `#[test]` per case; `surface_formats` also gets
    the empty list, and `clamp_size` the exact limit and each side alone.
    `Renderer` itself has no test: it needs a GPU and a window; the sandbox's
    manual checks cover it. Both targets compile it under the gate
    (clippy and clippy-wasm).

## 5. feat(hive): collect input into tick commands and run frames headless
- Status: done
- Changes: `crates/hive` (`InputCollector`, `Runner`), `docs/ARCHITECTURE.md`.
- Tests: `InputCollector`: a press and a release before one `take` give
  `pressed` and `released` but not `down`; a key repeat, and an unbound
  button, change nothing; `focus_lost` gives `released` and no `down` on the
  next `take`. `Runner` with a recording test game: a frame of 3 ticks with
  one press gives `pressed` to the first tick only and `down` to all three; a
  press during a frame of 0 ticks reaches the next frame's first tick; tick
  numbers in `TickInput` match `Simulation::tick()`; `present` gets the
  clock's `alpha`.
- Decisions:
  - Two new files, `collector.rs` (`InputCollector`) and `runner.rs`
    (`Runner`), both re-exported at the crate root: one concept per file, as
    in step 1. Both are headless and need no feature.
  - `InputCollector::new(&[ActionDef])` stores a `HashMap<Button, ActionId>`
    built from the default buttons; the id of action `i` is `ActionId::new(i)`,
    matching `Setup::action`'s declaration order (an `as u8` cast, safe because
    `Setup` caps actions at 256). No rebinding, as ADR 0005 puts it out of M0.
  - `button` records only real transitions: a press of an action already down,
    or a release of one not down, changes nothing. The plan says repeats and
    unbound buttons are ignored; this extends it to a duplicate press without
    `repeat` (a window that re-sends a press) and a stray release (a key held
    when the window got the focus), so `pressed`/`released` are never spurious.
  - `focus_lost` walks the 256 bits for those in `down`; it runs on a window
    event, not per frame, so it needs no faster path.
  - `Runner::new` returns `Result<Self, SetupError>` (the error of `init`).
    Beyond the plan, `Runner` exposes `tick()` and `simulation()` (read-only):
    the tests need the recorded inputs, and the step-6 log and the sandbox
    tests need the tick count. `alpha` is not exposed: the test compares with a
    `FixedClock` fed the same time instead.
  - The test game of `runner.rs` sets `clear_color.r += 1.0` and
    `clear_color.g = alpha`, so a single call shows both whether the frame was
    reset (`r` is 1, not 6, from a dirty frame) and the alpha passed.
  - Tests added beyond the plan: a tap inside one frame survives the runner,
    `focus_lost` reaches the next tick through the runner, `Runner::new` passes
    on the error of `init`, and for the collector a held button, a duplicate
    press or stray release, `take` forgetting its sets, and `focus_lost` with
    nothing held.
  - ARCHITECTURE.md: the "Simulation and presentation" paragraph names
    `Runner` and `InputCollector`, as the plan's list says for step 5.

## 6. feat(hive): run games in a window on desktop and web
- Status: done
- Changes: `crates/hive` (`client` feature, `Config`, `run`, the winit
  application, button translation), `scripts/check.sh` (`headless` gate),
  `docs/ARCHITECTURE.md`.
- Tests: the button translation: a letter, a digit, a modifier on each side,
  each mouse button, and an unmapped key (numpad) giving `None`. The window
  loop is checked by the sandbox's manual checks.
- Decisions:
  - Layout: `client.rs` (`Config`, `RunError`, `UserEvent`, `run`) with the
    submodules `client/app.rs` (the winit `ApplicationHandler`),
    `client/buttons.rs` (winit key and mouse button to `Button`) and
    `client/stats.rs` (the once-a-second log). All behind `cfg(feature =
    "client")`; `Config`, `RunError` and `run` are re-exported at the root.
  - Cargo: `client = ["dep:hive-platform", "dep:hive-render", "dep:log"]`,
    default on. The two HIVE crates are path dependencies of `hive` itself
    (`workspace.dependencies` is for external crates); `hive-platform` is taken
    with its `window` feature. `hive` does not depend on winit or wgpu
    directly: it uses `hive_platform::window::winit` and `hive_render`.
  - `hive_platform::IS_WEB` (`cfg!(target_arch = "wasm32")`, a `pub const` in
    `hive-platform/src/lib.rs`) is new, outside the step's file list: the plan
    wants the "WebGPU is not available" text on the web only and no `cfg` in
    `hive`, and a constant is the smallest way to know. It is for text, not for
    behavior.
  - `RunError` has `Setup(SetupError)`, `Window(Box<dyn Error + Send +
    Sync>)` (event loop and window errors, boxed so winit's types are not part
    of `hive`'s API) and `Render(RenderError)`; `Display` and `Error` by hand,
    as in `hive-render`. `Config` also implements `Default` (title "HIVE", 30 Hz).
  - `run` shows each fatal error with `show_fatal_error` too (a `fatal`
    helper in `map_err`) for the errors before the loop starts (setup, event
    loop), since on the web nobody reads the returned value. Errors raised
    inside the loop (window creation, renderer start, `render`) are stored in a
    `Rc<RefCell<Option<RunError>>>` shared with `run`, because
    `run_event_loop` takes the app by value; after `event_loop.exit()` `run`
    returns the stored error. On the web `run` has returned by then, so
    only the page message exists.
  - Renderer start: `resumed` spawns the async `Renderer::new` through
    `hive_platform::window::spawn` and the result returns as
    `UserEvent::Renderer(Result<..>)`; `Renderer` did not need a `Send` bound
    (the user event needs none on either target, so step 4's note stands). The
    window is `Arc<Window>`, the same `Arc` the renderer keeps.
  - Messages on a failed start: the underlying error is always logged;
    on the web `Surface`, `Adapter` and `Device` errors show the plan's
    "WebGPU is not available" text (a browser with `navigator.gpu` but no
    adapter is the same thing for the user), the others and every desktop
    error show the error's own text.
  - Sleep: `refresh_sleep` computes `asleep` (zero width or height, or winit
    `Occluded(true)`) after every `Resized`, `ScaleFactorChanged`, `Occluded`
    and when the renderer arrives; on a transition to awake it resets
    `last_frame` and requests the redraw. `redraw` returns at once while
    asleep, and `ControlFlow` is `Wait` (set in `run` and in `about_to_wait`),
    so a sleeping window uses no CPU and the redraw chain simply stops.
  - Hidden surface (`Presented::Occluded`): `hidden` is set from `render`'s
    result; while set, `redraw` hands the clock `Duration::ZERO` (time dropped,
    simulation paused) and, instead of `request_redraw`, `about_to_wait` sets
    `WaitUntil(now + 100 ms)` and `new_events` requests the redraw on
    `ResumeTimeReached`. Any other result clears it. 100 ms is the plan's
    number (`HIDDEN_FRAME_INTERVAL`).
  - Synthetic keyboard events (`is_synthetic`, which winit sends on focus
    changes) are ignored: held keys are not "pressed" when the window gains
    the focus, and `Focused(false)` already calls `focus_lost`. Mouse events
    are always `repeat: false`. `CloseRequested` calls `event_loop.exit()`.
  - Only the first `resumed` creates the window (`window.is_some()` check), as
    the plan says; the first frame is requested there, so frames tick and
    present before the renderer arrives (they draw nothing).
  - `FrameStats::record(now, ticks) -> Option<Report>` takes the instant as an
    argument, so its two tests (a report each second and a fresh interval; a
    long gap giving one report of its real length) need no sleeping. The
    interval is real time, so after a sleep the first line reports its whole
    length with few frames, which says what happened.
  - Tests: the plan's button translation (letters, digits, named keys, a
    modifier on each side, each mouse button, and unmapped keys and buttons
    giving `None`), plus the two stats tests. No test for the loop, as the plan
    says.
  - Gate: `headless` is a shell function in `scripts/check.sh`, between
    `clippy-wasm` and `test`: clippy of `hive --no-default-features
    --all-targets`, then a `grep` of the `cargo tree` for `winit` or `wgpu` as
    whole names (also catches `wgpu-core`), failing with an `error:` line. I
    checked by hand that the same grep does match the tree of the default
    build. `cargo test -p hive --no-default-features` also passes (57 tests).
  - Step 3's caveat is closed: `hive`'s default `client` feature now turns
    `hive-platform`'s `window` on, so `window.rs` is compiled by clippy, wasm
    clippy and rustdoc.
  - ARCHITECTURE.md: a paragraph in "Simulation and presentation" on the
    `client` feature, `hive::run` and the `headless` gate; the crate docs of
    `hive` and `hive-platform` list `run`/`Config` and `IS_WEB`. CLAUDE.md's
    list of what the gate runs is not updated (not in the step's file list):
    the owner may want to add `headless` there.

## 7. feat(sandbox): turn the clear color's hue, paused with space
- Status: done
- Changes: `examples/sandbox` (`main.rs`, `index.html`), `.gitignore`
  (Trunk's `examples/sandbox/dist`), `README.md` (how to run it on desktop and
  web, and that the canvas takes the keyboard once clicked),
  `docs/ARCHITECTURE.md`.
- Tests: at 30 Hz, `turn` is 300 and at 2 Hz it is 20; `tick` advances the hue
  by one and wraps `turn - 1` → 0; a press of `sandbox:pause` stops it and a
  second press resumes it; `present` at `alpha` 0.5 between 299 and 0 gives
  the color of hue 299.5, not 149.5; with interpolation off it gives the
  color of `hue`.
- Decisions:
  - Layout: one binary, `examples/sandbox/src/main.rs`, with the game, the
    command-line parsing and the tests; it is small enough that splitting it
    would only add files. The same binary is the desktop executable and what
    Trunk builds to WebAssembly (`data-bin="sandbox"` in `index.html`), so
    there is no `cfg` in it: `std::env::args` is simply empty on the web.
  - `Sandbox` is valid before `init`: `turn` starts at 10 x the default rate
    (never zero, so no division by zero) and is overwritten by `init`; the two
    `ActionId`s are an `Option<Actions>`, since a game cannot make an
    `ActionId` up (`ActionId::new` is crate-private) and there is no default.
    `tick` without actions only advances the hue.
  - Constants `TURN_SECONDS` (10, the plan's turn), `SATURATION` 0.6 and
    `VALUE` 0.8 (the plan's numbers). `hue_color(turn_fraction)` is the
    standard six-sector HSV to RGB, taken as sRGB and converted with
    `Color::from_srgb`, as the plan says.
  - Interpolation: `step = (hue + turn - previous_hue) % turn` is the forward
    distance, so the wrap `turn - 1` -> 0 is 1, and a pause (`hue ==
    previous_hue`) is 0; the interpolated tick count is `previous_hue + step *
    alpha`, reduced modulo `turn`.
  - `--tick-rate` parsing is the pure `parse_tick_rate`, tested without
    running anything. Beyond the plan, any other argument is also an error
    ("unknown argument ..."), so a typo such as `--tickrate 2` is not silently
    ignored. A missing value, a non-number and a value out of 1..=240 give the
    plan's message. `UsageError` has `Debug` equal to `Display` because `main`
    returning `Err` prints with `Debug`, which would quote a plain string.
  - Tests: besides the plan's list, one for `I` toggling interpolation, one
    for `hue_color` at 0, 1/3, 2/3 and 1 of a turn (red, green, blue, red
    again), and one for `parse_tick_rate`. The pause and toggle tests drive a
    `Runner` with a press and release in one frame, which also exercises the
    collector. The no-interpolation test advances 7 ticks in one frame because
    9 x 33.3 ms exceeds the 250 ms clamp.
  - `index.html`: the canvas is appended by `hive-platform`, so the page only
    sets `html, body` to fill the screen with no margin and no scrollbars, and
    the `canvas` to `display: block; width: 100%; height: 100%`.
  - `.gitignore` has `/examples/sandbox/dist`, anchored, Trunk's output.
  - README: a "Running the sandbox" section; the line "nothing runs yet" is
    replaced. `trunk` is not installed here, so `trunk build` was not run; the
    sandbox does build for `wasm32-unknown-unknown` in the gate's wasm clippy.
  - ARCHITECTURE.md: the crate map status of `examples/sandbox` is
    `skeleton` (the layer test only compares crate and layer, not status);
    "Where to start reading" lists the four entry points the plan names.
