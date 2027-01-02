# HIVE — Highly Impressive Voxel Engine

A Rust voxel engine for native and web games, aiming at shaderpack-level
graphics as built-in features, with every subsystem optimizable on its own.

Early development: a sandbox to walk and fly over generated, textured terrain
and to break and place its blocks, with positional sound and the echo of your
own voice, on desktop and in the browser. See
[docs/ROADMAP.md](docs/ROADMAP.md).

## Prerequisites

`cargo test` and the quality gate need a GPU or a software adapter (WARP on
Windows, lavapipe on Linux); without one the tests fail by design.

`cargo test` and the quality gate also need [Node](https://nodejs.org) 18 or
later on `PATH`: tests run what hosts game modules in a browser, the
`worldgen-wasm` gate runs the noise and then the world generator compiled to
WebAssembly and compares their values and chunks with native's, and `mesh-wasm`
runs the meshers there on a chunk sent as bytes, as a Web Worker gets it.

On Linux, building needs the ALSA headers and `pkg-config`, for the sound
output (`sudo apt install libasound2-dev pkg-config` on Debian and Ubuntu).

## Running the sandbox

The sandbox is the test game (`examples/sandbox-game`, which
`examples/sandbox` launches). It opens on hills of grass, dirt and stone that
never end, generated from a seed around the camera, under a blue sky with
clouds that drift and a black hole with a bright ring, which bends the sky and
the clouds around it; the light on the blocks comes from it. Unfold the panel's
group `sky` to change it: `body hole` and `body bend` at 0 make the hole a sun,
`body heading` and `body elevation` move it, and `amount` at 0 leaves a flat
background whose hue turns once every 10 seconds. The debug panel has sliders for the terrain's seed,
amplitude, wavelength, octaves and roughness, which regenerate it from the
camera outwards, and for the view distance (4 to 16 chunks of 32 m).
`--world shapes` opens one chunk of test shapes instead (a checkerboard
floor, a staircase and a sphere, textured: stone, dirt, brick and grass).
`--world biomes` opens plains, desert, mountains with snow above 170, tundra and
forest, placed by climate and blended where two meet, with a sea and beaches of
sand where the land meets it, which you fly, walk, edit and save as the terrain.
You start on the ground behind a beach, facing the sea (screenshots and the
recorded flight have views of their own). The forests have oaks and some pines;
a few oaks stand in the plains, pines in the tundra and on the mountains below
the snow, and cacti in the desert and on its beaches, and `sandbox:trees` thins
or thickens them all (0 to 2, none at 0). The water is solid and opaque, so you
walk on it. Its sliders are the seed, the size of the climate's zones
(`sandbox:biome_size`, 256 to 8192 blocks), the width of the blend
(`sandbox:biome_blend`), how much of the world is sea (`sandbox:sea`, 0 to 0.95;
at 0 there is none, and the world is the one from before the sea, with what you
built in it), the height of the water (`sandbox:sea_level`, 0 to 128), how large
the seas and continents are (`sandbox:sea_size`, 512 to 8192 blocks) and the view
distance. Low land away from the sea is a lake. Islands float over the land and
the sea, with the ground of the biome below on top: grass over the plains, white
frost over the tundra. The game's own code makes them, and `sandbox:islands` (0
to 1) makes them larger and more; at 0 there are none, and the world is the one
from before them, with what you built in it. Villages of a few huts stand on
clearings of dirt, and dirt roads go from one to the next, round the water and
the steep slopes. They are the game's own too, and `sandbox:villages` (0 to 1)
makes them fewer; at 0 there are none, and the world is the one from before
them. A world saved before the villages opens with them, and so as another
terrain: with the slider at 0 what you built is back.
`--world rooms` opens two closed rooms of the same size, one of brick and one of
dirt, joined by a corridor: you start walking in the brick one. The
debug panel's `chunk borders` toggle shows or hides the chunks' edges, and
`textures` off shows each block type in a flat color. P pauses and resumes the
hue; I turns interpolation between ticks off and on. A left click captures the
mouse: move it to look, Escape to release it.

