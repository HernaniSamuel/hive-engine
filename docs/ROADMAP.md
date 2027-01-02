# HIVE roadmap

Small milestones, each with a clear "done" and something to **see**: every
milestone ends with a result the owner can open in the sandbox, use and show.
One milestone at a time, in order within a phase. Planned with
`/plan-milestone`, built with `/build-milestone` (see [`../CLAUDE.md`](../CLAUDE.md)),
which ticks the milestone and deletes its plan when it is done.

Each milestone must pass the quality gate, including the web build. Once the
repository has a remote, each finished milestone's web build can be published,
so it can be shown with a link.

**Intention: dimensions and portals.** Games and mods will declare whole
dimensions of their own (named like blocks, `mod:name`), several loaded at once,
joined by portals you see through and walk through without a loading screen,
also within one dimension. The item "Dimensions" of the phase "Mods and
entities" builds the first part, without the view through a portal; until then
each milestone that touches it (worldgen seeds, streaming, raycast, collision,
saves, the Game API) keeps it possible, and its planner records how. The first
to need a decision writes the ADR.

**Intention: voxel structures that move.** A game or mod will turn a group of
blocks into a body of its own (a ship, an airship, a lift) that moves, turns
and collides, and whose blocks can still be walked on, broken and placed while
it moves. It shares its base with dimensions: several spaces of voxels, not one
world; a dimension is one joined to others by portals, a structure a small one
with a position, a rotation and physics. The engine moves, collides, draws and
lights them; the game decides what becomes one and how it behaves. Nothing
builds this yet; each milestone that touches it (physics, meshing, the
renderer, lighting, the voxels on the GPU, saves, the network, the Game API)
avoids assuming a single grid aligned with the world, and its planner records
how. The first to need a decision writes the ADR.

**Intention: deep mods without patching the engine.** What Minecraft mods do by
rewriting the game's code, a HIVE module does through the Game API (ADR 0003),
so the API offers general building blocks, not one feature per mod. Three kinds
of mod test its design: portals seen and walked through (Immersive Portals),
ships made of blocks (Valkyrien Skies) and a universe of planets (the example
below). A planner who adds to the API asks whether it would serve them. An idea
no building block covers needs a new operation in the engine.

**Intention: the engine stays lean.** What a game or mod can do by itself at an
acceptable cost stays out of the engine, which supports what they invent on top
of it. ADR 0055 says so of the geography; this holds for everything. Before a
feature becomes a milestone, its planner asks whether a module can do it with
today's Game API:

- *It can:* it is the code of a game or mod, such as the sandbox's, or a library
  for games, like `hive-noise`, when several would want the same.
- *It cannot:* the milestone builds the general piece that is missing, not the
  feature: "a stage may put water above the sea's level", not "rivers".
- *It can, but slowly:* it is measured first. If the boundary between the module
  and the engine is what costs, the engine improves the tool or takes over that
  part, with the numbers in its plan.

Lean does not mean small everywhere: what needs the GPU, the threads or the
devices, or must be one for all mods at once (drawing, lighting, physics,
streaming, saves, the network), is the engine's.

**Intention: a base game made of mods.** The sandbox grows into a game of our
own, made to be modified: the template for other games and the showcase of the
engine. It is itself a set of mods with no privilege: walking, the terrain, the
ships and the rest use the same Game API as anyone's mod, and each can be turned
off. A game is then a list of mods and their settings, with or without ours.
Its content stays the game's, never the engine's (ADR 0012). Each showcase is a
mod too, in a world made for them; the worlds that screenshots and benchmarks
measure stay as they are, so their numbers stay comparable. Today the engine
runs one module, and the phase "Mods and entities" brings several; until then,
new parts of the sandbox are kept apart in its code, so that they can become
mods, and a planner who adds to the API records what happens when two mods use
it at once: their requests add up (blocks, sounds), or one owner is needed (the
camera, the terrain, a setting).

**Intention: a world practically infinite in every direction**, up and down
included: no artificial limit on height or depth, only that of the block
coordinates. M8b removed the fixed range of heights that
streaming had since M7; no milestone brings back a dependence on whole columns
or on such a range.

**Intention: very large scales.** One day a game on HIVE may be as ambitious as
a solar system at real scale; that is an example of the reach wanted, not a
planned feature. One limit stands in the way today: positions are `f32`, which
shake far from the origin (ADR 0010 names the way out: draw relative to the
camera, and give positions a chunk part; phase 2 has an item for it). Block
coordinates are `i64` since M8b (ADR 0024), before M11 writes them to disk;
shaders, which have no `i64` in WebGPU, keep getting `f32`. Each milestone that
touches positions or fixes a coordinate in a format (M9 physics, M11 saves, M12a
the module API, phase 4 the network) weighs this, and its planner records how it
keeps larger scales possible.

**Intention: games set the engine's values, while they run.** Sound, lighting,
physics and the rest have good defaults, and a game may change them at any
moment to look, sound and feel as it wants: from M12c on, from its WebAssembly
module, with as much freedom as possible. Today most can be changed only on the
debug panel. Each milestone that adds a value worth tuning makes it a setting
with a default and a range, not a constant buried in the code, and its planner
records which values a game may set, how the Game API would reach them, and
which stay out and why: what is the player's alone (the microphone is off until
the player turns it on, ADR 0029), and what the simulation's determinism
depends on (ADR 0004), which may change only through the tick. M12c gives the
API its form.

**Intention: the renderer's buffers are open to tools**, the owner's and third
parties'. The render graph (phase 3) names what its passes write (HDR color,
depth, motion vectors, normals, albedo), and a small, versioned set of those
names is public; the rest stays internal, free to change. A buffer nobody reads
is not produced. Three uses share them:

- *Upscalers.* Our own temporal one in WGSL is the default, on desktop and web;
  DLSS and FSR are optional, desktop only, behind the same trait. They need
  motion vectors, a jittered camera, and the scene drawn below the window's
  resolution with the UI drawn after it.
- *A native ReShade*: post-processing passes in WGSL, by players and games, that
  read the public buffers, on desktop and web. Community effects are WGSL (and
  WebAssembly modules, from M12), never native libraries. A shader that reads
  depth can help a cheater, and a modified client ignores any ban, so in phase 4
  the server does not send a client what its player must not know.
- *An offline recorder*, below, which renders at the highest quality.

Nothing builds this yet. Each milestone that touches the render graph, the
simulation's inputs, saves or the mixer keeps it possible, and its planner
records how. The first to need a decision writes the ADR.

**Intention: record the game, render it later.** For finished videos, not for
live streaming: a recording holds what happened in the world, not the picture,
and the engine renders it afterwards without a window, at the highest quality,
as slowly as it needs, also on another computer. Someone with a weak machine
plays on low and publishes on ultra.

- *What it holds:* the starting world, then each tick's changes (blocks,
  entities, sounds, effects, sky, the player's camera), with snapshots to jump
  to any moment. Not the input of each tick (ADR 0005): replaying it gives the
  same world only where it is loaded (ADR 0021), and a client in multiplayer
  lacks the others' input. It is nearly what a server sends (phase 4), so the
  two should share a format. Terrain comes from the seed, so a recording names
  the versions of the engine, the game and its mods.
- *Cameras in the world:* placed or guided by the player or a mod through the
  Game API (a drone, a film shot), several with names. New ones can be added to
  a finished recording, to film the same scene from another angle. One far from
  the player needs the world loaded around it, and in multiplayer shows only
  what the server sent; live, the server decides whether it is allowed.
