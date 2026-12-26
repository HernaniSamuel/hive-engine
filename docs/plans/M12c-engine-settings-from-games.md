# Plan: M12c Engine settings from games

Status: Approved
ADRs: 0038; builds on 0004, 0029, 0032, 0033, 0036
Implementer model: sonnet
Base: 25b7082
Goal: A game reads and sets the engine's values (sound, echo, the save interval) while it
runs; what is the player's alone stays out.

You see (and hear):
`cargo run -p sandbox -- --world rooms`: a new world of two closed rooms of the same size,
one of brick and one of dirt, joined by a corridor. You start walking in the brick one,
where steps ring long and loud; in the dirt one they are dull. With the panel open, the
sliders `echo level`, `echo shortest (s)` and `echo per metre (s)` move by themselves on
the way. Drag one: it stays where you put it, marked `*`, until the group's `reset
sliders`. The same rule works in the terrain, in the browser too: a chamber dug in the
stone rings, and lined with dirt it is dull; in the open there is no echo, and the sliders
rest on what the ground is. Three sliders are new in `audio`: `game volume`, `muffled
level` and `muffled cutoff (Hz)`. Agents check the new scene `rooms` (the brick room from
inside, with the panel and its sliders away from the defaults), `sound` and `saving` (the
new sliders, nothing cut off at the bottom), and that `terrain` and `editing`, with and
without `--hosted`, look as before.

Done when:
- In the middle of the brick room and of the dirt room of `rooms`, the sandbox asks
  within 1 s for an echo level of 1.6 and of 0.4 (± 0.01), and taking the player from one
  to the other moves it all the way in 0.5 s, never by more than 0.1 in a tick at 30 Hz.
- The sandbox's module asks for the same settings on every tick in Node as on wasmtime,
  bit for bit, over the 300-tick script.
- `cargo test -p sandbox -- --ignored --nocapture node_times` still passes its limits
  (median `Runner::step` of at most 0.1 ms), and the commit of step 6 gives its median
  before and after.
- `wire::ABI` is still 1.
- Manual, on desktop: what "You see" says, with steps, the beacon (T) and the microphone.
  In a browser: the same in a chamber dug in the terrain. In both: saving a
  change of the numbers in `echo.rs` changes the echo of the open game.

Out of scope:
- Several modules: "Mods and entities". ADR 0038 fixes who wins; one module runs today.
- A settings menu for players, and keeping what the player chose between runs: "Mods and
  entities" (game UI, the mod manager). Today no setting of the panel is saved.
- The farthest distance a sound is heard (48 m): the owner left it out.
- `rooms` in the browser, whose page opens only the terrain, as with `shapes`.
- Settings of graphics: the milestones of phase 3 that add the values.
- Switches and choices as settings (ADR 0038). `reverb` and `occlusion` stay on the panel,
  as tools to compare: an echo level of 0, or a muffled level of 1 with the cutoff at its
  highest, is the same for a game.

Defaults taken without asking:
- The ranges and defaults of the table below; the three new ones keep today's sound.
- `*` means that the player holds the value, also while the game's happens to be the same.
  Only sliders a game may set are ever marked. The button is renamed from `reset to
  default`, since it gives back the game's value.
- Any edit holds, one that egui makes by itself included: leaving a number box without
  typing writes the rounded number it showed. It is marked, and the reset undoes it.
- `muffled cutoff (Hz)` is a logarithmic slider: on a linear one the range that matters,
  under 2 000 Hz, would be a tenth of the track.
- The echo by material: six rays of 32 m along the axes from the camera; stone and brick
  count 1, dirt and grass 0, a block the game does not know 0.5. The numbers are to be
  tuned by ear by the owner.

## Design

**`hive-api`** (boundary), new `setting.rs`:

```rust
pub enum Setting { EchoLevel, EchoShortest, EchoPerMetre, MuffledLevel, MuffledCutoff,
                   GameVolume, SaveInterval }