In the terrain you wait at the start view until the ground under it has loaded,
and are then put on it: W/A/S/D walk, Space jumps (held, it keeps jumping, which
climbs the hills; a step of one block needs a jump) and Left Shift runs. G
switches between walking and flying. Flying leaves your body behind, standing
where it was, and G again brings it to the camera. Flying, W/A/S/D go where you
look, Space and Left Shift go up and down and E is four times faster.
The shapes world starts flying and the rooms walking. The panel has sliders for the walking speed
(`sandbox:walk_speed`), the jump height (`sandbox:jump_height`) and the gravity
(`sandbox:gravity`), `sandbox:speed` being the flying speed, and its `physics`
group has `collision boxes`, which draws your body's box in yellow and the
blocks that stop it in red.

A crosshair marks the middle of the picture, and the block under it, up to 8 m
away, has a black outline. The left button breaks it and the right one places a
block against it; holding repeats 5 times a second. Keys 1 to 4 choose stone,
dirt, brick or grass, the middle button copies the targeted block, and a small
cube in the lower right shows the choice. B blows a crater with a burnt rim
around the block you look at, as far as the terrain is loaded, with a sound, and
N fills a ball of the chosen block there, unless it would reach you; the slider
`sandbox:blast` sets the radius of both, from 2 to 128 blocks. A large one goes
on into terrain that had not loaded yet. Edits are kept with the terrain
they were made on: moving a slider of the terrain shows the new hills without
them, and moving it back brings them again.

You hear your steps, quicker when you run and different on stone, dirt, brick
and grass, a louder one when you land from 2 m or more, and each block you break
or place, from where it is. Sounds behind blocks are dull, and inside a hill
they echo, long and loud among stone and brick and dull among dirt: the game
asks for it by the material around you, so the three sliders of the echo move by
themselves, and one you drag stays where you put it, with a dot. T makes the
targeted block tick once a second, until T again or the block is gone: walk around it, and put a wall between. The panel's `audio` group
has `volume`, `reverb` and `occlusion`; `game volume`, which only lowers
`volume`; `muffled level` and `muffled cutoff (Hz)`, what a sound behind blocks
keeps of its loudness and of its high tones; and three sliders for the echo:
`echo level`, `echo shortest (s)`, the decay time in the smallest closed space,
and `echo per metre (s)`, what each metre of the space adds to it.
In a browser, sound starts with the first click or key. The
sandbox's textures come from a pack by Kenney and its sounds from recordings by
several people, all CC0: [CREDITS.md](examples/sandbox-game/assets/CREDITS.md).

The game also has blocks of sand, sandstone, snow, frost, wood, leaves,
needles, cactus and water. No key chooses them: the middle button copies one you
target. Sand, snow, frost, wood, cactus and water sound and echo as dirt does, leaves
and needles as grass, sandstone as stone.

Wear headphones for the microphone: speakers feed the echo back into it, and in
a large closed place it may howl. `microphone`, in the same group, is off at
each start. Turn it on (a browser asks for permission) and speak in a closed
room: you hear the echo of your voice, never the voice itself, so in the open
there is nothing to hear. The game is told only how loud you are (the metric
`audio.voice`), and your voice is neither kept nor sent anywhere.
`microphone gain` (50% to 400%) is for a quiet or loud microphone. A voice as
loud as `sandbox:shout` (20% at the start) breaks the targeted block, once: stay
under half of that for a moment before the next shout. The setting turns itself
off if the microphone is refused or unplugged, and the microphone is released
while the window is minimized or the tab hidden.

The key left of `1` hides and shows the debug panel: the metrics at the left and
the settings, with the game's sliders, at the right. In each, the rows or groups
scroll when they are taller than the window. A click on a group's name folds it.
The field over the groups searches them: only the settings whose name or group
holds the text are left, whatever the case, and `clear` shows all again. Under
1000 points of width the two are tabs, `metrics` and `settings`, of one column.
A failed reload and the state of the game's module are at the top of the left
column.