- *Photo mode:* the game paused, a free camera, one picture at the highest
  quality. It needs no recording, so it can come first.
- *Rendering* takes a fixed clock, waiting for every chunk of a frame, many
  samples a pixel instead of upscaling, sound mixed offline in step, and GPU
  work cut into short pieces, since the system stops one that runs for seconds.
  Time does not make up for video memory or features a GPU lacks.

Nothing builds this yet; the recorder comes after entities and the render graph.
Until then, each milestone that adds something seen or heard keeps it possible
to record as data, and its planner records how. The first to need a decision
writes the ADR.

**Intention: projectiles by the thousand.** A machine gun fires real bullets:
each has a speed, falls and slows down, and each tick casts a ray along the
stretch it covered, so that no speed carries it through a wall. The engine finds
what is hit; the game decides what a bullet does. The target is 1,000 in flight
within 1 ms of a tick: a ray of 8 blocks takes 125 ns (`raycast/miss`), so one
of 30 m, a tick at 900 m/s, should take about 0.5 µs (an estimate, not
measured). It needs many rays in one call (ADR 0022), rays that also hit
entities, shots and their sounds placed at an exact time within a tick (100
shots a second are 3 a tick), and tracers and sparks from the short-lived
effects of phase 3. Bullets that break blocks cost far more than their rays,
since each edit remeshes 1 to 4 chunks (ADR 0023): the planner of mass edits
weighs many small edits in one tick too.

**Intention: a realistic sky that the game drives.** The engine draws the
atmosphere, the clouds and the light through them; the game says, while it runs,
where the sun is, how much cloud there is, of what kind and where, how thick the
fog is and how the wind blows. These vary from place to place, so that a storm
is seen coming from afar. The weather itself stays a mod: a coarse simulation on
a map (pressure, humidity, temperature, wind), run in the tick and deterministic
(ADR 0004), not one of the air's whole volume, which no real-time budget holds.
The planners of the sky, the fog and the clouds of phase 3 record how the Game
API reaches these values.

The world has no top, but its air does: the game sets the height the atmosphere
is measured from and how thick it is, so the sky darkens to black on the way up,
at 2 km in one game and 100 km in another. It also sets a radius of curvature,
off by default: the drawing bends down with distance from the camera (by
distance² / 2 radius) while the blocks and the physics stay flat. Culling, and
later the rays of the lighting, must allow for the bend.

**Intention: the geography belongs to the game.** A game or mod has biomes and
landforms of its own, as varied as Minecraft's or nothing like them. The engine
ships the generator and no biome (ADR 0012). There are three ways in, and a
world can mix them:

1. **Data.** The game declares biomes, trees and a sea, which the engine places
   and blends. Enough for most games, and the only way today.
2. **Data and code.** The engine places the biomes, and a stage of generation
   written in the game's module makes the land of a strange one, or adds to the
   whole world, such as floating islands over it. Such a stage can ask which
   biome a place has and where its ground is.
3. **Code.** The game's stages make the whole world, such as the ground of a
   planet, and nothing of the engine's land is there.

Four rules keep the three open:

- **One door.** The engine's own land goes through the same stages as a game's,
  with no privilege: what one of its stages can ask, a game's can too.
- **The engine's land can be left out.** A world works without biomes, without a
  sea and without trees, and none of them reaches into the inside of another.
  Today the trees use the biomes' own code and the sea is part of the biomes;
  M23a separates what stands in its way.
- **The rest of the engine sees only chunks.** Nothing outside the generator may
  need a biome, or a column to have one height of ground: a floating island has
  several, and a stage of a game may have none to tell. Streaming, saves,
  meshing, physics and level of detail work from chunks, or do without the
  answer of `Generator::ground` where there is none. Today only the debug map of
  the biomes asks for it.
- **The engine's land does not grow by default.** A new idea of how a world is
  made starts as a stage outside the engine. It enters the engine only for a
  reason its plan gives, such as speed, with numbers. Whether what is there today
  leaves it for a library is decided by M23b.

All ways keep the stages and seeds of ADR 0019 and the same world on native and
web (ADR 0004). Each milestone that touches generation, level of detail, saves
or the Game API keeps them possible, and its planner records how (ADR 0055).

Some geography cannot be decided one chunk at a time: a river that rises in the
mountains and runs down to the sea, a road between two villages. For these the
land is planned first, on a coarse map of a wide region, which the engine makes
when it is needed, keeps, and lets the stages read for each chunk. The map
follows from the seed, like everything generated.

**Intention: virtual reality.** One day a game on HIVE is played in a headset.
The engine's share is what a module cannot reach: the devices, a picture for
each eye at the headset's own rate, and the pose of the head read as late as
possible before each frame, since a late picture makes people sick. The game or
mod decides the rest: what the hands do, how one walks, how a block is picked
up. Nothing builds this yet, and the work comes after phase 3, desktop first;
what browsers offer is researched then. Until then no milestone assumes that a
frame has one camera or ends in the window: those that touch the render graph,
culling, level of detail, effects that keep earlier frames, the UI or input keep
several views possible, and their planners record how. The first to need a
decision writes the ADR.

**Example: a universe made by a mod.** Not a feature of the engine, but a third
test of the API, beside portals and ships. Each planet is a dimension, with its
own seed, gravity and air; space is one more, the hub that says where each
planet is and draws it as a ball. Climbing past a height moves the player from
the flat world to space, and coming down on a ball picks where on its flat world
they land, with no loading screen. The mod does the orbits, the gravity and the
change of dimension. The engine's share is what other intentions already ask
for: dimensions, structures that move, level of detail, large scales, the sky
above. A plane does not fit a sphere, so the mod hides the distortion and
decides what going all the way round means.

**Example: a living city made by a mod.** Not a feature of the engine either,
but a fourth test of the API: cities generated without end, as the Minecraft mod
Lost Cities does, with cars in the streets and people who walk, work and go
home. The mod plans the streets on a region map, raises the buildings, decides
who lives there and what they do, and keeps a rough account of the parts where
nobody is near, turning it into people and cars when a player comes. The
engine's share is general: stages and region maps, entities in great numbers,
structures that move, level of detail, mass edits, and four pieces listed under
"Mods and entities": building templates, entities placed by generation, region
maps read by the game, and paths found in bulk.

## Phase 0 — Foundation

- [x] **M0 Window.** Workspace with `hive`, `hive-platform`, `hive-render`, `examples/sandbox`; a test that checks the layer rule of ARCHITECTURE.md; the main loop with a fixed simulation tick apart from frames, and input turned into commands (ADR 0004).
  *You see:* a window cleared to a color, on desktop and in a browser.
- [x] **M1 Diagnostics and debug UI.** `hive-diagnostics`, the quality-settings pattern, an egui debug panel, and the sandbox's screenshot mode (render a fixed scene, save a PNG, exit).
  *You see:* live FPS, frame time and per-scope timings; a slider that changes the clear color.
- [x] **M2 Camera and cube.** Fly camera, one lit cube, WGSL hot reload on desktop, shaders validated with naga in `cargo test`, the first reference-image test.
  *You see:* fly around the cube; saving a shader changes the picture without restarting.

## Phase 1 — Skeleton (every module works, basic version)

- [x] **M3 Chunk.** `hive-world`: coordinate newtypes, block registry with named blocks (`sandbox:stone`, declared by the game) and run-time ids, 32³ chunk, unit tests; the chunk drawn as one instanced cube per block, which needs no mesher.
  *You see:* a chunk of test shapes (sphere, stairs, checkerboard), colored by block type, with chunk borders on.
