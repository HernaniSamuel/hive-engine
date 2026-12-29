# Plan: M18b Debug panel: metrics

Status: Approved
ADRs: none
Implementer model: sonnet
Base: 67acb6b
Goal: the metrics and the settings get a place each, where nothing moves but the numbers and the
graphs, and the panel costs a small part of what it costs today.

You see:
In the terrain, on desktop and in a browser: the metrics on the left, the settings on the right, the
game and its crosshair between them. Drag `sandbox:amplitude` while the terrain regenerates: the
slider stays under the mouse and the rows stay in place. Each row has a small graph; a click on the
row shows it large on top. A click on a tall bar freezes the panel and shows what each metric took
in that frame. Type in the search and only the matching settings are left. In a window narrower than
1000 points the two are tabs of one column. Agents check the scenes `panel`, `streaming`, `saving`,
`reload`, `rooms` and the new `narrow`, and `terrain`, which does not change.

Done when:
- `--benchmark --panel` on the development machine, medians of three runs, against those of step 1.
  A throwaway build of 0f3fd95 with the panel on, one run, gave `ui` 0.90 ms, `render.ui` 0.079,
  `gpu.ui` 0.035 and `frame.work` 1.39 ms a frame, at 684 frames per second.
  - `ui` averaged over all frames <= 0.10 ms;
  - `ui` averaged over the frames that ran the panel <= 1.5 ms: the average per frame times the
    frames, over the count the report gives in "longest, and in how many frames";
  - `render.ui` <= 0.12 ms and `gpu.ui` <= 0.06 ms.
- `node scripts/web-benchmark.mjs benchmark panel`, medians of three: `ui` averaged over all frames
  <= a third of step 1's. The targets are estimates: nobody has drawn the new panel yet. If one is
  missed, the owner decides with the numbers. The screen's scale is written down with them: over 160
  % the window has fewer than 1200 points and the map starts folded.
- `--benchmark` without the panel: mean and 99th percentile of the frame time not above those of
  0f3fd95 by more than 5 %, medians of three runs of each, taken in turns.
- A test: between two runs of the panel whose metrics differ in every value, in which of them are
  idle and in their graphs, every text and widget of the settings is at the same place, and so is
  every row of the metrics.
- No reference image changed. The quality gate passes.
- Manual: the owner does what "You see" says on desktop and in a browser, and finds the numbers slow
  enough to read.

Out of scope:
- The mark of changed values, undo, resets beyond today's `reset sliders`, sets of values, the state
  as text and the command line's values: M18c. The mark `*` and the button stay as they are.
- Tracy: later, without a date, when a picked frame does not explain a slow one. ADR 0008 leaves
  room for it, and the roadmap lists it unnumbered in phase 2.
- Remembering folds, the search or the tab between runs: no milestone yet.
- What makes the isolated slow frames of issue #28: a picked frame is a tool for it, not its fix.

Defaults taken without asking:
- Graphs of our own, not `egui_plot` 0.39 (which fits egui 0.38): bars and two lines need neither
  its axes nor its zoom, and one mesh a graph keeps the cost ours to bound.
- The panel is laid out at most 10 times a second unless it is touched, so the graphs advance in
  steps, not frame by frame; the numbers change 4 times a second.
- Groups come from the metrics' names (`render.scene` is of `render`), so a new metric finds its
  place alone. `frame` first, the others by name.
- 240 frames of history, as the frame graph has today: 4 s at 60 frames per second.
- The scene `sound` goes away: with the settings in their own column, `panel` shows the group
  `audio` too. `panel`, `saving`, `reload` and `rooms` share one size, 1280 wide and as tall as both
  columns need to be whole, the group `save` included; it is set by looking at the picture in step
  4, and again in step 5.
- Issues: of #17, only the test that clicks a choice at hand-picked pixels, in step 6.

## Design

All in the feature `client` of `hive` (layer 5), but the benchmark's word in the sandbox. No crate
below changes, unless step 5 needs it (see "The graphs"): `Metrics` already gives the last frame and
the statistics of the last second. Native and web run the same code. No contract of ARCHITECTURE.md
changes; its section "Debug UI" does.