A value you changed, or that the player holds against what the game asks for,
has a dot at its left, and its group's header says how many there are. A press
on the dot puts that value back (the tooltip says to what), the header's `reset`
the group's, and `reset all` every one. `changed` lists only the changed values
(a field stays while it is dragged or typed into);
with it, or with text in the search, the groups have no `reset`. A reset of the
microphone turns it off, and nothing turns it on but its own switch. `undo` and
`redo` walk through the last 100 changes, a drag or what was typed into one
field being one change and a reset being one too.

`A` and `B` keep two sets of values to compare. `B` is empty at first: a press
makes it a copy of what is in force, and each set then has its own values and
its own `undo`. While there is another set, the metrics show its numbers (mean
or last, from when it was left, if it was in force for more than a second) in
place of `max`. `drop` forgets the set that is not in force.

`copy state` puts what the panel shows on the clipboard as text: the build, what
was opened, the tick, the view, the changed values (`values`, and `values A` or
`values B` for the other set) and the metrics, frozen or of a picked frame if
the panel is. The `values` line goes behind `--set` and the `view` line behind
`--view`. The button says `copied`, or `in the log` when the clipboard refused,
where the text then is (a browser gives a clipboard only to a page served over
HTTPS or from `localhost`).

```
HIVE state
build: release, desktop, 1920x1080 at scale 1.25
start: --world terrain
tick: 5123 at 30 Hz
view: 12.5,40,-3,1.57,-0.3
values: render.chunk_borders=off,sandbox:amplitude=200
metrics (ms; mean or last, max):
frame 2.110 10.531
```

Each metric's row has a small graph of its last 240 frames; a click on the row
shows it large on top, with the mean of the last second, the frame's budget and
its three worst values. A press on a bar of the large graph, or on a worst
value, picks that frame: the metrics and the map freeze, the rows show what each
metric took in it, and a line says how long ago it was. `freeze` holds the
picture without picking a frame and `resume` returns to the live one. The GPU's
times (`gpu.*`) arrive some frames late, so a press on their bars picks nothing
and a picked frame shows `-` for them. In the terrain the panel
comes with a map of the chunks around the camera, left of the settings (folded
under 1200 points; its title folds and unfolds it), seen from above (at its
height) and under that from the side (from the south, up is up), colored by how far each chunk has
got: waiting, generating, loaded and not meshed, drawn, or nothing to draw.
In the world of biomes the chunks' map starts folded and under its title
`Biomes` shows the ground of some 4 km around the camera, far beyond what is
loaded: north up, each biome in its color, shaded by the slope, with a mark on
the camera's chunk, a circle at the view distance and the names. In a world
with a sea, what is under water has the color of the water, darker where it is
deeper, and the water's name follows the biomes'. `blocks per
sample` takes it from 1 km to 8 km across (8 to 64 blocks a sample). The
window scrolls when taller than the screen.

Chunks outside the camera's view are not drawn. The panel's `render` group has
the choice `frustum culling`: `on`; `off`, which draws every chunk, with the
same picture; and `frozen`, which keeps the view of the moment you choose it,
so that flying out of that view shows that nothing was drawn behind or beside
it. The metrics `render.chunks` and `render.chunks_culled` count the chunks
drawn and left out.

In a browser, chunks are generated and meshed in Web Workers. The panel's
`jobs` group, shown only there, has `web workers`, which moves that work back to
the page's thread and on again while you play. On every platform, the panel's
line `jobs.threads` says how many threads or workers take jobs.

The game saves itself, every 5 s (the `interval (s)` of the panel's `save`
group, 1 to 60), when the window is minimized or the tab hidden, and when it
closes; the line under the slider says when it last did, or in red why it could
not. Open it again and you stand where you were, looking the same way, with the
sliders as you left them and what you built. Each world has a save of its own,
and one window or tab at a time holds it. On desktop `--save <name>` opens or
creates another and `--no-save` plays without one.

Desktop:

```sh
cargo run -p sandbox
cargo run -p sandbox -- --world shapes  # the chunk of test shapes
cargo run -p sandbox -- --world rooms   # two rooms, of brick and of dirt
cargo run -p sandbox -- --world biomes  # five biomes with their trees
cargo run -p sandbox -- --tick-rate 2   # 2 ticks/s: the steps show
cargo run -p sandbox -- --save castle   # another world, saved as terrain-castle
cargo run -p sandbox -- --no-save       # a new world, never saved
```