- [x] **M4a Mesher.** `hive-mesh`: `Mesher` trait, a naive and a face-culling mesher, benchmark.
  *You see:* the same chunk meshed; switch between instancing and the meshers live, with triangle count and meshing time on the panel.
- [x] **M4b Wireframe.** The edges of every triangle drawn over the faces, in every chunk drawing mode.
  *You see:* the meshers' geometry in wireframe, switching between them live.
- [x] **M5 Textured chunk.** `hive-assets`, texture array; Git LFS decided for assets (reference images stay plain PNGs, ADR 0011).
  *You see:* blocks with textures.
- [x] **M6 Terrain.** `hive-worldgen`: noise terrain, many chunks; deterministic, with a test that the same seed gives the same chunks on native and web (ADR 0004). Generation runs as ordered stages per chunk (terrain first; later caves, ores, structures), each with its own seed derived from the world's seed, the stage's name and the chunk's position, so that stages declared by games and mods (after M12) fit in without shifting the others.
  *You see:* a hilly landscape to fly over; noise parameters on sliders, the terrain regenerating as they move.
- [x] **M7 Streaming.** `hive-jobs`: chunks load and unload around the camera; a recorded camera flight, used as demo and as benchmark.
  *You see:* endless flight with no frame spikes above budget; chunk states as colors in a debug view; a frame-time graph.
- [x] **M8 Editing.** `hive-physics` raycast: break and place blocks.
  *You see:* the targeted block outlined; blocks break and appear, the chunk remeshed within one frame.
- [x] **M8b Vertical streaming.** Chunks load and unload around the centre in y too, instead of whole columns of a fixed range of heights: solid ground however deep, air however high, edits kept when a chunk leaves and returns. A new ADR supersedes ADR 0021; it settles what "loaded" means for a chunk, which M9 (collision) and M11 (the save format) build on. Block and chunk coordinates move from `i32` to `i64`, proposed in an ADR with a benchmark before and after.
  *You see:* fly down through the ground and up into the sky with no end and no frame spikes above budget; the debug map shows the chunks above and below too.
  *Risks for the planner:*
  - Memory. At view distance 12 a sphere holds about 9,200 chunks, against about 2,100 in today's 4 layers; with half of them rock, near 300 MB at 64 KiB a chunk (estimates, not measured). Ways out: a shorter vertical reach, or chunks of a single block stored compactly, which would bring part of phase 2's palette compression forward.
  - Sunlight. With no top of the world, whether a block sees the sky cannot be read from its column. Phase 3 solves it; the ADR says what M8b leaves for it.
  - Size. Vertical streaming and `i64` may be too much for one milestone; if the plan grows long, split it, as M4 was.
- [x] **M9 Player.** AABB collision, gravity, walking; movement as a pure function of state and input (ADR 0004).
  *You see:* walk and jump on the terrain without falling through; collision boxes in a debug view.
- [x] **M10a Sound.** `hive-audio`: footsteps, blocks broken and placed; sounds placed in the world, muffled behind blocks; reverb from the surroundings (how enclosed the listener is, from raycasts).
  *You hear:* positional sound that follows the camera, desktop and web; your steps echoing in a cave and not in the open.
- [x] **M10b Microphone.** Microphone capture, off by default, played back as the echo only, with its loudness given to the game per tick like any other input.
  *You hear:* your own voice echoing in a closed room or cave, desktop and web.
- [x] **M11 Saves.** `hive-persistence`: a versioned format, every field encoded explicitly, little-endian, with the block name table (ADR 0004).
  *You see:* edits, the player and the sliders still there after a restart, on desktop and web; a terrain changed and changed back has its edits again.
- [x] **M12a Game modules.** `hive-api`; the sandbox's game logic (editing, walking) moved into a WebAssembly module the engine hosts, on desktop (ADR 0003). The web bridge is researched first; the browser keeps the linked game until M12b.
  *You see:* change the game's code while it runs; the open game picks up the change, with the world and the player where they were.
- [x] **M12b Modules on the web.** The browser hosts the same module file, and reloads it.
  *You see:* the same, in a browser.
- [x] **M12c Engine settings from games.** A game reads and sets the engine's values (sound, echo, the save interval, ...) while it runs; what is the player's alone stays out. Its plan says who wins when two mods set the same value.
  *You hear:* the game's own code changes the echo from one place to another.

## Phase 2 — Performance (any order; one module per milestone)

Each item starts by recording the current number with the recorded flight
or a benchmark, and is done when the new number beats it. Each shows its
gain on the debug panel, and keeps the old implementation switchable for
comparison. Items that bring something new instead of speed (the debug panel,
the sky, biomes, the kinds of blocks, liquids) are here because later work
builds on them; they measure what they cost the scenes that exist today.

- [x] **M13 Frustum culling.** Chunks wholly outside the camera's view are not drawn.
  *You see:* the triangles and drawn chunks on the panel fall and rise as the camera turns, with the same picture; culling switched on and off live.
- [x] **M14 Binary greedy meshing.** Neighbouring faces that look the same become one rectangle, found 32 blocks at a time with bit operations; a third mesher beside the naive and the culling ones. Its planner records how it leaves room for the light and ambient occlusion of phase 3, which stop faces from merging if a vertex carries them. Its first step measures what the rest of this phase is judged by: the time the GPU takes for each pass, where the device can tell, and the memory of the chunks and of their meshes, on the panel and in the benchmark's report.
  *You see:* the same picture with far fewer triangles on the panel, and large rectangles in the wireframe; the mesher switched live; the GPU's time and the memory beside them.