impl Setting {
    pub const ALL: [Self; 7];                    // in the order of the numbers on the wire
    pub const fn name(self) -> &'static str;     // "echo_level", for messages
    pub const fn range(self) -> RangeInclusive<f32>;
    pub const fn default_value(self) -> f32;
}
pub enum SettingError { NotFinite(Setting) }
impl World {
    pub fn setting(&self, setting: Setting) -> f32;
    pub fn set_setting(&mut self, setting: Setting, value: f32) -> Result<(), SettingError>;
    pub fn set_settings(&mut self, values: &[(Setting, f32)]) -> Result<(), SettingError>;
}
```

| `Setting` | Slider (group, label) | Range | Default |
|---|---|---|---|
| `EchoLevel` | `audio`, `echo level` | 0 to 2 | 1 |
| `EchoShortest` | `audio`, `echo shortest (s)` | 0.1 to 3 | 0.8 |
| `EchoPerMetre` | `audio`, `echo per metre (s)` | 0 to 1 | 0.3 |
| `MuffledLevel` | `audio`, `muffled level` | 0 to 1 | 0.4 |
| `MuffledCutoff` | `audio`, `muffled cutoff (Hz)` | 100 to 20 000 | 800 |
| `GameVolume` | `audio`, `game volume` | 0 to 1 | 1 |
| `SaveInterval` | `save`, `interval (s)` | 1 to 60 | 5 |

`Host` gains `setting` and `set_settings` (`World::set_setting` is a batch of one), and
`Op` the imports `hive.setting` and `hive.set_settings`, with largest replies of 4 and 3
bytes. A batch is applied in order, a later entry for a setting winning, and is checked
whole first: with one value that is not finite nothing is set, and the error names the
first such setting. A `Setting` crosses as one byte, its position in `ALL`; as with
`Button`, a new one goes at the end and a macro makes a forgotten one not compile. Like
every operation, both are a fault outside `hive_tick`.

**`hive`** (layer 4), headless part. `WorldState` holds the values asked for, one `f32` a
setting (`settings.rs`), clamped as they are set. `Simulation::step` puts back the
defaults beside `clear_moves`, before the game's tick. So: a frame without ticks, a paused
game, a sleeping window and a reload keep what the last tick left (after a fault, what the
failed tick had set) until a tick runs; before the first tick there are the defaults.
Nothing is saved. `WorldState::setting(Setting) -> f32` is public, for tests and for
whoever drives a `Runner`.

**`hive-audio`** (layer 2). `AudioSettings` gains `game_volume`, `muffled_level` and
`muffled_cutoff`, sliders after `volume` (the first) and `occlusion` (the others), clamped
and guarded against what is not finite as the echo's are. The master volume, in `play` and
in `update`, is the player's `volume` times `game_volume`; it covers the echo and the
voice's echo. The constants `OCCLUDED_GAIN` and `OCCLUDED_CUTOFF` become the defaults of
the other two. The mixer already ramps all of these, so a step of a tick does not click.
The crate knows nothing of games or of `Setting`.

**`hive-diagnostics`** (layer 0). `SettingsVisitor::slider` takes `(&Slider, &mut f32)`,
where `Slider { label, range, default, logarithmic, held }` replaces its three arguments;
`Slider::new(label, range, default)` leaves the last two false. `Settings` gains a provided
method, `reset(&mut self)`, which writes the default of each slider; the visitor that does
it moves here from the panel. `default` becomes "what a reset gives", which for a value a
game asks for is the game's, and `held` says that the player holds the value.

**`hive`**, client part, new `client/tuning.rs`, which lays the game's values and the
player's over any crate's settings struct:

- `place(Setting) -> (group, label)`, the table above, the one line a new setting needs
  here.
- `Tuning` holds the values the game asks for, copied from the world after the ticks of
  each frame, and for each setting the value the player holds, if any (`Cell`s, since
  several groups are lent at once).
- `Tuning::over(&mut dyn Settings)` gives a `Layered`, itself a `Settings`. As it is
  visited, each slider with a place is shown with the held value and `held`, or else the
  game's, and with the game's as its default; if the visitor changed it, the new value is
  held (one that is not finite holds nothing); then the value goes into the struct. Other
  fields pass as they are. `reset` lets go of the group's held values and resets the rest.
- `Tuning::settle(&mut [&mut dyn Settings])` visits every group with a visitor that
  changes nothing: how the values reach the structs with the panel hidden, in a benchmark
  and in a screenshot. It is given all the groups the panel shows, `save` included, so that
  a setting placed later in any of them needs no wiring.

In `App::redraw` the order is: `listen`, the ticks, copy the game's values and settle all
groups, the save, `present`, the sound, the panel over the `Layered` groups. A slider the
player moves is heard in the next frame, as today. The copy of `render_settings` that tells
whether to call `apply_settings` is taken before settling, not before the panel.
`screenshot` settles before its `audio.frame` too. `SavePanel::settings` becomes `&mut dyn
Settings`. Held values last until the reset or the end of the program, over a reload of the
game too.

**`examples/sandbox-game`** (layer 5), new `echo.rs`, apart from the rest so that it can
become a mod. Last in `tick`, after the edits and the beacon, it casts the six rays, reads
the block of each hit and takes the mean hardness, `h`, of those that hit; with none, 0.5.
A state starts at 0.5 and moves towards `h` by at most `2 · dt`, all the way in 0.5 s. One
`set_settings` asks for a level of 0.4 + 1.2 h, a shortest of 0.3 + h and a per metre of
0.1 + 0.4 h: at 0.5, the engine's defaults. It runs in every mode, flights included, 13
calls a tick at most. The state is not saved: after a restore or a reload it is right again
in half a second. How closed the place is stays the engine's part: in the open there is no
echo whatever the game asks.

The world `rooms` (`WorldKind::Rooms`, new `rooms.rs`) is written in one batch on the first
tick, as the shapes are. A solid box, `x` 0..25, `y` 0..7, `z` 0..11, brick where `x` < 13
and dirt beyond, from which are taken the brick room, `x` 1..10, `y` 1..6, `z` 1..10, the
dirt room, the same from `x` 15, and the corridor, `x` 10..15, `y` 1..4, `z` 1..3: in the
corner, so that no ray from the middle of a room goes through it. `Opening::Window` starts
walking at (5.5, 1, 5.5), looking along +X; the others start flying at that body's eyes. It
has no flight, as the shapes have none. Its saves are named `rooms`, and in the game's
bytes the world is 2, followed as in the shapes by whether it was written; their version
stays 1. The scene `rooms` has the size of `sound`, borders off, the panel, and runs for 1 s
of ticks. The other worlds do not change.

Native and web are the same everywhere. ARCHITECTURE.md: contracts 4 and 6, "Simulation
and presentation", the panel, "Saves" (the interval) and "Where to start reading".

The owner approves with this plan the lines of CLAUDE.md that name the scenes: `rooms`, and
the size of `sound` if it grows.

Larger scales, dimensions, moving structures: no coordinate is fixed; requests act on the
world of the tick. Two mods at once: ADR 0038. Values left as constants, and why: the 48 m
(above); how closed a place must be to echo, which only shapes the engine's estimate.

Dependencies: none.

## 1. refactor(diagnostics): describe a slider in a struct
- Status: done
- Changes: `hive-diagnostics` (`Slider` without `held`, `Settings::reset`), its visitors in
  `hive-audio`, `hive-render` and `hive`, the panel (the scale, the button's name),
  ARCHITECTURE.md's contract 4.
- Tests: the existing ones; `reset` writes the sliders' defaults and nothing else; in egui,
  the middle of a logarithmic slider from 100 to 10 000 is about 1 000.
- Decisions:
  - `Slider` has public fields and is not `non_exhaustive`: the struct update from `Slider::new`,
    the way to a logarithmic one, needs that outside the crate. It is `Clone`, not `Copy`, as
    its range is not.
  - `reset` is a provided method that runs a private visitor in `hive-diagnostics`, so a struct
    that clamps or converts in `visit` treats a reset as any other write.
  - The structs build their `Slider` in `visit`, from the constants they had: no new ones.
  - The button is named `reset sliders`, as "You see" calls it; README.md, which named the old
    button, follows.
  - The egui test clicks half of `slider_width` from the group's left edge (the handle's margin
    is the same at both ends, so that is the middle of the track) and takes 900 to 1 100, for
    the pixels the click may be off by; a linear slider gives about 5 050.

## 2. feat(audio): make muffling and a second volume settings
- Status: done
- Changes: `hive-audio` (`settings.rs`, `voices.rs`, docs); in `examples/sandbox` the
  height of the scenes `sound` and `saving` if the panel no longer fits, with CLAUDE.md.
- Tests: the group lists the three with their ranges; wild values are clamped; at the
  defaults the targets of a muffled sound are what they were, and they follow the two
  settings; the master volume is the product, in `play` before the first `update` too, and
  never above the player's.
- Decisions:
  - The guard is a free function `within` in `settings.rs`, which the echo's closure became, and
    the values as used come from `AudioSettings::master_volume` and `AudioSettings::muffling` (a
    `Muffling { level, cutoff }`), beside `echo`, so that the voices never read the raw fields.
  - `targets` takes `Option<Muffling>` in place of its `bool`: one argument says both whether a
    sound is muffled and how.
  - The ranges are inclusive at both ends, so a level of 0 makes a muffled sound's direct part
    silent; its echo stays, as the send to the reverb does not change with muffling.
  - The defaults and ranges are constants in `settings.rs`, those of the plan's table; 0.4 and
    800 Hz are M10a's `OCCLUDED_GAIN` and `OCCLUDED_CUTOFF`.
  - README.md, which lists the sliders of the `audio` group, names the three new ones.
  - The scenes `sound` and `saving` keep their height of 1280×1600: both were rendered and the
    whole panel fits (`saving`, the longer, ends some 18 px above the edge), so `desktop.rs`
    and CLAUDE.md are unchanged.
  - ARCHITECTURE.md is unchanged: it does not list the fields of `AudioSettings`, and neither
    the crate's status nor its contract changes.

## 3. feat(api): let a game ask for the engine's settings
- Status: done
- Changes: `hive-api` (`setting.rs`, `world.rs`, `dispatch.rs`, `remote.rs`, `guest.rs`,
  `wire.rs`, the fixture's option `echo`, docs), `hive` (`settings.rs`, `world.rs`,
  `simulation.rs`, re-exports, docs), ARCHITECTURE.md's contract 6 and "Simulation and
  presentation" (what is asked for, which nothing applies yet).
- Tests: every `Setting` through the wire, and a byte that is none; the largest replies;
  linked and through the bytes alike (`remote/tests.rs`): a read before and after a write,
  a batch with a repeated setting, one refused whole. In `hive`, linked and hosted: a value
  lasts one tick, is clamped and is kept by a frame without ticks. Hosted: a reload keeps it
  until the next tick; a fault keeps what the failed tick had set; the import called in
  `present` is a fault (a linked `present` has no `World`).
- Decisions:
  - `Setting::ALL` and a `match` with no other arm come from one list, a macro in `setting.rs`
    beside the enum rather than in `wire.rs` as the buttons' table: `ALL` is public and is the
    table itself. It crosses as `*self as u8`, so a test checks that each is at its number.
  - The ranges and defaults are written as numbers in `hive-api`, which depends on no crate that
    has them (`hive-audio`, the save panel); step 4's test compares them with the real sliders.
  - `SettingError` is written as a tag (0 for `NotFinite`) and the setting, as the other errors
    that carry a value are, which gives the plan's 3 bytes.
  - `hive` keeps them in `SettingRequests` (`settings.rs`), named like `SoundRequests` and not
    `Settings`, which is `hive-diagnostics`' trait. It is an array indexed by the setting.
  - A value out of range is clamped with `f32::clamp`, after the whole batch was checked.
  - `World::setting`'s docs say the player's choice is never shown, and do not yet say that the
    player's hand wins over a request: nothing does that before step 4.
  - The fixture's option `echo` is a number, asked for as the echo level on the ticks of an even
    number, so that the next one shows the default; what `World::setting` then reads is asked as
    the shortest echo, which takes the read through a built module too.
  - The test of requests that are not the arguments of their operation sends 0x7F where it sent
    7, which would be a setting once there are eight.
  - The text module of `module_game/tests.rs` gained the body of `hive_present`, for the import
    called there.

## 4. feat(hive): follow the settings a game asks for
- Status: done
- Changes: `hive-diagnostics` (`Slider::held`), `hive` (`client/tuning.rs`, `app.rs`,
  `panel.rs`, `saving.rs`, `screenshot.rs`, docs), ARCHITECTURE.md's contract 4, the panel
  and "Saves".
- Tests: every `Setting` has one slider at its place in the real structs, with the same
  range and default as in `hive-api`; no player's value (microphone, gain, volume, vsync)
  has a place. `Layered` with a scripted visitor: follows the game; holds an edit, and says
  so, while the game's value moves, also when both meet; lets go at the reset, then too;
  passes other fields on; survives a value that is not finite. On the panel, in egui: the
  mark, and the reset. The interval a game asks for is the one `Saving` uses. With the
  panel hidden, settling gives every struct the game's values.
- Decisions:
  - `Tuning` keeps both arrays by the setting's place in `Setting::ALL`; a slider finds its
    setting by looking for its (group, label) in `place`, seven comparisons at most a slider.
  - A held value is clamped to the slider's range as it is taken, so that the number shown is the
    one the struct takes.
  - A value that is not finite leaves what was held as it was (nothing, or the earlier value), and
    the struct gets the value in force, not the bad one.
  - `Layered::reset` lets go of the held values of the settings placed in its group, runs the
    struct's own `reset` and visits once more, so that the struct ends with the game's values: the
    reset's visitor is private to `hive-diagnostics`, and writing it through `Layered` would hold.
  - The mark is ` *` after the slider's label.
  - `SavePanel` has a second lifetime for the settings (`SavePanel<'a, 's>`, `Shown` with it): a
    `&mut dyn` does not shorten, so one lifetime would tie the group to the save's status line.
    It implements `Debug` by hand, printing the group's name, as `Settings` has none.
  - `App::settle` returns the renderer's settings from before, the copy that tells whether to
    apply them. It settles the save's settings in a second call, as there may be no save.
  - `screenshot` settles every group, `save` too, before each `audio.frame`; its `Tuning` follows
    the world once, after the ticks. `run_panel` and `read_image` were taken out of it for
    clippy's limit of lines.
  - `Tuning::ask`, only in tests, stands for a world where a test needs the game's value to move.
    That a game's interval reaches `Saving` is tested in `saving.rs`, with a game that asks, a
    runner and `settle`; the order of the calls in `App::redraw` has no test, as it needs a window.
  - `World::set_setting`'s docs (`hive-api`) now say that the player's held value wins, which
    step 3 left for this step.
  - README.md is unchanged: the sandbox asks for nothing until step 6, so nothing there moves or
    is marked yet.

## 5. feat(sandbox): add a world of two rooms
- Status: done
- Changes: `sandbox-game` (`rooms.rs`, `lib.rs`, `saving.rs`), `examples/sandbox`
  (`desktop.rs`: `--world`, the scene, the save's name; the docs of `main.rs`, which name
  the worlds, as those of `lib.rs` do), CLAUDE.md's scenes, ARCHITECTURE.md's "Where to
  start reading", README.md where it lists the worlds.
- Tests: both rooms are closed but for the corridor and of one material each; the player
  walks from one middle to the other through it; a save of `rooms` opens again and not as
  another world; saves of the other worlds have the bytes they had.
- Decisions:
  - `rooms.rs` has the blocks and `FEET`, where the body starts, as `shapes.rs` has the shapes'
    blocks; only the solid ones are listed, the rest of the world being air already.
  - `Scenery::Rooms { filled }` is a variant of its own, and the fill of both written worlds moved
    from `Game::tick` into `Sandbox::fill`.
  - The window's start is `Sandbox::standing`: walking with the body at `FEET` from the start, not
    landing, as the floor is written by the first tick before the body moves.
  - The rooms' `sandbox:speed` defaults to the shapes' 10 m/s, which the plan does not say.
  - The other openings are not special-cased for the rooms: `editing`, `mountains` and
    `collision` do in them what they do in any world, and no command line reaches them.
  - "Saves of the other worlds have the bytes they had" is tested against bytes written by hand
    from `saving.rs`'s table, for a game not yet initialized, with numbers of exact `f32` bytes.
  - The test of the walls floods the air from the start, so it finds a hole anywhere, then reads
    every block beside each room's air.
  - The scene's 1 s is `ROOMS_TICKS = SCREENSHOT_HZ`; it takes the opening `view`, flying at the
    body's eyes. Its sliders stay at the defaults until step 6, when the game asks for others.
  - The scene's picture has no cube of the chosen block: at 1280x1600 the cube, one half-height
    right of the middle, is just outside a level view (`sound` looks down at an angle and shows a
    corner). It shows the outline of the brick ahead, 4.5 m away. CLAUDE.md and `main.rs`, which
    said every scene has the cube, say so.

## 6. feat(sandbox): make the echo follow the material around
- Status: done
- Changes: `sandbox-game` (`echo.rs`, `lib.rs`, docs), the settings of each tick in
  `tests/script` and its transcript, ARCHITECTURE.md's "Where to start reading".
- Tests: the first two "Done when"; no block around gives the engine's defaults; a magenta
  block counts 0.5; the settings are asked for while walking, flying and playing a flight.
  By hand: `node_times` before and after; the scenes of "You see".
- Decisions:
  - `echo.rs` holds `Echo`, whose only state is the hardness in force; it is given the blocks,
    the camera's position and the tick's seconds, so that it shares nothing else with the game.
    The position is where the tick ends, also in a flight and in the steps of the scene `editing`.
  - A ray that starts inside a block, flying through a wall, hits that block and counts it: what
    `World::raycast` does, with no special case.
  - The three numbers asked for are written as (at hardness 0, what hardness 1 adds), and one
    constant, `NEUTRAL`, is the plan's 0.5 for no hit, an unknown block and a new game.
  - A magenta block is tested on the function that weighs a block, with the id after the game's
    four: a test game cannot write a block it did not declare without a save made by another.
  - The way between the rooms is tested flying through the walls, at 35 m/s with E for 3 ticks,
    which is exactly the 14 m between the middles; walking takes seconds and hides the 0.5 s.
    "All the way" is 15 ticks from the first tick whose level differs, both ways.
  - The flight is tested in the terrain, F after walking on grass: a tick that asked nothing
    would jump to the default, more than 0.1 away.
  - That the mean is of the rays that hit alone is tested over the brick room's roof, where only
    the ray down hits (from the review).
  - `Played::settings` has all seven settings after each tick, so that one asked by mistake
    differs too. The hosted and the linked game are compared exactly; the Node test also asserts
    that the echo level took at least 5 values, so that the script compares something.
  - README.md says that the echo follows the material and that its sliders move by themselves,
    which steps 4 and 5 left for this step.
  - `node_times`, median `Runner::step` of five runs each (Windows): 0.0115 ms before (0.0114 to
    0.0116) and 0.0235 ms after (0.0222 to 0.0241), under the limit of 0.1 ms.
  - The scenes: `rooms` shows 1.60, 1.30 and 0.50 on the echo's sliders; `sound` and `saving`
    stay at the defaults, their view being outside the chunk; `terrain` and `editing`, linked
    and hosted, are the same bytes as before the step.