`--set` gives values to start with, as `name=value` joined by commas with no
spaces. A game's slider goes by its own name, a setting of the engine by
`<group>.<label>`, the label as the panel draws it, in lowercase, without a unit
in parentheses, with `_` for each space. A toggle is `on` or `off`, a choice the
name of its option. The microphone cannot be set, and a wrong name or value ends
the program with a message that names it.

```sh
cargo run -p sandbox -- --no-save --set sandbox:gravity=20,render.textures=off,audio.echo_level=2
```

The sky's values are the panel's `sky` group: `sky.amount` (0 is no sky, 1
only the sky), `sky.horizon_red`, `_green` and `_blue`, the same for
`sky.zenith_`, `sky.cloud_cover`, `sky.cloud_height`, `sky.cloud_size`,
`sky.cloud_brightness`, `sky.wind_x`, `sky.wind_z`, `sky.body_heading`,
`sky.body_elevation`, `sky.body_size`, `sky.body_red`, `_green`, `_blue`,
`sky.body_hole` (0 a sun, 1 a black hole) and `sky.body_bend`. Colors are
0 to 1, angles degrees. A game may ask for them too, as the sandbox does in
its window; `--screenshot` (but for the scene `sky`), `--benchmark` and
`--record` have no sky unless `--set` gives one.

```sh
cargo run -p sandbox -- --no-save --set sky.amount=1,sky.cloud_cover=0.7,sky.body_hole=1,sky.body_bend=2
```

On a window with a save the values act as a hand on the sliders: the game's
sliders are saved with them. `--no-save` keeps the save as it was.
`--screenshot` and `--benchmark` take `--set` too: a screenshot with it is
written to `<scene>-changed.png` (`<scene>-hosted-changed.png` with `--hosted`),
and a report's first line ends in `, set <values>`.

`--view <x,y,z,yaw,pitch>` puts the camera there to start with, flying: its
position in blocks, then its heading (positive turns left) and its elevation
(positive looks up) in radians. It goes over what a save restored, and a body
stays where it was. A view that is not five finite numbers, that is more than a
million blocks from the origin in a coordinate, or whose pitch is beyond a
quarter turn ends the program with a message; a pitch beyond 89 degrees is
brought to it. The window and `--screenshot` take it, though not the scene
`editing`, whose script moves the camera; `--benchmark` and `--record` do not.

```sh
cargo run -p sandbox -- --no-save --view 12.5,80,-3,1.57,-0.3
```

On desktop the game's own code runs as a WebAssembly module, which `cargo run`
builds before it opens the window. Save a file of `examples/sandbox-game/`
(`src/`, `assets/` or `Cargo.toml`) while the game is open, and in a few seconds
the open game has it, with the world, where you stand and the sliders as they
were: try the speed `FAST_FACTOR` in `src/lib.rs` (E while flying), the
texture a block declares, or, with `--world biomes`, a number of the islands in
`src/islands.rs` or of the villages in `src/villages.rs`: they change, and what
you built stays. The panel's `game`
group says what happened. Code that does not compile leaves the old game
running, with the compiler's error in red (all of it in the terminal); code that
panics pauses the game, and nothing is saved until a fixed one arrives. The
terminal tells how long each took. The first build needs the `wasm32-unknown-unknown` target, which
`rust-toolchain.toml` installs.

A save is a directory: `%APPDATA%\HIVE\saves\sandbox\<name>` on Windows,
`~/.local/share/hive/saves/sandbox/<name>` on Linux (or under `$XDG_DATA_HOME`)
and `~/Library/Application Support/HIVE/saves/sandbox/<name>` on macOS. In a
browser it is kept in the site's storage, which the browser may delete by its
own rules.