- [x] **M15 Packed mesh format.** A face of a chunk mesh takes 8 bytes instead of 152: one record a face, from which the vertex shader makes the four corners, as [Voxy](https://github.com/MCRcortex/voxy), a mod that shows Minecraft from afar, does; and one index buffer shared by every chunk, since all are made of quads. The old format is not kept to compare with: it would double the mesh, the shader and the pipelines (ADR 0042).
  *You see:* the same picture, with the memory of the meshes on the panel about 19 times smaller.
- [x] **M16 Web Workers.** On the web, chunks are generated and meshed in Web Workers, by copies of the program that get each job as bytes (ADR 0043), instead of on the frame's thread; measured by a benchmark that runs in the browser. Before biomes, which make generation dearer.
  *You see:* the terrain fills in sooner in a browser, and flying costs a frame less, most of all on a slow computer; the workers switched off and on live; the benchmark's report in the page.
- [x] **M17 Arriving chunks.** Chunks that arrive or leave cost the frame less: what was done all at once when the camera entered another chunk (finding, unloading and looking at chunks) is spread over frames (ADR 0044) and made cheaper. In a browser slowed 4 times it held the slowest frames, 12.5 ms of work at the 99th percentile and 23.4 ms at view distance 16. The old way is not kept to compare with: it is bookkeeping, not an algorithm behind a trait.
  *You see:* the recorded flight in a slowed browser without the tall bars at each new chunk
- [x] **M18 Mass edits.** A game or mod changes a whole region with one small order through the Game API (a box or a ball, the block to write, which blocks to spare) instead of a list of blocks, and the engine carries it out, also where the world is not loaded yet (ADR 0045): a nuclear bomb as easy to ask for as TNT, but also filling, replacing one block with another, or clearing land. The result appears at once, without gaps while its chunks are remeshed (ADR 0046). Before level of detail, since distant terrain must show the result too.
  *You see:* a key blows a crater with a burnt rim where you look, near or far, and another fills a ball with the chosen block; a slider sets the radius, up to 128 blocks.
- [x] **M18b Debug panel: metrics.** The panel, which grew a line at a time since M1, is designed as a whole, still with egui (ADR 0006), in two milestones. Today the metrics stand above the settings in one column, and a metric not recorded for a second leaves the table, so moving a slider that remakes chunks makes rows come and go and pushes the slider away from under the mouse. The metrics and the settings get a place each, on the two sides of the window, with a scroll of its own. Metrics: rows that stay, grey while idle, grouped by system; numbers that change a few times a second, slow enough to read; a small graph on each row, which opens large with the budget, the mean and the worst frames; and a button that freezes it all, after which a click on a frame shows what every metric took in it. Settings: groups that fold, and a search. The panel's own cost is measured before and after (`ui`, `render.ui`, `gpu.ui`): it must not weigh on what it measures, least of all in a browser. Before the sky and the biomes, which bring many sliders.
  *You see:* drag a slider of the terrain while it regenerates, and nothing on the panel moves but the numbers and the graphs; freeze it, click a tall bar and read what that frame did.
- [x] **M18c Debug panel: values.** A mark on every value that was changed, and undo; a reset for one value, for a group and for everything, which today reaches only sliders, and never the game's parameters. Two sets of values can be kept and switched between, to compare their numbers. For agents, to whom a graph says little, a button copies the state as text (what was changed, the metrics, the scene), and the sandbox's command line takes the same values, for the window, screenshots and the benchmark, so that what the owner saw can be reproduced.
  *You see:* change ten values, see which, and put them back with one button.
  *Risks for the planner:*
  - Resets and undo when a game asks for a value (ADR 0038): a reset gives back the game's value, not the engine's. The game's parameters go through ticks (ADR 0007).
  - The clipboard: on desktop `egui-winit` copies out of the program only with its feature `clipboard`, which brings the crate `arboard`; a browser has its own.
- [x] **M19 Sky.** A sky behind the world instead of one flat color: a gradient from the horizon to the zenith, a layer of clouds made of noise that the wind moves, and one body in the sky, a sun or a black hole, a dark disc with a bright ring that bends the sky and the clouds seen near it. A shader paints it only where no block is drawn, so the bend is a change of direction worked out before the color, with no second picture to read. The engine offers the sky and the game chooses its values while it runs (colors, how much cloud, wind, where the body is and which kind); the sandbox chooses blue, some clouds and a black hole. The sky and the clouds of phase 3 replace the shader, not those values. The scenes that screenshots, reference images and benchmarks use today keep their flat background, so that their numbers stay comparable.
  *You see:* a blue sky with drifting clouds, and a black hole in the place of the sun, with the sky bent around it; its values on sliders, on desktop and web.
  *Risks for the planner:*
  - The Game API. How the values cross the module boundary without breaking modules already built, and which of them belong to the tick, as the intention of a realistic sky asks.
  - Light. Whether the light on the blocks comes from where the body is.
- [x] **M20 Land biomes.** Biomes as data: a game declares a list of biomes, each with its climate (temperature, humidity), the shape of its land and its blocks; the engine chooses the biome of each place and blends the land where two meet. The engine ships none (ADR 0012): the sandbox declares plains, desert, mountains with snow at the top, and tundra, with new blocks for them (sand, snow and the like) and simple textures, in a world of its own; the worlds that exist today stay as they are. Its generation time is measured against today's, and the heights of a column are kept for the chunks above and below it, which today each work out the same noise again. Before level of detail, which needs the height and the biome of a distant place without generating its chunks.
  *You see:* fly from a desert over plains into mountains and tundra, with no seam between them, and a debug map of the biomes.
  *Risks for the planner:*
  - How a mod adds a biome to another's list, and what becomes of a world's edits when an update changes a biome (today they stay with the old terrain, ADR 0031).
  - Room for M22: the climate must be able to come from a region map later without changing how a biome is declared.
- [x] **M21 Simple trees.** Trees made of full blocks, their leaves opaque until see-through textures arrive: the game declares them as data, and which biomes they grow in and how densely. The centre is the rule for what crosses the border of a chunk, since today a stage writes only its own chunk (ADR 0019): the result must be the same whatever the order the chunks are made in. It needs an ADR, on which the structures below, the building templates and the stages written by games and mods also stand.
  *You see:* walk through a forest whose trees are whole across the borders of the chunks, with the borders drawn.
  *Risks for the planner:*
  - The rule must also serve things much larger than a tree, or say where it stops.
  - What distant terrain shows of a forest, for level of detail.
- [x] **M22a Sea.** The world of biomes gets a sea, declared by the game: its level, how much of the world it covers, its water, its bed and its beaches; the sandbox gets an ocean. The land comes down to it near the shore (ADR 0053). Until see-through textures and liquids arrive, water is a block like the others: opaque, still, and solid enough to walk on. The climate stays where M20 put it, so no biome moves.
  *You see:* fly from a forest over plains and a beach to the ocean, and the sea on the debug map; a slider takes the sea away and brings back M21's world, with what was built in it.
- [x] **M23a Stages of generation by games.** A game writes stages of generation in its own module, in WebAssembly, for what biomes as data cannot say. They run in the engine's generation jobs, apart from the game's tick, on desktop and web, alone or among the engine's own stages, and can ask for the biome and the ground of a place (ADRs 0055 to 0058). Before M22b, whose rivers are the first serious test of a game's stages and maps, and before caves, structures and level of detail, which would otherwise be built for the engine's land alone. The stages of several mods wait for "Several modules at once" ("Mods and entities").
  *You see:* floating islands over the world of biomes, made by the game's module; their shape changes while the game is open, and what was built stays.
- [x] **M23b Region maps by games.** A game writes region maps of its own, for its stages to read: rivers by its own rules, erosion, where villages stand and the roads between them. The map is a general tool, which knows nothing of water. A stage may also change the ground, and those after it see the change.
  *You see:* a road that the game's module laid between two villages, over the land of the world of biomes.
  *Risks for the planner:*
  - Whether the engine's land (how biomes are placed and blended, the sea, the trees) leaves the engine for a library that a game links into its module, so that the engine only asks for a chunk to be filled. M23b decides it at its end, with the numbers; until then the land stays where it is. It leaves only if all three hold, and otherwise stays: with 8 threads, filling the view takes at most some 10 % longer than with the land in the engine; every block comes out the same; and the land in the engine stands in the way of something real, such as the rivers or mods. A game that wants none of it already has `Land::Empty`. A prototype of M23a's planner found the module as fast as native on one thread and 2.8 times slower on eight, since each copy of the module works out the same columns again (ADR 0055): whether a map can be what the copies share is the question. It also needs an answer for mods, whose biomes add up today because the engine joins the lists (ADR 0049), and the same blocks as before, or what players built goes out of view (ADR 0031).
  - A stage that changes the ground, as a river does, must be seen by those after it that ask for it, such as the trees, for any column and without its chunk (ADR 0051).
  - What a map costs to make, keep and hand to every copy, on native threads and in Web Workers, and who throws it away.
- [ ] **M22b Rivers.** Rivers from the mountains to the sea, declared by the game, with a region map, which holds their course. After M23b, whose number is higher because the ADRs already call the rivers M22b: they are made with its stages and maps, through the same door as a game's. Its planner settles whether they live in the engine or in a package that a game links into its module, by the fourth rule of the intention above. Where the land falls steeply a river gathers its descent into waterfalls, with a pool below, instead of a stair of small steps; a wide river makes a wide one. Their shape comes now because it is part of the terrain, which a later change would alter again (ADR 0031); until liquids arrive a fall is a still, opaque wall of water. Falling water comes with liquids, foam and mist with phase 3, the sound with the sounds that go on.
  *You see:* follow a river from the mountains, over a waterfall, down to the sea across a beach, and the rivers on the debug map.
  *Risks for the planner:*
  - The map's scale, its cost when the player moves fast, and how a river goes on from one region to the next in a world without end. A prototype of M22a's planner (branch `exp/rivers`, `experiments/rivers`) found a way: a point every 128 blocks, each led to the sea by the cheapest path (climbing is dear), found from the sea inland (Dijkstra); a river where enough of these paths join, more of them from wet and high places. A path has a longest length, so a region that also reads twice that length around it finds the same rivers as any other: 1.25 million columns from regions cut in different places were equal. The water's level is the lowest ground passed so far, and the banks follow it. A region of 4 km took some 33 ms of one thread, and every Web Worker needs its own.
  - Banks a block too low beside a step of the water, in 1 to 3 % of a river's blocks in that prototype.
  - Waterfalls: where a river falls and how far, the same for every region that sees it and with the water never rising downstream; what the game sets (the least height of a fall); rock that holds the water at the lip and around the pool. The prototype spreads the descent: some 3,000 steps in 42,000 blocks of river, 180 of them above one block.
  - Edits made in M22a's world, once the rivers change its terrain (ADR 0031).

Not numbered yet, in the order suggested today; each gets its number when it is
chosen:

- Palette-compressed chunk storage: a chunk keeps the list of the blocks it has
  and, for each position, a short index into it. Before block states, which
  multiply the ids, and before caves, which leave few chunks of a single block
  (ADR 0025). *You see:* the same picture, with the memory of the chunks on the
  panel smaller
- Block states: a block is a finite state machine. The game declares its states
  as data (a grass that is green, dry, wet or burnt; a direction; a level), each
  with its look, and which events lead from one to another: fire burns it, water
  wets it, manure makes it green. The engine stores, draws and saves the states;
  the rules are the game's or a mod's (ADR 0012). Today each state is a block of
  its own, and the engine does not know that they are all grass. Tags ("burns")
  let a mod's fire act on the blocks of another mod it has never heard of. Only
  blocks that something happened to act in a tick (an event, a neighbour that
  changed, a time that was set, a draw by lot), never all of them. Before
  liquids, whose level is a state. Its planner settles whether transitions are
  data the engine carries out or code that answers events; how an id, a chunk
  and a save hold a state, by name (ADR 0004); how an order (ADR 0045) names a
  block in any of its states, or a tag; an order that applies an event to a
  region instead of writing a block, so that around a crater grass burns and
  wood chars, each by its own rule, in one order; how the neighbours of a large
  edit learn of it (water beside a new crater must flow), since an order tells
  the game nothing of what it changed, and millions of blocks cannot be told one
  by one; and what is worked out from the place, such as the tint of a biome,
  instead of stored. What does not fit a short list of states, such as the
  contents of a chest, is the item "Data kept with a block" below. Redstone made
  by a mod is the test of the design: a power from 0 to 15 that spreads from
  block to block, repeaters that wait some ticks, and circuits of thousands of
  blocks, so what a module is told and what it reads and writes go in batches,
  never one call a block. Its planner also says who moves the blocks a piston
  pushes, which slide on the screen and push the bodies in front, or leaves it
  to a later item. The behaviour of entities can follow the same idea later.
  *You see:* set fire to a field and watch it spread, burn out and grow green
  again where it is watered; then a lever that lights a lamp at the end of a
  long wire, after a delay
- Block shapes: a block that is not a full cube, such as stairs, a slab, a
  fence, a door, a torch, a flower or a rail. The game declares the shape as
  data, for each state (ADR 0012), in up to three parts: what is drawn, what
  stops a body (nothing, for a flower) and what a ray hits. Today every block
  that is not air is a full solid cube to bodies and rays (ADR 0022, 0026), and
  a mesh holds only rectangles of whole blocks (ADR 0042), so shapes need a mesh
  format and a pipeline of their own beside it, and full cubes must not get
  dearer. A body climbs a low step without jumping. A game learns, in one call,
  which blocks a body is inside and which it touches, for any block: a cobweb
  that slows it, a fire, a cactus, a pressure plate, a portal, and later a
  liquid. What follows is the game's rule. After block states, since stairs have
  a direction; before level of detail, occlusion culling and the lighting and
  GPU voxels of phase 3, which would otherwise be built for cubes alone. Its
  planner settles the form of a shape (boxes, or any quads), how it hides the
  faces of its neighbours and they hide its own, shapes that depend on the
  neighbours (a fence that joins the next one), those that reach outside their
  block, and what distant terrain shows of them. Probably more than one
  milestone. *You see:* climb a staircase into a house with a fence, a door that
  opens, flowers you walk through and a cobweb that slows you
- See-through and animated textures: today a picture with any transparent pixel
  is refused. Two kinds, declared by the game: cut out, where each pixel is
  there or not (leaves, tall grass, plain glass), and translucent, where what is
  behind shows through (stained glass, ice, water), which must be drawn after
  the rest and from far to near. A texture may also have several frames, played
  in a loop. Before liquids, since water is translucent. Its planner settles the
  order of translucent faces within a chunk and between chunks, and when it is
  worked out again; whether faces between two equal blocks are drawn; how
  cut-out pictures keep their coverage in the smaller mip levels; and the limit
  of 256 textures of one size (ADR 0016), few for a large game and fewer still
  with frames. *You see:* a forest with leaves you see through, and a room
  behind stained glass
- Data kept with a block: the contents of a chest, the text of a sign, the
  progress of a furnace, the inside of a mod's machine. Today a game can keep
  them only in its own state (ADR 0032), one run of bytes made again whole at
  each save, which does not serve thousands of chests. The engine keeps bytes
  that only the game reads beside the block, saved, unloaded and loaded with its
  chunk, and lost or handed to the game when the block goes. Its planner settles
  how a game reads and writes them in batches, whether a mod may read another's,
  what an order (ADR 0045) that destroys a thousand chests tells the game, how a
  machine works while its chunk is loaded and catches up after it was not, the
  limit of size, and the new version of the save format (ADR 0030). *You see:*
  fill a chest, fly far away, restart, come back and find everything in it
- Liquids: a block can be a liquid, which does not stop a body, which a game can
  tell a body is in, as with any block (to swim, to float, to burn), and which
  flows when its bank is broken. The engine finds and moves what flows, in the
  tick and the same on every machine (ADR 0004); the game declares its liquids
  and their rules (how far, how fast, whether a source renews itself), so that
  lava or a mod's own liquid is as easy as water (ADR 0012). Generated water
  lies still until something disturbs it. Its planner settles the budget of a
  tick, since each change remeshes chunks (ADR 0023), how a level lower than a
  full block is stored, drawn and saved, whether rays stop at a liquid (ADR
  0022), what happens where the flow meets a chunk that is not loaded, and how
  the game learns, in batches, which blocks a liquid reached or left, so that
  water puts out a fire or washes a mark away by the game's own rule. It draws
  them plainly; their look is phase 3's. *You see:* swim across a river, then
  break its bank and watch the water run out
- Marks on surfaces: a picture laid on the faces of blocks where something
  touched them, such as blood, soot, a bullet hole, a footprint or paint. The
  game declares the kinds (picture, color, size, whether they fade) and says
  where each one goes and when it goes away; the engine draws them, keeps them
  with their chunk in the save, and drops those of a block that is broken. They
  live beside the mesh, whose record has no bit left (ADR 0042), so that a mark
  remeshes nothing. Not a block state, which would multiply the ids. The cracks
  of a block being broken are drawn the same way, over all its faces, but are
  not marks: the game says how far they have grown for as long as they last, as
  it asks for the outline (ADR 0022), and they are neither saved nor counted in
  the limit of a chunk. After block shapes and see-through textures; washing
  marks off with water waits for liquids. Its planner settles the limit of marks
  a chunk and which go first when it is full, a mark that crosses the edge of a
  block or of a chunk, what a mark does when the state or the shape of its block
  changes, how the game adds, finds and removes them in batches (water, once it
  flows, washes blood but not paint), marks on entities, now or later, and how a
  drop becomes a mark: the short-lived effects of phase 3 tell the game nothing,
  so a mark that is saved comes from rays cast in the tick, many in one call
  (ADR 0022). *You see:* splash paint over a wall and a staircase, restart and
  find it there, and watch cracks grow over a painted block until it breaks and
  takes its paint with it
- Caves, ores, plants and structures: the stages of generation after the terrain
  (ADR 0019) and the trees of M21. The engine ships the tools and the game
  declares the content as data (ADR 0012): how caves are carved, which ore lies
  in which rock at which depths and in what veins, which small plants grow in
  which biome, and buildings. What crosses the border of a chunk follows the
  rule of M21. After palette-compressed storage, and after block shapes and
  see-through textures, which small plants need. Its planner settles how large a
  structure may be; what water does where a cave opens under a river; and what
  it costs to generate, mesh and draw caves, which today's open hills do not
  show. Probably more than one milestone. *You see:* walk through a forest with
  flowers into the mouth of a cave, and find ore in its walls
- Biomes placed by the game's own rule: today the engine gives each place the
  biome of the nearest climate, by temperature and humidity alone (ADR 0050). A
  game or mod that wants another rule (by height, in rings, one rare magic biome)
  must leave the engine's land out whole (`Land::Empty`) and loses the blending of
  the land, the sea and the trees with it. A stage would say which biome a place
  has, as M23b's stages say how high its ground is, and the engine goes on
  blending, laying the land and growing the trees. Its planner settles how the
  blend works where no climate says how near two biomes are, whether the rule may
  read a region map (ADR 0059), and what it costs, since every column asks. If
  this cannot be done with the land in the engine, ADR 0061 is open again. *You
  see:* a ring of one biome around a mountain, its edges blended like the others
- Large distances from the origin, the way out ADR 0010 names, in two parts that
  may be two milestones. Drawing relative to the camera: the CPU subtracts
  its position from each chunk's origin before the shader gets it, so that
  what is near the camera has small, exact numbers wherever it is. Today the
  picture shakes far out, and the holes between merged faces return: 8 a view
  100 km away and over a thousand at 1000 km (ADR 0040). Then positions with a
  chunk part, for players, physics, sounds, the Game API and the saves: an `f32`
  moves in steps of 8 mm at 100 km and 6 cm at 1000 km. The second is the larger
  one, and dearer with every game and module written against `f32` positions, so
  it comes before the phase of mods and entities. Its planner settles what a
  module sees as a position and what becomes of old saves; the first's keeps
  several views possible (the intention of virtual reality). *You see:* the
  same hills 1000 km from the origin as beside it, with no dots of sky between
  the blocks and, after the second part, the same smooth walk
- Level of detail for distant chunks, to see many times farther than today's 16
  chunks. More than simpler meshes: distant terrain generated coarse from the
  start, edits still seen from afar, no gaps where two levels meet. Its planner
  weighs letting the GPU choose the levels, as
  [Voxy](https://github.com/MCRcortex/voxy) does: it walks a tree of sections,
  leaves out the hidden ones, and goes into detail only where a section is large
  enough on the screen. Distant land may have no biome and no single height (ADR
  0055), so what it asks for is the color and the height of a place, which a
  game's stages answer if they can. Probably more than one milestone
- Giant orders: one order (ADR 0045) thousands of blocks across, so that a game
  asks for the largest bomb ever designed as it asks for TNT. Raising today's
  limit, a radius of 128, is not enough: a ball of radius 4,000, about the
  fireball of the Tsar Bomba, has some 30,000 times the volume, reaches 8 times
  farther than the 512 m that can be loaded, and would have the engine generate
  and save millions of chunks nobody sees. The way to weigh is to keep the order
  itself in the save and apply it when a chunk is generated or loaded. ADR 0045
  rejected that for ordinary orders, which would pile up in a world for good; a
  few giant ones are another matter, so it needs an ADR. Its planner settles from
  what size an order is kept, how it is ordered among the edits made before and
  after it, how many a world may hold, and what a browser can bear. After level
  of detail, without which such a crater cannot be seen whole. *You see:* a
  crater kilometres wide from its rim, there after a restart, with a save that
  hardly grew
- Occlusion culling: chunks hidden behind a mountain or a wall are not drawn,
  and the others are drawn nearest first (today in the order of their position).
  Little to gain on today's open hills, much in caves and cities, so it is
  measured in a scene of that kind. The first candidate runs on the CPU and so
  also on the web: each chunk knows which of its faces are joined through its
  inside, and a search from the camera follows only ways that light could take
  ([Tommo, 2014](https://tomcc.github.io/2014/08/31/visibility-1.html);
  [Hitchman, 2025](https://cod.ifies.com/voxel-visibility), whose narrower
  search leaves out 5 to 25 % more sections for 0.5 ms more over 8,000 sections
  of 16³). Testing against the depth buffer on the GPU is the second. Its
  planner records how it serves views other than the camera's: the sun's
  shadows, portals, a headset. *You see:* the drawn chunks fall inside a cave,
  with the same picture; a frozen view, as in M13, shows from outside what was
  left out
- Multi-draw indirect rendering: the meshes of all chunks in a few large
  buffers, drawn with few calls, leaving out the faces that look away from the
  camera before the GPU reads them. Its planner researches what browsers
  support, and what the web does without it
- Tracy, a profiler outside the engine, desktop only, which shows on a line of
  time what every thread did in one frame. Taken only when a frame picked on the
  debug panel (M18b) does not explain what made it slow. ADR 0008 leaves room for
  it beside the metrics. *You see:* a slow frame of the sandbox opened in Tracy,
  with the jobs of each thread

## Phase 3 — Graphics (roughly in this order)

Each item adds a debug view of its own buffers (shadow map, normals, GI
only, ...) and its quality levels to the panel.

- Deferred rendering, PBR materials
- Render graph (contract 3)
- Sun shadows
- Block light and skylight propagation (`hive-lighting`). The game reads the
  light of a place in its tick, for monsters that appear in the dark and plants
  that grow in the light, so it is worked out on the CPU, without a GPU, on a
  headless server too, and the answer does not depend on the speed of the
  machine (ADR 0004). Its planner settles what the game gets while the light of
  an edit is still spreading
- Sky and atmosphere, fog: the sky of M19 worked out from the air instead of
  painted, driven by the same values of the game
- Stars behind the air, which hides them by day and shows them at night and on the
  way up. They turn with the sky as the game says, and are what a black hole bends
- Bloom: what is brighter than white (HDR color) spills light around it, as in a
  camera: the sun, the ring of a black hole, lava
- A realistic black hole, light years away, after the sky and the stars. The one
  of the sandbox is called Rêverie. An accretion disc turns around it, and the
  path of the light is followed near it, so that the far side of the disc shows
  over and under the hole. Only the stars and the disc bend: clouds pass in front
  of it, straight, and by day the lit air in front gives its dark the color of the
  sky, as with the Moon. New settings of the game: the disc's tilt, size,
  brightness and speed. The painted one of M19, which bends the sky and the clouds
  around it, stays as a style that a game can choose. *You see:* Rêverie over the
  hills at dusk, pale as the sky, then black among bent stars at night, with its
  disc arching over it
- World as a GPU voxel structure. Its planner weighs NAADF ([Ulschmid et al.,
  2026](https://www.cg.tuwien.ac.at/research/publications/2026/ulschmid-2026-naadf/ulschmid-2026-naadf-paper.pdf)):
  three layers of cells, each empty one knowing how far a ray can jump. Its
  authors measured 7 to 10 times the rays of a sparse voxel DAG for 1.4 to 2
  times the memory, with edits while the game runs. The rays of the shadows and
  of the global illumination below depend on this choice
- Ray-traced shadows and AO through voxels
- Global illumination with temporal accumulation and denoising
- Temporal anti-aliasing, upscaling
- Water: reflection, refraction, waves
- Volumetric clouds and light shafts
- Short-lived visual effects: particles and glowing shapes that last from a
  fraction of a second to a few seconds (rain, sparks, smoke, the pieces of a
  broken block, the dust of a hard landing, the splash of a fall into water, a
  bolt of lightning). Pieces of a block take their colors from its texture, and
  particles may fall, bounce on blocks and drift with the wind. The engine draws
  and ages them; the game says which, where and when, and they are neither
  entities nor saved. *You see:* break a block and watch its pieces fall and
  bounce, land hard and raise dust, jump into water and splash

## Mods and entities (sketch; a phase of its own, after phase 1 and before phase 4)

Before multiplayer, since a server and its clients must agree on which mods
run. It has no number, so that what already says "phase 4" stays right.

- Gamepads: the controllers of PlayStation, Xbox and the like, on desktop and
  web. The engine reads the devices, which a sandboxed module cannot (ADR 0003),
  and turns them into the actions games already declare (ADR 0005), so a button
  needs nothing new from a game. New are values between pressed and not (sticks
  and triggers, with a dead zone), a view turned by a stick, which gives a speed
  where the mouse gives a distance (ADR 0009), vibration asked for by the game,
  devices that come and go during play, and which device is in use, so that a
  game shows the right button. A device the engine does not know (a wheel,
  pedals) arrives as numbered axes and buttons, for a mod to give them a
  meaning. It depends on nothing below and can come earlier; before the game UI,
  so that menus work with a gamepad from the start. *You see:* walk, look, break
  and place with a gamepad, plugged in while the game runs
- Game UI, before the rest, since the mod manager below is built with it: the
  engine gives the pieces (text, images, buttons, and clicks and keys that go to
  the UI instead of the player), on desktop and web, through the Game API; games
  and mods build their menus, inventories and HUD with them, in their own style.
  The debug panel stays the engine's (ADR 0006). *You see:* a start menu, a
  pause menu and a hotbar, all made by the sandbox's own code
- Typing, keys and touch, with the game UI: text typed by the player (a chat, a
  sign, the name of a world), with accents, the input methods of other languages
  and the clipboard; actions given other keys by the player, kept between runs
  (ADR 0005 leaves room for it); and touch, so that a page can be played on a
  phone, with sticks and buttons drawn by the game. Its planner settles which
  part is the engine's and how a typed text reaches the tick. *You see:* name a
  world with an accent, move jump to another key, and walk around on a phone
- Pictures made while the game runs: a game or mod writes the pixels of a
  texture during play and shows it on the UI, on a face of a block or on an
  entity: a map in the hand, a banner, the skin a player chose. Such a picture
  can also be that of a mark ("Marks on surfaces", above), as in graffiti drawn
  by a player. Its planner settles the limits of size, number and pixels a tick,
  what is saved, and what a server sends to its clients. *You see:* a map in the
  hand that draws itself as you walk
- Several worlds: a menu made by the game lists the worlds of the player,
  creates, opens, copies, renames and deletes them, and exports one as a file to
  open on another computer, on desktop and web. Today a game names one save
  before its window opens (ADR 0032). What is of the player and not of a world,
  such as the keys, is kept apart. Its planner settles what a module may do to
  saves, since a mod must not be able to delete the player's worlds. *You see:*
  leave one world for another without closing the game, and open in the browser
  a world made on the desktop
- Several loaded areas: the loaded world is the union of the surroundings of
  many centres, not of one (ADR 0025 foresees it), so that a farm goes on
  working while the player is far away, a camera films elsewhere, and in phase 4
  each player has terrain around them. Portals and dimensions need it too. Its
  planner settles the limit of areas and of memory, how the work is shared among
  them, and which are only simulated and need no mesh. *You see:* two areas far
  apart on the debug map, and a machine that kept working in the one you left
- Dimensions: a game or mod declares worlds of their own beside the first, each
  with its name, seed, generation, sky and settings, and moves a player, an
  entity or a sound's place from one to another. Several are loaded at once,
  each with its own loaded areas, and the one the player goes to is loaded
  before they arrive, so that there is no loading screen. Seeing one through a
  portal of the other comes later. After several loaded areas. It touches the
  world, streaming, physics, sound, the module API and the save, whose regions
  gain the name of a dimension (ADR 0030), and it needs an ADR. Its planner
  settles how a call of the Game API says which dimension it means, what goes on
  in one where nobody is, and what becomes of one whose mod is gone. *You see:*
  step into a portal and be in another world, with another sky, then come back
  to find the first as it was left
- Several modules at once: a list of mods, their load order and dependencies
- Conflicts: what adds up, what has one owner, and the same result every time
  when two mods change the same block, or both bring stages of generation, whose
  order must be settled
- Changing what another mod declared: a mod gives another's biome or tree other
  blocks, hills, climate or density, or takes it away. Today it can only add
  biomes and trees of its own, and a name declared twice is an error (ADR 0049).
  Its planner settles whether this is a change to a named field or a whole new
  definition, who wins when two mods change the same one, what else may be changed
  so (blocks, sounds), and what becomes of a world's edits, since a changed biome
  is another terrain (ADR 0031)
- Mods that talk to each other
- Turning a mod on or off in an existing world, and what its blocks, state and
  settings become in the save
- Building templates: a group of blocks built in the game, kept as a file, and
  placed by a stage or by the game, turned and with some blocks swapped for
  others, so that a few pieces make many buildings. Its planner settles the
  format, with blocks by name (ADR 0004), and follows the rule for structures
  that cross the border of a chunk (ADR 0019)
- Region maps read by the game in its tick, also where no chunk is loaded: cars
  follow the streets their mod planned. Its planner settles what the game gets
  while a map is still being made, since the answer must not depend on the speed
  of the machine (ADR 0004)
- Limits: the calls and time of each mod, a mod that fails or never returns
  (ADR 0034), how long an old ABI version is supported (ADR 0033)
- Entities: kinds declared by mods (ADR 0012), stored, moved and drawn by the
  engine; then NPCs, many at once
- Entities among themselves: they push or stop one another, or pass through, as
  each kind declares; a ray and a box find the entities they meet, as they find
  blocks; and one rides another (a horse, a boat, a cart on rails), moving with
  it with no shake, its rider still looking around freely. Today `move_box`
  knows only blocks (ADR 0026). The engine finds who meets whom without
  comparing every pair; the game decides what follows. Its planner settles the
  order in which bodies move, which must be the same on every machine (ADR
  0004), the target in numbers for a crowd, standing on a body that moves, and
  what it shares with the voxel structures that move. *You see:* push through a
  herd, ride one of the animals, and cross a lake in a boat
- Animated models: an entity has a model with parts or a skeleton, and
  animations that the game starts, blends and stops (walk, turn the head,
  strike). Also what hangs on it: an item in a hand, also the player's own in
  first person, armour, and a name above the head. The engine draws many of them
  at once. Its planner settles the file format, which must be one that artists'
  tools write, how a hit finds a part of the body, and how a model says which of
  its parts can come off (used by the ragdolls below), since that is fixed by
  the format. *You see:* an animal that walks, looks at you and carries
  something
- Physical bodies with joints: bodies that turn, fall, roll and rest on the
  blocks, and joints that tie them together, with limits to how far each bends:
  debris, ropes, a hanging bridge, a door torn off. Today the engine moves only
  upright boxes, one at a time (ADR 0026), which stays the way players and most
  entities move. The voxel structures that move need the same base, so it is
  designed for both. A body is one of two kinds: for the eye only, worked out by
  each client, neither saved nor sent; or part of the simulation, moved in the
  tick, able to push others, and the same on every machine (ADR 0004), which
  costs much more. The first kind comes first. Its planner weighs a physics
  library against one of our own, by determinism on native and web, speed and
  collision with blocks, and settles the target in numbers, when a body at rest
  sleeps and what wakes it (a block broken under it), and bodies that reach a
  chunk that is not loaded. Probably more than one milestone. *You see:* blow up
  a wall and watch its pieces roll down the hill, and walk under a chain that
  swings
- Ragdolls with muscles: the skeleton of an animated model becomes bodies with
  joints, so that a character falls as the ground and the blow make it fall.
  Each joint may also have a muscle, which pulls it towards a pose with a
  strength the game sets at any moment: none is a limp body, full is the
  animation, and between them a character is hit in the arm and goes on walking.
  The engine gives the bodies, the muscles and the blend with the animation;
  when to fall, how to keep balance, what to grab or protect is the game's, so
  that behaviour like that of Euphoria, the system of GTA IV, can be a mod, with
  every value open to other mods. A part can also come off: the game names it,
  and the engine hides it on the character, breaks its joint and makes of it a
  body of its own, with the same shape and pose, limp or not (a severed arm, a
  robot's wheel, a broken statue). When that happens and what it does to the
  character are the game's. After animated models and physical bodies with
  joints. Its planner settles what closes the cut, a cap made with the model or
  one the engine works out, and whether a part that came off is only for the eye
  or belongs to the simulation, can be picked up and is saved. It also settles
  what a module reads and writes of a skeleton, in batches (poses, contacts,
  strengths), how a character gets up again into an animation, how many fall at
  once, and what a server decides when the fall matters to the game. *You see:*
  knock a character down a staircase, limp; then raise the strength on a slider
  and watch it try to hold its pose; then cut off an arm and watch it roll down
  alone
- Entities placed by generation: a stage says that a villager lives here or a
  car is parked there, and the engine hands it to the game once, not each time
  the chunk loads again. Its planner settles how a save remembers it, and what
  happens when the terrain is edited before the entity appears
- Paths found in bulk: the game asks for many at once, saying who goes where and
  how each kind moves (its size, its step, what it avoids); the engine finds
  them in jobs, and the answers arrive on a tick that does not depend on the
  speed of the machine (ADR 0004). Long ways can follow a network of the game's
  own, such as its streets. Its planner sets the target in numbers, and settles
  what becomes of a path when a block on it changes
- Each sound declares its own reach, 48 m by default: thunder carries hundreds of
  metres, a footstep a few. Today one constant in `hive-audio` sets it for every
  sound, and the fall of volume with distance depends on it
- Sounds that last: a game stops, moves, repeats and fades a sound it started,
  for an engine, a waterfall, the rain or music, and music is heard without a
  place in the world. Today a sound is played once and cannot be reached again
  (ADR 0027). Long ones need a compressed format, decoded as they play, and
  larger files go to Git LFS (ADR 0017). Its planner settles how a sound is
  named across the module boundary, and what a sound does whose source leaves
  the loaded world. *You hear:* music that fades as you enter a cave, and a
  machine that hums as it moves
- Showcases of scale that set the targets: a full stadium (a crowd driven in
  batches, not one call per NPC) and an orchestra of NPCs (notes that start at an
  exact time, not at the next tick)
- The sandbox split into mods, as the base game
- Weather as an example mod, not a part of the engine: it keeps whether it rains
  and when lightning strikes, and uses sounds with their own reach (thunder), the
  sky and light, and the short-lived effects of phase 3
- A mod manager inside the game, on desktop and web: turn mods on and off, set
  their values, resolve dependencies and load order, and show conflicts before a
  world opens (two mods that both want the camera: choose one). Each mod
  declares what it uses, so the engine knows without guessing
- The list of mods and their versions kept with the world, so that it opens the
  same on another computer, and exported as a game to share
- Resource packs and languages: a pack of files alone replaces the textures,
  sounds and models of the game and of its mods, by name, chosen by the player
  and their order too; and every text of a game or mod is a key with a
  translation for each language, which mods and packs may add to. A pack is the
  player's: it changes what is seen and heard, never the simulation (ADR 0004).
  Its planner settles a pack whose textures have another size than the game's
  (ADR 0016), what shows where a translation is missing, plurals and the order
  of words, and the letters that the fonts of the UI must have. *You see:*
  change the look of the blocks and the language of the menus without closing
  the game
- Mods of data only (a block with its texture and properties, no code), the first
  step for people who do not program; a simpler language or a visual editor may
  come later

*You see:* the base game with its mods in the manager; turn one off and play
without it, and add one that somebody else wrote.

## Phase 4 — Multiplayer (sketch; planned when phase 1 is done)

Built on the rules of ADR 0004, followed since M0.

- Headless dedicated server
- Transports: WebSocket or WebTransport on the web, UDP-based on native
- Connection: protocol version, block name table, seed
- Replication: player changes over seed-generated terrain, chunk diffs, for the
  loaded area of each player ("Several loaded areas", above)
- Mods from the server: a client that joins learns which mods, versions and
  packs the server runs, and gets those it lacks, which the sandbox of the
  modules makes safer to run (ADR 0003). Its planner settles which part of a mod
  runs on the client and which only on the server, the limits of size, how a
  download is checked and kept, and what the player is asked first
- Accounts and permissions: the server knows who a player is from one visit to
  the next, on desktop and web, and the game or a mod decides what each may do;
  the engine applies no rule of its own. Its planner settles where an identity
  comes from, without making every game depend on a service of ours
- Client-side prediction and reconciliation for the player
- Interpolation of other players and entities

*You see:* two windows, one on desktop and one in a browser, editing the
same world, each seeing the other's changes.

Later phases (portals across dimensions, voxel structures that move, virtual
reality, tools, cancelling the echo of speakers in the microphone, ADR 0029) are
added when phase 1 is done.