**When it is drawn** (`debug.rs`, `app.rs`). Today every frame lays the panel out and tessellates
it. `DebugPanel` keeps its last `PanelFrame`, and `DebugPanel::due(now) -> bool` says whether to
make another: when it was touched, when egui's own `repaint_delay` has passed, or after 100 ms
(`REDRAW`). Otherwise the kept triangles are painted again, with no texture changes: those are
cleared once a render took them. What touches it is a list, `DebugPanel::touch()`, and not the
`repaint` that `egui-winit` answers, which is true for `RedrawRequested` too, so for every frame:

- an event of the pointer (moved, button, wheel, touch, left the window) that egui was given, so
  none while the cursor is captured;
- a key or text while a text field has the focus. Without one, `key_to_egui` no longer gives egui a
  key's press, only its release: egui asks for another run at once after one that had any event, so
  a held W, which repeats, would have the panel laid out on nearly every frame;
- a change of the window's size or scale, or of its focus;
- the panel being shown, and the cursor being captured or let go, which write to egui's input
  directly.

`ui` is recorded only in frames that ran the panel, so its mean on the panel is the cost of a run. A
change of a setting or parameter can only come from a run, so none is late. The screenshot always
runs it.

**What is shown** (new `client/readings.rs`; `history.rs` keeps `FrameSettings` alone).

```rust
struct Readings { rows: Vec<Row>, frames: Ring, /* when the numbers were last read */ }
struct Row { metric: Metric, kind: Kind /* Timing | Gauge */, shown: Numbers, idle: bool, history: [f32; 240] }
```

- `take(&mut self, now, &Metrics)`, called by `FrameTimer::end` after the metrics' frame is closed,
  in the window and in the screenshot: writes the newest frame into every row's history, NaN where a
  metric was not recorded, under the frame's number, and every 250 ms (`REFRESH`) copies the
  numbers. `refresh` copies them at once, for the screenshot. About 45 rows: 43 KiB, no allocation
  once every metric was seen.
- A row, once there, stays. `idle` when no frame of the last second recorded it: grey, with its last
  numbers, or `-` if it never had any. Every metric the engine's crates declare has its row from the
  start (a table `KNOWN` in `readings.rs`), so that the first save, edit or sound moves nothing;
  `jobs.messages` only on the web, the one place that records it. A metric missing from the table
  still gets a row when it is first recorded.
- `frame` is recorded in the frame after the one it measures, so it is written one place back. The
  times of the GPU (`gpu.*`) arrive some frames late (ADR 0041), by a number nobody knows: they have
  a graph, but no value in a picked frame, and their graph picks none.

**The places** (`panel.rs`, split into `panel/metrics.rs`, `panel/settings.rs`, `panel/graph.rs`).
Two windows of fixed width, 330 points at the left and 320 at the right, as tall as their content up
to the screen. In each, what is on top stays and the rest scrolls under it: the rows under the large
graph, the groups under the search. The map of the chunks stands left of the settings, folds by its
title and starts folded under 1200 points. Under 1000 points (`NARROW`) there is one column at the
left with two tabs, the metrics open at the start, and the map stays at the right edge. What fails
(the module, shaders, textures) and the state of the game's module are at the top of the left
column, over the tabs, seen in both, at most 160 points tall with a scroll of its own, so that a
long compiler's error does not push the rows off the screen; a failed save stays with its group, the
last of the settings, where its text pushes nothing. The game's parameters are the group
`parameters`, before `save`. What the panel remembers is one struct, `PanelState` (tab, search,
chosen metric, what is frozen), in `DebugPanel`.

**The metrics.** On top: frames per second, tick, the button `freeze`; the large graph; the worst
frames; a line, always there, for the picked frame. Under them the rows. A group is a first segment:
its own metric (`render`) is the head, its parts are under it, indented, by their last segment;
without one (`gpu`, `memory`) the head has no numbers. In a group the parts are in name order,
timings and gauges together: name, mean and maximum (a gauge: last and maximum), graph. A timing
whose mean is over its budget is red, as today. Times are in milliseconds, said once in the head of
the columns.

**The graphs.** The small one is 60 bars of a point, each the largest of 4 frames, grouped by the
frame's number, so that a bar keeps its height as it moves (the 60 newest groups, the last one
perhaps not full yet); the large one 240, of the chosen metric (`frame` at the start), with the mean
of the last second and the budget, if it has one, as lines, and under it the three worst of the 240,
each a button. A bar over the budget by more than 1 ms is red, as today. The top of a graph is the
least of 0.01, 0.02, 0.05, 0.1, ... ms (1, 2, 5, 10, ... for a gauge) that holds its largest value,
worked out with the numbers, 4 times a second; `frame` keeps today's 33.4 ms, so that its budget
line does not move.