In the terrain and in the world of biomes, on desktop and in the browser, F plays a recorded flight, a
minute long and repeating, and stops it, leaving the camera where it is, and
you flying. While
it plays, the movement keys and the mouse do nothing, and there is no editing,
outline, crosshair or cube. These are desktop
only, each alone on the command line but for `--set`, which `--record` refuses
(it and `--benchmark` refuse `--view`), and for the `--world` that `--benchmark`
takes:

```sh
cargo run --release -p sandbox -- --benchmark             # fly it, print the frame times
cargo run --release -p sandbox -- --benchmark --world biomes  # over the biomes
cargo run --release -p sandbox -- --benchmark vertical    # the same, down underground and up
cargo run --release -p sandbox -- --benchmark blasts      # the recorded one, blowing holes
cargo run --release -p sandbox -- --benchmark --no-culling  # also drawing what is out of view
cargo run --release -p sandbox -- --benchmark --mesher culling  # without merging faces
cargo run --release -p sandbox -- --benchmark --panel     # with the debug panel shown
cargo run -p sandbox -- --record my.flight                # R records a flight of your own
```

`--benchmark` takes `--world terrain`, its default, or `--world biomes`, in any
place, with each of its flights; the report's first line then says
`, world biomes`.

`--benchmark` needs a screen of at least 1920×1080 and closes by itself after
about a minute; do not touch its window. Its report has the frame times, the
frames' work (`frame.work`: a frame's time without the wait for the next one),
the page's time (that work plus `jobs.messages`, what receiving the web workers'
answers cost between frames; the same as the work on native), how long the
world took to load (`loaded`, from the first frame drawn until no job was in
flight, no chunk waited to be unloaded and no change waited to be looked
at), the average per frame of every metric (what each part took, and counts such as
`render.triangles`), the longest each timing got and in how many frames it was
recorded, and the slowest frames. With `blasts`, every 2 s of the flight, the
first 2 s after it starts moving, the game orders a ball of air of radius 100
whose middle is 64 blocks ahead of the camera on the level, at y = 64.
`--no-culling`, also after `vertical` or `blasts`, draws every chunk, to compare
against; the report's first line then says `, culling off`. `--mesher culling`,
after it, meshes each block face on its own instead of merging those that look
the same, and the first line then says `, mesher culling`. `--panel`, last of
all, shows the debug panel, as it opens, to measure what it costs, and the first
line then ends in `, panel on`. The keyboard and the mouse reach neither the game
nor the panel. With `--record`, R starts and stops
recording (the background is red meanwhile, and it stops by itself at 90 s),
and the file is written when the window closes. To make it the flight that F
and `--benchmark` fly, copy it over
`examples/sandbox-game/assets/flights/default.flight` and rebuild.

The web build opens the terrain, or with `?world=biomes` the biomes, each over
the save of its name; `world` takes `terrain` and `biomes`, with `benchmark` or
without, and the page shows an error for any other.

In a browser, the address `?benchmark` flies the first 10 s of the recorded
flight and shows the report in the page, the same one as `--benchmark`'s. With
it, `&blasts` blows the holes of `--benchmark blasts`, `&heavy` takes the view
distance and the octaves to their maxima (16 and 8), `&panel` shows the debug
panel, and `&ticks=1800` flies the whole flight, in over a minute. The canvas is
1920×1080 whatever the page's size, and the run uses no save.

`?set=<values>` is desktop's `--set`, with `benchmark` or without, such as
`?set=sandbox:gravity=20,audio.volume=25%`. The address is read as written,
nothing percent-decoded: type the values as they are (a browser leaves their
`%`, `:`, `,` and `=` alone). Without `benchmark` the page plays over its save,
so the game's sliders set this way are saved.

`?view=<x,y,z,yaw,pitch>` is desktop's `--view`, without `benchmark` only.

`scripts/web-benchmark.mjs` does that without a window, to compare numbers: it
serves the page that `trunk build` made, opens it in an installed Chromium
browser (Brave, Chrome or Edge, or the program that `BROWSER` names) with a
profile of its own, at 1920×1080 and a scale of 1, and prints the report. It
needs a GPU and Node 22. It tells the page the machine's own number of
processors, which Brave otherwise makes up for each profile: a player's Brave
may therefore start fewer workers, which `jobs.threads` shows. From the
repository root, with Trunk installed (the paragraph on the web build, below,
says how):

