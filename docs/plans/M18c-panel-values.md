# Plan: M18c Debug panel: values

Status: Approved
ADRs: 0047
Implementer model: sonnet
Base: 78b6406
Goal: see which values were changed and put them back, compare two sets of them, and repeat what
the owner saw from a line of text.

You see:
Change ten values in the terrain, sliders of the game among them: each has a dot, its group says how
many, and the button `changed` lists only those. A press on a dot puts one back; `undo` and `redo`
walk through the changes; `reset all` puts back everything. Press `B`, change something, and the
metrics show A's numbers beside B's. Press `copy state` and paste: the values, the view and the
metrics, whose `values` and `view` lines go behind `--set` and `--view`. Agents check
`--screenshot panel` alone and with `--set sandbox:gravity=20,render.textures=off,audio.echo_level=2`
(dots and counts), `narrow`, `streaming`, `terrain` (must not change) and `terrain` with `--view`.

Done when:
- A test changes every value of the panel, one of each kind and all the parameters, and one press of
  `reset all` gives back each default, and what the game asks for where it asks.
- A test: the `values` line of the copied text, given to `--set`, gives the same `values` line.
- `--screenshot terrain --set ... --view ...`, linked and `--hosted`, shows those values from there,
  twice the same picture.
- A wrong name, value or view ends the program with a message that names it, before any window. Only
  a drawing that the world cannot draw is found later, after the first tick (step 4).
- `--benchmark --panel` and `node scripts/web-benchmark.mjs benchmark panel`, medians of three runs
  taken in turns with 78b6406: `ui` over the frames that ran the panel at most 15 % more (it was
  1.71 ms and 2.14 ms), and `ui` over all frames still under M18b's 0.10 ms and 0.51 ms. The second
  is the mean the report lists; the first is that mean times the frames, over the count in "longest,
  and in how many frames".
- No reference image changed. The quality gate passes.
- Manual: the owner does what "You see" says on desktop and in a browser, and pastes the text in
  another program in both (Chrome or Edge, and Firefox).

Out of scope:
- Copying in Safari, which may take a copy only inside the click's own handler, while egui sees the
  click in the next redraw: the text is then in the log. Not checked, for want of a Mac.
- Values kept between runs, more than two sets, sets with names: no milestone yet.
- Edited blocks and the player's state in the text: a save has them.
- The name of the GPU in the text, and pasting values into the panel: no milestone yet.
- Copy and paste in the search field: egui's own clipboard stays inside the program.
- `--no-culling`, `--mesher culling`, `workers=0` and `heavy` stay, though `--set` can say the same.

Defaults taken without asking:
- Buttons only, no Ctrl+Z: a key reaches egui only while a text field has the focus (M18b).
- Undo has a redo and 100 steps. A drag, or typing in one field, is one step.
- `--set` on a window with a save acts as a hand on the sliders: the game's parameters are then
  saved. `--no-save` avoids it, and README says so.
- A screenshot with `--set` or `--view` is written to `<scene>-changed.png`
  (`<scene>-hosted-changed.png`), so that it is never taken for the plain scene.
- `reset sliders` and the mark `*` go away: the group's `reset` and the dot replace them.
- Issue #54 is step 4 (the owner's choice).

## Design

In `hive`'s feature `client` (layer 5), but the clipboard (`hive-platform`), the option `view`
(`sandbox-game`) and the launcher. Contract 4 loses `Settings::reset`, which only reached sliders and
has no caller left (step 5).

**Values** (new `client/values.rs`, ADR 0047).

```rust
pub struct Values(Vec<(String, String)>);          // public: FromStr, Display, Default (none), Eq
pub enum ValuesError { .. }                         // no `=`, an empty name, a name twice
enum Value { Toggle(bool), Quality(Quality), Choice(&'static str), Number(f32), Time(Duration) }
type State = Option<Value>;                         // None: not changed
```

`Values` keeps texts, since names are known only after the game's `init`. `Config`, `Benchmark` and
`Screenshot` gain `values: Values`. They are applied last, over what the scene or the benchmark sets,
after a save's parameters were restored and before the first tick; what is refused is
`RunError::Value(String)` or `ScreenshotError::Value(String)`, before the window opens. A name is
looked up in every group, shown or not: `jobs.web_workers` is accepted on desktop, where it does
nothing, and `save.interval` without a save.