Each graph is one `egui::Mesh` of rectangles, and a row outside the scroll's view makes none: at
most some 45 x 60 + 240 rectangles, 12,000 vertices or 300 KB with the indices. `render.ui` sends
them on every frame, kept or not. If that misses its target, step 5 lets `UiFrame` say that nothing
changed, and the painter of `hive-render` keep its buffers.

**Freezing.** Each run keeps a copy of what it drew (`Readings`, tick and map) until the next.
`freeze` holds that copy, and the panel shows it while the live ones go on; `resume` drops it. A
press on a bar of the large graph, or on a worst frame, picks a frame by its number and freezes: it
is looked up in the copy, that is, in the bars that were on the screen, since the live history has
moved on by some 6 frames at 60 frames per second. The columns then show the picked frame's values,
with `-` for what it did not record, and the line over the rows says how many frames before the last
one drawn it was, and its `frame`. A press on a bar or a worst value of `gpu.*` does nothing: the
frame it stands at is not the one it measured (ADR 0041). The settings are never frozen.

**The settings.** Each group is an `egui::CollapsingHeader`, open at the start. Over them a text
field: a field is shown if its label or its group's name holds the text, whatever the case, and
while there is text every group with a match is open and the others are hidden. `PanelVisitor` skips
the fields that do not match and writes nothing to them. What is searched is the text drawn: a
budget is `frame budget`. The lines under `chunks` and `save` show whenever their group does. There
is no `reset sliders` while there is text, since it would write to sliders not seen. A button clears
the text.

Dependencies: none.

## 1. feat(sandbox): benchmark with the panel shown
- Status: done
- Changes: `Benchmark::panel` (`benchmark.rs`, `app.rs`); `--panel`, last of `--benchmark`'s words,
  the page's `panel` and the script's word; the report's heading says `, panel on`; README;
  ARCHITECTURE.md.
- Tests: the arguments on both launchers; the app of such a run has its panel visible and one
  without does not. The commit body has the numbers of the old panel, on desktop and in the page.