```sh
trunk -C examples/sandbox build --release
node scripts/web-benchmark.mjs benchmark              # as is
node scripts/web-benchmark.mjs benchmark blasts       # blowing holes
node scripts/web-benchmark.mjs benchmark world=biomes # over the biomes
node scripts/web-benchmark.mjs benchmark panel        # with the debug panel shown
node scripts/web-benchmark.mjs benchmark set=render.textures=off  # with values set
node scripts/web-benchmark.mjs --picture page.png view=12.5,80,-3,1.57,-0.3  # from there
node scripts/web-benchmark.mjs benchmark --slowed 4   # the page's thread 4 times slower
node scripts/web-benchmark.mjs benchmark heavy        # view distance 16, 8 octaves
node scripts/web-benchmark.mjs benchmark heavy --slowed 4
node scripts/web-benchmark.mjs --picture page.png     # the page after 10 s, without the flight
```

The words after the script are those of the address (`benchmark`, `blasts`, `heavy`,
`panel`, `ticks=<n>`, `workers=0`, which keeps every job on the page's thread,
`world=<name>`, `set=<values>` and `view=<view>`).
`--slowed <n>` is the browser's throttling of the page's thread,
`--forbid-workers` serves the page with `Content-Security-Policy: worker-src
'none'`, and `--picture <file>` takes the page as it is 10 s after it opens,
with `benchmark` or without. It fails with the page's error, and ends the
browser after 45 s more than the ticks take.

Web, in a browser with WebGPU (a current Chrome or Edge; Firefox and Safari
when WebGPU is on). Install [Trunk](https://trunkrs.dev) once, then serve from
the repository root:

```sh
trunk -C examples/sandbox serve
```

While it serves, saving a file of `examples/sandbox-game/` builds the game's
module, and the open page takes it, as the window does on desktop: the world,
where you stand and the sliders stay as they were. Code that does not compile
leaves the old game running, with the compiler's error in red in the panel's
`game` group (all of it in the terminal). A change of the web program or of the
page itself, such as one saved in the launcher's `src/page.rs` or `index.html`,
reloads the page, which starts the game again from its save. Other files of
`examples/sandbox/`, desktop's among them, leave the open page as it is. The
page learns of a build when it ends, a few seconds after the save. The web
program does not contain the game: it fetches `sandbox_game.wasm` from beside
the page. A Node script, `examples/sandbox/build-module.mjs`, which Trunk runs
after each of its builds, puts it there, so `trunk serve` needs Node too.

This repository pins Rust 1.95.0 (`rust-toolchain.toml`), older than the Rust
that current Trunk releases need to compile, so `cargo install trunk` run
inside it fails. Install Trunk instead from its prebuilt binary (the
[GitHub releases](https://github.com/trunk-rs/trunk/releases), put on your
`PATH`), or build it with a newer toolchain:
`cargo +stable install trunk --locked`.

To give a build to others, use the script below, not `cargo build --release`:
a plain release binary holds the paths of the machine that built it, the user's
name among them. It writes `target/dist/release/sandbox` (`.exe` on Windows)
and `target/dist/web`, and fails if such a path is left. The native program
loads the game from `sandbox_game.wasm` beside it, which the script puts there:
give both. `target/dist/web` holds the page, the program and the same module;
put it whole behind any static server.

```sh
sh scripts/dist.sh          # or: native, web
```

Click the canvas once to give it the keyboard. Once a second the log (the
browser console on the web) prints ticks, frames and the most ticks run in
one frame.

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — crates, layers and contracts
- [docs/adr/](docs/adr/) — why things are the way they are
- [CLAUDE.md](CLAUDE.md) — workflow and quality gate

## License

Copyright 2026 Hernani Samuel Diniz. Licensed under the
[Apache License 2.0](LICENSE). The textures and sounds of the sandbox are CC0:
see [CREDITS.md](examples/sandbox-game/assets/CREDITS.md).