An empty text is refused, like a name with nothing after it.

`Tuning` becomes the one place that knows states. At its creation it visits a default of each
settings struct and keeps the values as the defaults of toggles, qualities, choices and budgets; a
slider says its own. It reads all states, in the panel's order, and writes one: `None` lets go of a
held value or writes the default, `Some` holds or writes. It writes to the structs themselves, not to
a `Layered`, which would take a written default for the player's hand, and to parameters through
`Runner::input_param`. The microphone is read for its mark and written only as `None`, by a reset;
the text, the sets and the steps of undo leave it out.

**What the panel shows** (`panel/settings.rs`). Two rows of buttons under the search stay on top with
it: `undo`, `redo`, `A`, `B`, `drop`; and `changed`, `reset all`, `copy state`. All are always there,
grey when they have nothing to do. Each field has a gutter of 12 points at its left, always there,
where a changed one has a dot: a button whose tooltip gives the default. A group's header has, at
its right, the count and `reset`, in a place kept for them. The settings' window grows by the gutter,
from 320 to 332 points. With text in the search or `changed` pressed, groups have no `reset`, as
today, since it would write to fields not seen; `reset all` always means everything.

`DebugPanel::run` reads the states before it draws and again after, inside what `ui` times, into two
vectors it keeps; `PanelData` gives the first, and the defaults, to the widgets by position. Names
are made only for what differs and for the copied text, so a run that nobody touches makes none.

The panel does not write a reset itself: `run` also returns an `Option<Action>` (`Reset(One | Group |
All)`, `Undo`, `Redo`, `Switch`, `Drop`, `Copy`), which `App` carries out after it, when the structs
are no longer lent, and touches the panel. The screenshot, with no input, gets none.

**Undo and sets** (new `client/edits.rs`). A state that differs after a run is an edit: (name, before,
after). It joins the last step only if that step is of the same value and still open; otherwise it
starts one. At the end of the run that started it, a step is open if the primary button is down or a
text field has the focus, and it closes at the end of the first run where neither holds, or where the
focus is on another field. So a drag is one step, typing a number is one, and two clicks are two. A
reset is one step, closed. Undo writes the `before` of a step, redo the `after`; a new edit empties
redo. Only the names of the step are touched, and one that is no longer declared after a reload is
passed over.

`A` is in force at the start and `B` is empty. A press on an empty set makes it a copy of the states
in force, at first and again after `drop`, which forgets the set not in force. A change of set keeps
the states and the numbers of the one left and writes the other's; each set has its own undo. The
numbers are each row's first column (mean or last) of the live readings, frozen or not, and are kept
only if they were read more than a second, the window of `Metrics`, after the set came into force;
otherwise those kept before stay, or `-`. While there is another set, the metrics' second column is
its numbers under its name instead of `max`; a picked frame leaves the column empty, as today.