- Decisions:
  - A measured run now drops the pointer too (moves, wheel, touch and the rest of
    `hidden_from_egui`), not only keys and mouse buttons (`is_users_input`, `app.rs`): with the
    panel shown, a pointer over it would add hovers, tooltips and scrolling to what is measured. It
    drops them with the panel off as well, so that both runs take the same input.
  - The report's heading with `, panel on`, last, is the desktop's `report_heading`. The page's
    report has no heading and `BenchmarkReport` says nothing of the options of its run, so it is
    unchanged: the page's address and the script's words say it.
  - `benchmark_of` takes `panel` as a parameter, as it takes the culling and the drawing.
  - `BenchmarkRun` allows `clippy::struct_excessive_bools`: `panel` made a fourth `bool`, each on
    its own.
  - The old panel, `--benchmark --panel`, medians of three runs, on a Ryzen 7 5700 and an RTX 3060
    (Vulkan), screen scale 100 %: `ui` 0.986 ms, `render.ui` 0.090, `gpu.ui` 0.038, `frame.work`
    1.55 ms a frame; `ui` ran in every frame (36,816 of them); frame mean 1.63 ms, 99th percentile
    2.52 ms.
  - The old panel in the page, `node scripts/web-benchmark.mjs benchmark panel`, medians of three,
    scale 100 % (the script's), 100 Hz screen: `ui` 1.521 ms, `render.ui` 0.242, `gpu.ui` 0.118,
    `frame.work` 2.37 ms a frame, `ui` in every frame (998); frame mean 10.0 ms, the screen's pace.
    A third of `ui`, the target of "Done when", is 0.51 ms.

## 2. perf(hive): lay the panel out ten times a second
- Status: done
- Changes: `debug.rs`, `app.rs`, `screenshot.rs`; ARCHITECTURE.md.
- Tests: `due` for each of its reasons and for none (a redraw request), on instants the test makes;
  a real run of egui while a key is held with no field focused leaves the panel not due until 100
  ms; a kept frame has the same triangles and no texture change after a render took them; a slider
  changed in a run reaches the game on the next tick. The commit body has the numbers.
- Decisions:
  - `DebugPanel` owns the kept frame: `run` returns only egui's `PlatformOutput`, `ui()` lends
    what was kept to `render`, and `painted()` clears its texture changes after it. A run replaces
    what was kept, so its textures must be rendered first; the window and the screenshot render
    after every run.
  - The time of a run is an argument (`run(now, ...)`), as `due(now)`'s, so tests make their
    instants. `due` is `now >= run + min(repaint_delay, REDRAW)`; `touch` and `set_visible` clear it.
  - `set_visible`, on showing and on hiding, drops the kept frame and makes the panel due: by the
    time it is shown again the picture is stale.
  - Which window events touch the panel is `touches_panel` (`debug.rs`), a pure function so that a
    redraw request can be tested. Pinch, pan and rotation count as the pointer (egui-winit gives
    egui an event for each); `CursorEntered`, the double tap and `ModifiersChanged` do not (no
    event, or one with nothing to show until the next run), nor do theme changes and dropped files.
  - `release_cursor` touches the panel although it writes nothing to egui's input: the plan lists
    the cursor being let go. It takes `&mut self` for that.
  - A consequence of giving egui no press without a focused field: egui's own shortcuts that need
    none (Ctrl and `+`/`-` zoom, Ctrl and `C` on selected label text) no longer do anything, and
    Escape no longer closes an open choice box (egui 0.38.1 closes a popup on the press), which
    stays open until a click. From the review: recorded, and Escape is not let through, as the
    Design says.
  - Desktop, `--benchmark --panel`, medians of three runs, on the machine of step 1: `ui` 0.0096 ms
    averaged over all frames (0.986 before), 1.32 ms over the frames that ran the panel (857 of
    117,843, 858 of 117,368, 852 of 117,191), `render.ui` 0.078 ms (0.090), `gpu.ui` 0.028
    (0.038), `frame.work` 0.47 ms a frame (1.55), frame mean 0.51 ms (1.63), 99th percentile
    1.11 ms (2.52).
  - The page, `node scripts/web-benchmark.mjs benchmark panel`, medians of three: `ui` 0.188 ms
    averaged over all frames (1.521 before; the target is 0.51), 1.80 ms over the frames that ran
    it (104, 102 and 107 of 998), `render.ui` 0.274 ms (0.242), `gpu.ui` 0.122 (0.118),
    `frame.work` 1.07 ms a frame (2.37).

## 3. feat(hive): keep the rows of the metrics in place
- Status: done
- Changes: `readings.rs` without histories, `panel.rs`, `debug.rs`, `screenshot.rs`;
  ARCHITECTURE.md.
- Tests: a metric that stops stays, idle, with its last numbers, and comes back; a first `save` adds
  no row, and every metric that the scenes record is in `KNOWN`; numbers do not change within 250 ms
  and do after; the groups and their order, with and without a head of their own.
- Decisions:
  - `Readings` is owned by `FrameTimer`, which closes the metrics' frame, and reaches the panel
    through `Shown::readings`; so `app.rs` changes too, one line and a test, though the step does
    not list it. `FrameHistory` and `Shown::history` stay until step 5.
  - A row is a metric and its `Kind`, since `Metrics` keeps timings and gauges apart. Its numbers
    are `Option<Numbers>`, `None` until first read (`-`). `idle` is worked out when the numbers are
    read, so a row greys at a read, not between two.
  - `take` reads at its first call and then 250 ms after the last read; `refresh` does not move
    that clock. A metric missing from `KNOWN` gets its row at a read. The window of `Metrics` is
    the last second, or the last 1024 frames, so rows grey after the shorter of the two, and above
    about 4100 frames a second, where it is shorter than 250 ms, such a metric recorded once can be
    missed (from the review).
  - The screenshot reads the numbers in `run_panel`, before each run, so that a test can tell that
    read from the timed one (from the review).
  - `KNOWN` lists `jobs.messages` on every target, and `Readings::new` leaves its row out off the
    web, so that the list is one.
  - The order is `(group is not frame, name, kind)`: a dot sorts before every other character a
    name may have, so plain name order keeps a group together with its own metric first.
  - A part's name is indented by two spaces in its cell (`PART_INDENT`); one of three segments
    shows its last alone.
  - The head of the columns is `ms`, `mean/last`, `max`: a gauge shows its last value under the
    timings' mean, and the unit is said there once. The values lose their `ms`.
  - The line `frame ... mean, ... max` over the graph is gone: the row `frame` says both, the
    Design's top has the frames per second alone, and it was a line that appeared with the first
    frame time and moved the rows. `no frames yet` is gone for the same reason: the graph and the
    table are always drawn. The tick stays under the table until step 4 moves it.
  - `screenshot` is now `picture`, which also returns the `FrameTimer`, dropped by the public
    function: the test that every metric a picture records is in `KNOWN` reads its rows. The
    metrics only the window records (`save`, `jobs`, `jobs.messages`, `mesh.edits`, `mesh.swap`)
    are listed by hand.
  - Tests of other parts of the panel use `Readings::empty()` (test only), or the rows of what they
    record: the engine's 37 rows would push the settings off their 640x480 screen.
  - Until step 4's two columns, the rows fill the one window: in the scenes `panel`, `sound`,
    `saving` and the like the settings are below the window's scroll.

## 4. feat(hive): give the metrics and the settings a place each
- Status: done
- Changes: the split of `panel.rs`, `map.rs`, `PanelState`; the scenes: `sound` removed, `narrow`
  added (`panel` at 800×960), the sizes; README, CLAUDE.md's list of scenes, ARCHITECTURE.md.
- Tests: the test of "Done when" on places, wide and narrow; at 1280 points the middle 200 are free
  over the whole height, with the map open at view distance 16, the sandbox's largest; the tabs
  under 1000 points; a failure is seen in both tabs, and with one of 100 lines the rows are still on
  a screen 720 points tall.
- Decisions:
  - `panel.rs` keeps the windows, the places and what both sides share; `panel/metrics.rs`,
    `panel/settings.rs` and `panel/graph.rs` (today's frame graph, unchanged, until step 5) draw
    the rest. The tests stay together in `panel/tests.rs`: they share their helpers.
  - `PanelState` holds the tab alone, the rest comes with its step. It is an argument of
    `panel::show` of its own, not a field of `PanelData`, which is built anew in every run.
  - 330 and 320 are the windows' widths with their frames: with the content that wide, the map at
    view distance 16 would reach into the middle 200 points of 1280. `MARGIN` (8) is also the gap
    between the map and the settings, and the
    map's distance from the top, which `map.rs` takes from `panel.rs` instead of an 8 of its own
    (from the review). `Window::default_width` is needed too: without it egui 0.38.1
    holds the window at its default 340 points, through the title bar.
  - The left window keeps the title `HIVE debug`, and is the one window of a narrow screen; the
    right one is `Settings`, which replaces the collapsing header of that name. The header `Game`
    became the group `parameters`, named as the other groups are, still without `reset sliders`.
    Groups fold in step 6. Without any group there is no right window.
  - Frames per second and tick are two lines, so that the tick does not move when the text of the
    frame rate changes length.
  - What failed is drawn in the order game, shaders, textures, over one separator, and takes no
    space without any.
  - `map::show` takes a `MapPlace` from `panel::map_place`, so that the widths stay in one module.
    The map folds through the `default_open` of its header, decided at its first run: a window made
    narrower later does not fold it, and the title does either way. Both limits are strict: 1000
    points are wide, 1200 have the map open.
  - The shared size of the scenes is 1280×1320: the tallest column, the metrics of `reload` under
    its error, ends some 1280 points down. `rooms` takes it too. `narrow` cuts the rows after
    `render.submit`, which scroll, and shows only a corner of the cube of the chosen block.
    `rooms`, which left that cube out at its old size, shows it now, and the docs of the scenes
    say so (from the review).
  - The panel's tests run at 1280×720: their 640×480 is now a narrow screen. The test of the places
    compares where every text is and, wide, the bounds of every shape of the settings' column, and
    takes its rows from `KNOWN`, half of them idle. `ChunkMap::empty` (test only) gives the map's
    size without a world.
  - The order `parameters`, then `save`, has a test of its own, which looks for the texts in the
    settings' column alone, as the metrics have a row named `save` (from the review).
  - The map's title is a `CollapsingHeader` inside a window without egui's title bar (from the
    owner's check). In egui 0.38.1 the title bar of a folded `auto_sized` window takes no width
    (`title_ui` in `containers/window.rs`), so the window, anchored at its right edge, was 2
    points wide and drew its title under the settings. The header takes its width and folds on one
    click anywhere on it; it has no line under it and no highlight of the window on top. A window
    that is not `auto_sized` would keep the widest view distance it ever showed, and an offset by
    the title's width would hold the drawing on egui's internals.

## 5. feat(hive): graph every metric and freeze them
- Status: done
- Changes: the histories in `readings.rs`, `panel/graph.rs`, `panel/metrics.rs`; `FrameHistory` goes
  away; ARCHITECTURE.md.
- Tests: the test on places takes in the graphs; histories with gaps, over more than 240 frames,
  `frame` one place back; the bars, lines and scale of a graph from its mesh; a click on a row; a
  press on a bar and on a worst frame, with 60 frames taken since they were drawn, picks the frame
  that was there; one on `gpu.*` picks none; frozen numbers, graphs, tick and map stay while the
  live ones change, and `resume` shows those; the values of a picked frame, `-` for `gpu.*`. The
  commit body has the numbers and what `take` costs a frame.
- Decisions:
  - `Readings` holds no ring of its own: `taken`, the count of frames given to `take`, numbers
    them, and a row's history is a ring under that number. Times are `f32` milliseconds, gauges
    `f32` counts (exact up to 2^24). `KNOWN` rows cost some 43 KiB.
  - A metric missing from `KNOWN` now gets its row in the frame that first records it, not at the
    next read (which step 3 decided), so that its history is whole. It shows `-` until the read.
  - A row's `top` is worked out at each read, in `f64` steps (the tens of 0.01 drift in `f32`).
    The graph's top is `top.max(budget)`, for `frame` `33.4.max(budget)` as before, in the small
    graphs too: the budget's line is then always inside, and the red bars compare the same way.
  - The mean line is of a timing that is not idle. A gauge has none: `GaugeStats` has no mean, and
    the last second is not known from the histories, which count frames.
  - The large graph's column of the newest frame of `frame` is empty (not measured yet). The picked
    bar is white, and the line of text over the graph names the metric and its top
    (`frame, up to 33.4 ms`), since the graph has no axis.
  - What the panel shows is a `View` (readings, tick, map): the live data or the `Snapshot`. The
    copy and the frozen one are the same value (`PanelState::drawn`): while frozen it is not
    replaced. So the map moved into `PanelData`, and `panel::show` draws it, not `DebugPanel`. The
    run that freezes or resumes still shows what it showed; the next one (egui asks for it after
    any event) shows the change.
  - A press is `primary_pressed` over the graph or button. It looks the frame up in the copy, the
    column or the worst index against the copy's own histories; a column with no bar picks
    nothing. While frozen, a press picks another frame from the same copy. `freeze` and `resume`
    are clicks, and `resume` also drops the pick.
  - With a picked frame the head reads `picked`, the second column is blank, a value over its
    budget is red, and a row the frame did not record (every `gpu.*`) is grey with `-`. The line
    reads `N frames before the last: frame X ms`, `-` if the frame's time is not measured yet.
  - A row senses a click over its whole width, on top of its labels (which would take it to select
    text). The three worst are buttons with monospace, padded text, so that they keep their width.
  - To fit the small graph in 330 points the number columns are 7 characters, not 10 (`999.999`
    still fits; the first is 9, its head `mean/last`, to which `picked` is padded so that a pick
    moves no column; from the review), and the columns 4 points apart, not 8.
  - The shared size of the scenes is 1280×1360: at 1320 the error of `reload` pushed the last row
    off.
  - `render.ui` missed its target with the graphs (0.131 ms, medians of three; the target is
    0.12), so the Design's fallback is in: `UiFrame::unchanged`, set by `DebugPanel` once a render
    took the kept frame. The painter keeps its buffers only if they were made for the same target
    size and scale, and forgets them on any call with a changed frame, a skipped one too
    (`apply_sets`, which every call makes), so a changed frame that was never drawn is not taken
    for uploaded.
  - Desktop, `--benchmark --panel`, medians of three, on the machine of step 1, scale 100 %: `ui`
    0.0083 ms averaged over all frames (target 0.10), 1.64 ms over the 598 frames that ran the
    panel (**target 1.5, missed**), `render.ui` 0.0034 ms (target 0.12; 0.131 before the
    fallback), `gpu.ui` 0.0425 ms (target 0.06), `frame.work` 0.46 ms, frame mean 0.51 ms, 99th
    percentile 0.86 ms. `take`, measured by a temporary timing in `FrameTimer::end`: 0.0054 ms a
    frame on average, 0.105 ms at most.
  - The page, `node scripts/web-benchmark.mjs benchmark panel`, medians of three, scale 100 %: `ui`
    0.204 ms averaged over all frames (target 0.51), 2.09 ms over the frames that ran it (96 or 97
    of 998), `render.ui` 0.051 ms (0.274 in step 2), `gpu.ui` 0.196 ms (0.122 in step 2; the graphs
    add triangles), `frame.work` 0.84 ms.

## 6. feat(hive): fold and search the settings
- Status: done
- Changes: `panel/settings.rs`; README; ARCHITECTURE.md. Closes one item of issue #17.
- Tests: the search by label, by group and in capitals; a hidden field is never written, and there
  is no `reset sliders` while searching; a folded group keeps its values and opens for a match;
  typing reaches no action of the game; the test of picking an option of a choice finds the box and
  the option by the text drawn, not by pixels.
- Decisions:
  - A group is `CollapsingHeader::show_unindented`: indented by some 18 points, the five levels of a
    quality would not fit the 320 points. The names are strong, as the labels before them.
  - While there is a search a header has an id of its own (`(name, searching)`) and is forced open,
    so that what was folded is folded again once the search is emptied; `open` on the one id would
    have left every matched group open. A click on a header does nothing then.
  - The lines under `chunks` and `save` are in the group's body, so a folded group hides them, the
    failed save's message and `paused: nothing is being saved` included.
  - Whether a group has a match is a visit of its own (`Matches`), which writes nothing, made only
    when the group's name does not match. Under `Tuning` a visit stores the value in force in the
    struct, as `settle` does with no panel: that is not the panel writing a hidden field.
  - The text searched of a slider is the drawn one, the mark ` *` included, so `*` finds the held
    sliders. A choice's options and a quality's levels are not searched: the Design names labels and
    groups. The text is not trimmed.
  - The field has a fixed id, so that it keeps the focus when what is above it in the narrow window
    (a failed reload) comes or goes. `clear` is at its right and always there, so nothing moves.
  - Grabbing the cursor takes the focus from a text field (`grab_cursor`, `app.rs`, not in the
    step's list): egui 0.38 lets a field go on a click, and the release of the click that captures
    is hidden from it, so the field would have kept the game's keys and typed them into the search.
    `grab_cursor` returns early without a window, so no test runs this line.
  - The test of typing is in `debug.rs`, on a run of `DebugPanel` and the loop's routing functions:
    winit's `KeyEvent` cannot be built outside winit, so no test gives the app a key.
  - Both tests that clicked a choice now find it by the text drawn (the one of two groups with the
    same label too); the tests that press a slider's rail take its left end from the header's title,
    less the indent of its icon.
  - `the_panel_scene_differs_from_chunk` (sandbox) compares the bottom row of the picture, not row
    959: the settings' column, with its headers and search, now casts its shadow there.
  - Desktop, `--benchmark --panel`, medians of three, on the machine of step 1, scale 100 %: `ui`
    0.0085 ms averaged over all frames (target 0.10), 1.68 ms over the 598 frames that ran the panel
    (**target 1.5, missed**; 1.64 in step 5), `render.ui` 0.0035 ms (target 0.12), `gpu.ui`
    0.0427 ms (target 0.06), `frame.work` 0.46 ms, frame mean 0.51 ms, 99th percentile 0.86 ms.
  - The page, `node scripts/web-benchmark.mjs benchmark panel`, medians of three, scale 100 %, 100 Hz
    screen: `ui` 0.209 ms averaged over all frames (target 0.51, a third of step 1's 1.521), 2.15 ms
    over the frames that ran it (98, 97 and 97 of 998, 998 and 997), `render.ui` 0.051 ms, `gpu.ui`
    0.198 ms, `frame.work` 0.855 ms.