**The drawings a world offers** (issue #54). `ChunkSettings` is told each frame what the world can
draw. In a large or streamed world it lists only `culling` and `greedy`, and in a streamed one it
leaves out `remesh every frame`. A pick that stops being offered is replaced, before the panel runs,
by the default, for good: `cubes` and `naive` by `greedy`, the remeshing by off. So the state, the
text and the picture always agree, and a set or an undo that brings such a pick back meets the same
end. It is no edit. The lines under the group go away. Whether a world is large or streamed is known
after its first tick: if the `values` given at the start hold one that is then not offered, the run
ends with the same error as above, from the window, the benchmark and the screenshot. `off` for the
remeshing is what such a world does, so it is accepted. A world that grows large later only replaces
the pick.

**The text** (new `client/state_text.rs`, a pure function), of what the panel shows, frozen or picked
frame included:

```
HIVE state
build: debug, desktop, 1920x1080 at scale 1.25
start: --world terrain
tick: 5123 at 30 Hz
view: 12.5,40,-3,1.57,-0.3
values: sandbox:amplitude=200,render.chunk_borders=on
values A: render.chunk_borders=on
metrics (ms; mean or last, max, A):
frame 2.110 10.531 3.480
...
```

`values` is the set in force and `values A` or `values B` the other, if there is one; neither is ever
empty, since `render.chunk_borders` is always there (ADR 0047). `start` is `Config::start`, a new text
in which the launcher names what it opened; empty, no line. The sandbox gives `--world <name>` on
desktop and `page, --world terrain` in a page, and nothing else: `--set` and `--view` have lines of
their own, and the save is the owner's. The columns are always these, `max` included, whatever the
panel shows; the last is there with another set, `-` in a row it has no number for. `view` is
the frame's camera: position, then the yaw about +Y and the pitch about X of its rotation, in
radians. A metric never recorded is left out and an idle one ends in `idle`; with a picked frame the
numbers are its own, and the heading says so.

**The clipboard** (new `hive-platform` `clipboard.rs`, feature `window`): `Clipboard::copy(String)`
and `poll() -> Option<Result<(), String>>`. Native: `arboard`, one object kept for the life of the
window, since on X11 the program that copied serves the text. Web:
`navigator.clipboard.writeText`, whose promise answers later; the object is missing on a page that is
not secure (HTTP on another machine), which is checked before the call. The button says `copied` for
two seconds; on failure `in the log`, where the text then is.

**The sandbox.** `--set <values>` and `--view <x,y,z,yaw,pitch>` are taken out of the arguments, from
any place and at most once each, before the rest is read as today. The window, `--screenshot` and
`--benchmark` take `--set`; the window and `--screenshot`, but not `editing`, whose script moves the
camera, take `--view`; `--record` neither. The benchmark's heading adds `, set <values>`. The page
reads `set` and `view` from its address, the second only without `benchmark`; the script passes both
words on. `--view` is the game's option `view`, so it crosses to a module: after the opening, and
again in tick 0, over what a save restored, it puts the camera there, flying, with a body left where
it is. A reload goes on counting ticks (ADR 0036), so it does not send the camera back. The launcher
refuses a view that is not five finite numbers, has a coordinate beyond a million blocks, where `f32`
steps are a sixteenth of a block, or a pitch beyond a quarter turn; the game then brings the pitch to
its own limit of 89 degrees, as it does a save's.

Dependencies:
- `arboard` 3.7.0, `default-features = false` (text only), in `hive-platform`, native only: the
  clipboard of Windows, macOS and X11 (Wayland through XWayland). MIT or Apache-2.0; brings
  `clipboard-win` on Windows and `x11rb` on Linux. Not `egui-winit`'s feature `clipboard`, which
  brings it with images and `smithay-clipboard`, and does nothing on the web.
- `web-sys`: feature `Clipboard`.

## 1. feat(hive): name every value and set it at the start
- Status: done
- Changes: `values.rs`, `tuning.rs`, `client.rs`, `app.rs`, `benchmark.rs`, `served.rs`,
  `screenshot.rs`; ARCHITECTURE.md.
- Tests: the list of all names, each unique, and no option with a comma, `=` or space; every kind of
  value written and read gives the same bits; each error; a value given is in force on the first
  tick, a parameter over the save's; one a game asks for stays held while the game changes it; the
  microphone is refused.
- Decisions:
  - `Value` and `Kind` (what a field takes, with its range or options) and the
    naming rule are in `values.rs`; only `Tuning::set` touches structs. `Value`
    writes itself with `Display`, which only tests use until the copied text.
  - No reading of states, no defaults and no `State` yet: nothing of step 1
    calls them, and dead code fails the gate. Steps 5 to 7 add them.
  - `Tuning::set` takes the groups as a slice, listed by each caller as
    `settle`'s are: `App::set_values` and `screenshot`'s `given`. It puts no
    group behind a `Layered`, and always includes `jobs` and `save` (a
    temporary `SaveSettings` without a save).
  - A parameter is looked up first; a name with `:` cannot be a field's. It is
    written by `input_param`, so the first tick has it.
  - The first wrong value returns; those before it are already written, which
    does not matter since the run ends.
  - `ValuesError` is `NoValue` (a part with no `=`, the empty text included),
    `NoName` and `Twice`. `name=` parses and is refused when set, where what was
    expected is known. `Values::default()` displays as the empty text, which
    does not parse.
  - A number is refused outside its range and if not finite; nothing is
    trimmed. A budget is read as `digits[.digits]`, at most six decimals (a
    nanosecond), by integers so that it does not move; its limit of 1000 ms is
    the end of the panel's drag (`BUDGET_MAX_MS`, now shared with it).
  - `budget_label` moved from `panel/settings.rs` to `values.rs`, since the name
    follows the label drawn.
  - `audio.microphone` is refused with `on` and `off` alike, with a message of
    its own rather than "no value of that name".
  - `launch` sets the values after `measure` and `keep`, before the event loop
    is made, so a wrong one opens no window and a test without a display can
    see it; the loop's proxy reaches the app through a `OnceCell`.
  - `screenshot` builds its settings before the ticks and the GPU device, in a
    new `given`, which also keeps `picture` under clippy's line limit.
  - `served.rs` needed no change: a measured page's values come through
    `benchmark::config`, and a played one's are in its `Config`.
  - The sandbox's struct literals give `Values::default()`, so that it builds;
    the arguments are step 2's.
  - `Values` and `ValuesError` are exported by `hive`; `Values` has no public
    accessor, since a launcher only parses and displays it.

## 2. feat(sandbox): take values from the command line and the address
- Status: done
- Changes: `desktop.rs`, `page.rs`, `main.rs`, `web-benchmark.mjs`, README, CLAUDE.md
  (Screenshots), ARCHITECTURE.md.
- Tests: `--set` in each command and place, twice, missing its text, and with `--record`; the file's
  name; the heading; the page's word with and without `benchmark`.
- Decisions:
  - `parse_command` returns the command and the `Values` beside it, empty
    without `--set`, so the variants of `Command` do not change; the old reading
    is `parse_without_values`. `--record` is refused after it is read.
  - `take_option` takes a flag and its text out of the line, for `--view` to
    use too. A text that starts with `--` is the next option, so the flag is
    missing its text. It is taken out before the rest is read, so `--save --set
    a=1 name` reads as `--save name`.
  - "Values were given" is `values != Values::default()`, for the file's name
    and the heading: a given text is never empty.
  - The address is not percent-decoded, and no decoding was added. A browser
    leaves the `%`, `:`, `,` and `=` of a query as typed, so
    `set=audio.volume=25%` arrives whole (checked with the built page in a
    Chromium browser, `audio.microphone_gain=200%` too). An address that writes
    `25%25` is refused, naming it. The script passes `set=` on as typed.
  - `hive::show_fatal_error` is new, over `hive_platform`'s: the plan does not
    say how the page shows a `set` that does not parse, the engine never sees
    it, a page shows nothing of what `main` returns, and a launcher may not use
    `hive-platform`. A wrong name or value is shown by the engine, as before.
    The owner accepted it as part of the public API. From the review: it calls
    `init_logging` first, which only the `run` functions did, so that the
    message reaches the log (the browser's console) too.
  - The page's `asked` reads the address into a measured or a played run, so
    that the tests cover the word both ways; `measured` is unchanged and its
    values are written after it.
  - CLAUDE.md no longer says that `--screenshot` is alone on the line.

## 3. feat(sandbox): start from a given view
- Status: done
- Changes: `sandbox-game` (`lib.rs`, `saving.rs`), `desktop.rs`, `page.rs`, `web-benchmark.mjs`,
  README, CLAUDE.md.
- Tests: the camera after the first tick is the one given, its position bit for bit and its angles
  within 1e-5 (a pitch past 89 degrees gives 89), in every world and opening that takes it, linked and
  hosted, and over a restored save;
  a reload after moving away leaves it there; the body of `collision` still moves; each wrong view is
  refused; `editing`, `--benchmark` and `--record` refuse the argument.
- Decisions:
  - The game keeps the view as a `flight::Pose` in `Sandbox::view`; `take_view`
    applies it at the end of `create` (for the frames before the first tick)
    and at the start of tick 0, before the terrain is asked for around the
    camera. It sets `previous_position` too, so the cut is not interpolated.
  - The game reads the text itself (`view_of`) and ignores one that is not five
    finite numbers, as it does its other options; only the launcher refuses. It
    clamps the pitch to `MAX_PITCH` and leaves the yaw, which the first turn of
    a tick wraps into one turn.
  - The launcher's check is `view::check`, a new `examples/sandbox/src/view.rs`
    shared by `desktop.rs` and `page.rs`: the page does not link the game. The
    limits are inclusive; nothing is trimmed, as in `--set`.
  - `parse_command` returns the view's text beside the values; the text goes to
    the game as typed. The old `parse_without_values` is
    `parse_without_options`. `Scene::game` is now only the tests'.
  - `--benchmark` and `--record` refuse `--view` after the line is read, as
    `--record` does `--set`. A page with `benchmark` does not read `view`, so it
    does not check it either.
  - `Asked::Play` carries the game's options beside the `Config`.
  - Hosted cases and the reload are one test in `hosted_tests.rs`, since only
    the launcher's tests have the built module; the linked ones are in
    `sandbox-game` (`lib.rs`, `saving.rs`).
  - Checked by hand: `--screenshot terrain --set ... --view ...` twice, linked
    and `--hosted`, gave four equal files; the built page took `view=` through
    `web-benchmark.mjs --picture` in a Chromium browser.

## 4. fix(hive): offer only the drawings a world can draw
- Status: done
- Changes: `drawing.rs`, `app.rs`, `screenshot.rs`, `benchmark.rs`, `panel.rs`, `panel/settings.rs`;
  ARCHITECTURE.md. Closes #54.
- Tests: what is listed in a small, a large and a streamed world; a pick replaced when the world grows
  large; `chunks.drawing=naive` ends a run of the terrain and not of the shapes.
- Decisions:
  - `WorldKind` (small, large, streamed) in `drawing.rs` is what a world can
    draw; streamed wins over large. `ChunkSettings` keeps it in a private field
    that only `offer` writes, so a kind is never set without replacing the pick.
  - `culling` and `greedy` are the last two of `ChunkDrawing::NAMES`, so the
    shorter list is a tail of it and the choice's index is counted from its
    start.
  - `offer` is called where the game's values are settled, after the frame's
    ticks: by `App::settle` and by each render of a screenshot.
  - The cache keeps `ChunkDrawing::in_large_world`: its tests and the
    screenshot's meshing during the ticks hand it settings nobody offered.
  - `drawing::check_given` reads the given texts rather than the structs, which
    by then may have replaced the pick. `check_given`'s message is its own:
    a field that is not listed would otherwise be "no value of that name".
  - The window and the benchmark check after the first frame that ran a tick
    (`App::check_values`), which may have run more than one; a screenshot after
    its tick 0. With no tick there is no world to hold them against.
  - The window checks after that frame was presented. Found by running it: on
    Windows with Vulkan, ending the loop from the first redraw, before anything
    was shown, killed the process (exit 125 or 127) instead of returning the
    error; from the second on it returns it. Other errors of a first redraw go
    the same way and were not touched.
  - `PanelData` loses `large_world` and `streamed`: the list says it, so the
    lines under the group and their tests go.

## 5. feat(hive): mark changed values and reset them
- Status: done
- Changes: `panel.rs`, `panel/settings.rs`, `debug.rs`, `app.rs`, `tuning.rs`, `hive-diagnostics`
  (`Settings::reset` goes away), README; ARCHITECTURE.md (contract 4 and "Debug UI").
- Tests: "Done when"'s `reset all`; one and a group; a reset gives back what the game asks for and
  follows it after; a parameter's reaches the next tick; a microphone that is on has a dot and each of
  the three resets turns it off; `changed` lists those and no others; no widget moves when a value
  becomes changed. The commit body has the numbers of `ui`, before and after.
- Decisions:
  - `ui`, the median of three runs of each taken in turns with 78b6406 (built
    in a worktree), RTX 3060, `--benchmark --panel` of a release build and
    `web-benchmark.mjs benchmark panel` of a release page. Over the frames that
    ran the panel (the report's mean times its frames, over the count in
    "longest, and in how many frames"): desktop 1.704 ms before and 1.724 ms
    after (+1.2 %), web 2.099 and 2.209 ms (+5.2 %). Over all frames: desktop
    0.0087 and 0.0088 ms, web 0.206 and 0.215 ms.
  - `Key` (a field by group and label, a budget's by its metric's name; a
    parameter by its position), `ValueState` and `Reset` are in `tuning.rs`,
    `Action` in `panel.rs`, `State` and the name `parameters` in `values.rs`.
    Only `Action::Reset` exists yet, and `Tuning::reset` writes only "not
    changed": steps 6 to 9 add the rest.
  - The widgets find their state by `Key`, not by position: a streamed world
    leaves a field out of `chunks`, and positions would no longer match those
    of the default struct. Some forty entries, searched linearly.
  - `Tuning::read` takes the groups as the panel is given them, under their
    `Layered`, since `Slider::held` is what says a held value is changed. A
    slider is changed if held or not at its `default` bit for bit; a toggle,
    choice or budget if it differs from the default struct's. A choice is kept
    and reset by its option's name, since a large world lists fewer.
  - `Tuning::default` lists the seven settings structs, so a new struct is
    added there. A field of a struct not listed has no state and no dot.
  - `DebugPanel::run` reads the states only before the panel; the read after
    it comes with the edits of step 6. It reaches `Tuning` through
    `Shown::tuning`, and returns the `Action` beside egui's output.
  - `App::every_group` lists every struct for `set` and `reset`, with a
    temporary `SaveSettings` without a save, so `reset all` also lets go of an
    interval given to a window with none. `App::lend_to_panel` was taken out
    of `run_panel`, so that a test presses `reset all` on the app's own wiring
    (`DebugPanel::show` is `pub(super)` for it).
  - A group's count and `reset` are drawn over the right of its header in a
    child that takes no place, only while the group has a changed value: an
    always grey `reset` on every group would be noise, and nothing moves
    either way. The count stays while a filter hides `reset`.
  - `changed` opens the groups as a search does, and hides a group with no
    changed value, the status of `save` with it. It can still be pressed off
    when nothing is changed any more.
  - The dot is `\u{2022}` in the theme's warning colour, the strong text colour
    under the pointer, painted in the gutter with an id of its own
    (`Id::unique` of the key), so that the ids of the field's widgets, and so a
    drag, do not change when it appears. The tooltip says `default: <value>`,
    with ` ms` for a budget.
  - Buttons of later steps are not drawn yet: the row has `changed` and
    `reset all`.
  - The 12 more points of the settings' window move the map 6 points into the
    200 that the M18b plan's test kept free in the middle of a 1280 screen
    (the map now starts at 734); the test says 194. The owner accepts the 194
    points.
  - From the review: while `changed` is pressed, a field in use stays listed
    after its value passes through the default, or a drag or the typing would
    end there. In use is: a widget of its row has the keyboard, or a button
    that went down on the row is still down (the position counts only at the
    press, since rows above may leave the list during the drag). The keys are
    kept in egui's temporary memory and rebuilt each run. The dot and the
    group's count still follow the value, so a group may show such a field with
    neither.
  - The narrow screen's one window keeps its 330 points.
  - The panel's tests read the states with `Tuning::read` before each run; the
    ones of the old `reset sliders` and `*` were replaced.

## 6. feat(hive): undo and redo changes of values
- Status: done
- Changes: `edits.rs`, `debug.rs`, `app.rs`, `panel/settings.rs`; ARCHITECTURE.md.
- Tests: a drag over several runs is one step; two clicks on one box are two; a drag of one slider and
  then of another, and a drag and then typing in another field, are two; undoing the first change of a
  value the game asks for lets go of it; a reset is undone whole; redo, and an edit after an undo;
  the 101st step; the microphone is not touched; a parameter gone after a reload is passed over.
- Decisions:
  - `Edits` (`client/edits.rs`) belongs to `DebugPanel`: it reads the states
    before and after, and the window's `App::act` takes from it through
    `DebugPanel::edits`. A screenshot's panel has one that stays empty.
  - A step keeps each value by name, made by `ValueState::name` only for what
    differs; a budget is told by its `Value::Time`, since its key is the
    metric's name and its name follows the label (`budget_label` now takes
    that name, not the `Metric`).
  - The search field does not keep a step open, unlike other text fields: egui
    surrenders its focus only on a click, so it stays through a drag, and two
    drags of one slider would be one step.
  - A step that ends where it began (a drag back to the start) is dropped when
    it closes; redo is already empty by then. A reset that changes nothing is
    no step and keeps redo. Hiding the panel closes the open step.
  - A reset's step is the difference of two reads of all seven structs around
    it (`Tuning::read_structs`, which lays the hold over them), so a value of
    `jobs` that `--set` gave is in it on desktop too.
  - `Tuning::write` and `Tuning::reset` share one visitor (`Put`, replacing
    `Restore`). A step's state is written typed, not through its text. A choice
    that is no longer offered writes the default, the end the Design gives such
    a pick.
  - `undo` and `redo` are a row over `changed` and `reset all`; `A`, `B`,
    `drop` and `copy state` come with steps 7 and 9. README says what they do,
    though the step did not list it.
  - The steps' rules are tested on `Edits` alone (with 101 steps and redo), and
    drags, clicks, typing, the hold, a reset and a missing parameter on the
    app's own panel wiring.

## 7. feat(hive): compare two sets of values
- Status: done
- Changes: `edits.rs`, `app.rs`, `panel/settings.rs`, `panel/metrics.rs`; ARCHITECTURE.md.
- Tests: B starts as A; each keeps its values and its undo; the other's numbers and head are in the
  second column and `drop` gives back `max`, with every row in place; a press after `drop` copies
  again; numbers read within a second of the change are not kept, and those of a frozen panel are the
  live ones.
- Decisions:
  - `Sets` (`client/edits.rs`) holds the set in force (its `Edits`, the numbers
    it was last left with) and the other one as `Option<Parked>`, `None` being
    empty. `DebugPanel` owns it in place of its `Edits`, and the panel is given
    a `Compared` (the set in force, the other's numbers).
  - A set's states are every value by name, not changed ones too (`named`),
    read from all the structs as a reset's are. A change of set writes all of
    them with `Tuning::write`, not only what differs: writing what a value
    already has changes nothing. A value the other set does not name (a
    parameter new since a reload) keeps what it has.
  - `App::act` takes the time of the press, and `Readings::read_at` says when
    the numbers were read. "More than a second" is strict; `WINDOW` repeats
    the private one of `hive-diagnostics`.
  - A from the start has no time it came into force, so any reading of it is
    kept: no other set's frames can be in it.
  - An idle row keeps no number: its own is from before the window of
    `Metrics`, so it may be of the other set. It shows `-`, as does a metric
    that had none. The owner chose this; the plan did not say. From the review:
    a test in `edits.rs` covers it.
  - The other set's numbers are coloured as their row is (red over budget, grey
    idle, by the live numbers). They are not part of a frozen panel's picture.
  - `A` and `B` are selectable labels, the one in force selected and doing
    nothing when pressed; only `drop` is ever grey.

## 8. feat(platform): copy text to the clipboard
- Status: done
- Changes: `clipboard.rs`, `Cargo.toml` of the workspace and of the crate; ARCHITECTURE.md (crate
  map).
- Tests: none of the real clipboard, which is the user's and which a machine without a screen lacks:
  the step says how it was checked by hand, on desktop and in a page, secure and not.
- Decisions:
  - `Clipboard` is a `Default` struct that touches nothing until the first
    `copy`, so holding one costs a run without a copy, and a test, nothing.
    `arboard`'s object is made then and kept; a failure to make it is not, so
    the next copy tries again.
  - `poll` gives an answer once. A new `copy` forgets the answer of the one
    before: on the web each takes a new slot, so a late promise of an older
    copy goes nowhere.
  - The web calls `writeText` inside `copy`, not inside the task that awaits
    it, since a browser looks for the user's press at the call. A missing
    `navigator.clipboard` is an `undefined` value behind `web-sys`'s getter,
    so no `js-sys` is needed in the feature `window`. A refusal's message is
    the `DOMException`'s name and message.
  - A failure is returned, not logged: the caller logs it with the text
    (step 9).
  - Checked by hand, since the owner's clipboard held an image that could not
    be put back: in a Windows window station of the check's own, whose
    clipboard is apart (the owner's sequence number did not change), with a
    scratch program outside the repository. Native: two copies, each `Ok`
    once and read back equal, non-ASCII and a line break included. A page in
    Brave on `127.0.0.1`: `Ok` after a click, nothing before the promise; the
    text then in the station's Windows clipboard (windowed browser; headless
    keeps one of its own), with `\r\n` for the line break; with the
    permission denied, `NotAllowedError`; on a plain HTTP address that is not
    the machine's, the message of a page that is not secure, at once. Not
    checked: Firefox, Linux, macOS, and the owner's desktop session.

## 9. feat(hive): copy the state of the panel as text
- Status: done
- Changes: `state_text.rs`, `app.rs`, `client.rs` (`Config::start`), `panel/settings.rs`, the
  sandbox's launchers, README, CLAUDE.md; ARCHITECTURE.md.
- Tests: the text of a fixed state, whole, live, frozen, picked and with two sets; "Done when"'s
  round trip; the view read from a camera and given to the sandbox gives that camera, within the
  tolerance of step 3. The commit body has the numbers of "Done when" for `ui`.
- Decisions:
  - `ui`, the median of three runs of each taken in turns with 78b6406 (built in
    a worktree), RTX 3060, `--benchmark --panel` of a release build and
    `web-benchmark.mjs benchmark panel` of a release page (Chromium, headless).
    Over the frames that ran the panel (the report's mean times its frames, over
    the count in "longest, and in how many frames"): desktop 1.685 ms before and
    1.762 ms after (+4.6 %), web 2.115 and 2.250 ms (+6.4 %). Over all frames:
    desktop 0.0086 and 0.0090 ms (limit 0.10), web 0.206 and 0.219 ms (limit
    0.51).
  - `state_text.rs` is a function of plain data (`Report`); `App::state_text`
    fills it, and only `App::act` gives the text to the clipboard, so that the
    tests read the text without writing to the user's. No test carries out
    `Action::Copy`.
  - The values are read from all seven structs (`Tuning::read_structs`), as a
    set's are, so one the panel does not list (`jobs.web_workers` on desktop,
    `save.interval` without a save) is in the line. They go in the order of that
    read: the structs, `save` among them, then the parameters. The values are
    live even while the panel is frozen, since the settings never freeze; the
    tick and the metrics are those the panel shows.
  - The line of the other set leaves out a parameter the game no longer
    declares, which `--set` would refuse. A drawing the other set holds that its
    world has stopped offering stays in its line.
  - With a picked frame a metric's line has its one number (`-` for what the
    frame did not record, or for the GPU's), with no `max`, no `idle` and no
    column of the other set, and the heading is `metrics (ms; the picked frame,
    N before the last):`. The set's `values` line is still written. The plan
    said the same columns always; the owner chose this.
  - The camera's roll is left out of `view`, and a `-0` angle is written `0`.
  - The numbers' texts (`Numbers::first` and `max`, `millis`, `value_text`,
    `NO_NUMBER`) moved from `panel/metrics.rs` to `readings.rs`, so that the
    panel and the text write them alike.
  - What the button says is in `PanelState`, and `DebugPanel::run` ends it after
    2 s by the `now` it is given, as the panel reads no clock. The button is the
    last of its row, so its changing width moves nothing. The clipboard is
    polled at the start of each frame.
  - A refused copy logs a warning with the reason and the whole text.
  - `Config::start` reaches the app by `App::opened_as`. The sandbox's `window`
    takes the world to write it, so `--record`'s window has it too; a benchmark's
    is empty.
  - The view's round trip is tested in `hive`, which cannot link the game: the
    test rebuilds the camera from the numbers of `view` as `sandbox-game`'s
    `orientation` does, over yaws of both signs and pitches to 89 degrees. That
    the sandbox takes such numbers to that camera is step 3's test.
  - CLAUDE.md gained one sentence under "Screenshots": the copied `values` and
    `view` lines go behind `--set` and `--view`.
  - Not checked by hand: a press of the button with a real clipboard, since the
    owner's holds an image. Step 8 checked the clipboard itself; the press, the
    text and the label are tested apart.
