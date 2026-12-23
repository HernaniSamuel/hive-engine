# Plan: M9 Player

Status: Approved
ADRs: 0026 (builds on 0004, 0010, 0013, 0022, 0025)
Implementer model: sonnet
Base: 11f6d779904e224bc46fcf5072657992e7d91224
Goal: walk and jump on the terrain without falling through, with AABB collision, gravity and movement that is a pure function of state and input.

You see:
- `cargo run -p sandbox` opens on the terrain and, once the ground below has
  loaded, puts you on it. W/A/S/D walk, Space jumps (held, it keeps jumping, which
  climbs the hills), Left Shift runs. Steps of one block need a jump.
- G switches between walking and flying. Flying leaves the body behind, standing
  where it was; G again brings it to the camera.
- The panel's `physics` group has `collision boxes`: the body's box in yellow and
  the blocks that stop it in red. Fly away from the body to see it from outside.
- Sliders for walking speed (`sandbox:walk_speed`), jump height
  (`sandbox:jump_height`) and gravity (`sandbox:gravity`). `sandbox:speed` stays the
  flying speed.
- Scene for the agents: the new `collision`. Of the others only `panel` and
  `streaming` change, by the new sliders and settings group on the panel.

Done when:
- The gate passes; the reference images are unchanged.
- 100 000 random moves in random worlds never leave a free box overlapping a
  block, also near 10^5 and 10^7 blocks from the origin (test).
- One minute of scripted walking, running and jumping over the default terrain, at
  view distance 4 and with `Runner::finish_loading` after every tick, so that it is
  the same on every machine: at every tick the box is free and not held, the path
  is at least 150 m long and at least 10 jumps end higher than they began (test, in
  the sandbox).
- `cargo bench -p hive-physics`: `move_box/walk` and `move_box/fall` under 5 µs
  each on the development machine (M8's limit for a ray).
- Manual, by the owner, on desktop and in a browser: walk, run and jump over
  hills; walk along walls and into corners; dig a tunnel and walk in it; stand on
  a block and break it; build a pillar by jumping and placing below; move a
  terrain slider while walking; see the boxes.

Out of scope:
- Climbing a step without jumping (the owner chose jumping only), third-person
  camera, crouching, swimming, fall damage: no milestone yet.
- Blocks that are not full cubes or do not stop a body: the milestone that adds
  the first one (water: phase 3).
- Collision between bodies: phase 4, with other players.
- Positions beyond `f32` precision: the ADR that ADR 0010 announces.
- Footsteps: M10. Saving where the player is: M11.
- Ctrl+W closing the tab while flying fast on the web: issue 26. Running uses
  Left Shift, so walking does not have the problem.

Defaults taken without asking:
- Body 0.6 × 1.8 × 0.6 m, eyes at 1.62 m.
- Walking 4.5 m/s (slider 1 to 20), running 1.5 times that; jump 1.25 m (0 to
  10); gravity 32 m/s² (1 to 100), stronger than real so that jumps feel short;
  falling at most 60 m/s. Horizontal acceleration 60 m/s² on the ground, 15 in
  the air.
- `--world shapes`, `--record`, `--benchmark` and every screenshot start flying,
  as today.
- Holding Space jumps again on landing. A press in the air is not remembered.
- Editing works while walking, with the same reach (8 m).
- No metric of its own: a move happens inside a tick, which `sim` times, and has
  a benchmark, as the raycast does.

## Design

**`hive-physics`, `boxes.rs`** (layer 2). No state.

```rust
pub struct BoxMove {
    pub position: Vec3, // the middle of the base, each axis within ±2^45
    pub size: Vec3,     // full extents, each from 1/16 to 16
    pub motion: Vec3,   // each axis is cut to ±1024
}
pub struct Moved {
    pub position: Vec3,
    pub stopped_x: bool,
    pub stopped_y: bool,
    pub stopped_z: bool,
    pub on_ground: bool,
    pub start: MoveStart,
}
pub enum MoveStart { Free, InsideBlock, NotLoaded, Invalid }

pub fn move_box(world: &World, loaded: impl Fn(ChunkPos) -> bool,
                request: &BoxMove, contacts: &mut Vec<WorldPos>) -> Moved;
```

*Edges.* One function gives the two edges of an axis in `f64`: `p - s / 2` and
`p + s / 2` for x and z, `p` and `p + s` for y, with `p` and `s` widened from
`f32` first. The blocks a span overlaps go from `floor(min)` to `ceil(max) - 1`,
so touching a plane is not overlapping.

Within the limits above the two edges always differ (`f64` steps by at most 2^-7
at 2^45), so a span always overlaps at least one block.

*Start.* `Invalid`: a position, size or motion that is not finite, or a position or
size out of range. Else `NotLoaded` if any chunk it
overlaps is not loaded, else `InsideBlock` if any block it overlaps is not air.
In these three the position comes back as given, every flag is false and
`contacts` gets nothing.

*Each axis*, y, then x, then z, from where the one before left the box:
1. The candidate is `(f64(p) + motion)` rounded to the nearest `f32`. If it is
   `p`, the axis is done and not stopped.
2. The leading edge goes from its value at `p` to its value at the candidate. The
   layers entered are, going up, `ceil(from)` to `ceil(to) - 1`, and going down,
   `floor(from) - 1` to `floor(to)`, nearest first. In each layer the blocks
   within the box's spans on the other two axes are looked at.
3. The first layer with a block that is not air or a chunk that is not loaded
   stops the box. All blocks of that layer that are not
   air are appended to `contacts`. The new position is the one that puts the edge
   on that layer's near plane, rounded to `f32`; while its edge, by the function
   above, is past the plane, it takes the next `f32` back towards `p`; it never
   goes back past `p`.
4. With no such layer the candidate is the new position.

*Ground.* `on_ground` is true when `motion.y <= 0`, the bottom edge of the final
box is exactly on a plane between blocks, and a block under the final box, in the
layer that touches it, is not air. A chunk that is not loaded stops a box but is
not ground. Feet stopped by a block are exactly on its top wherever `f32` holds
whole numbers (up to 2^24), so this needs no tolerance.

Only `+ - /`, `floor`, `ceil` and conversions are used, on scalars (ADR 0010).
The last chunk looked up is kept, as in the raycast.

**`hive`** (headless too). `World::move_box(&mut self, &BoxMove) -> Moved`, with
the types re-exported. `&mut` because the world keeps, for the debug view, a list
of the moves of the latest tick (`from`, `to`, `size`; not the `Invalid` ones)
and the contacts. `Simulation::step` clears both before `Game::tick` and keeps
their allocation. They are `pub(crate)`.

**`hive`, `client/bodies.rs`.** `PhysicsSettings { collision_boxes: bool }`, off by
default, is a fourth settings group, `physics`, held by the app next to `chunks`.
It is not `hive-physics`'s, since what it changes is drawing. When on, each move
becomes a `SceneBox` at `from.lerp(to, alpha)`, yellow (1, 0.8, 0), and each contact
one around its block, red (1, 0, 0), all grown by the 0.002 of `target.rs`, before
the target's box. `alpha` is the clock's, through a `pub(crate)` method of `Runner`.
A game that interpolates its camera the same way sees no trembling. Window and
screenshots share the function; `Screenshot` gains `collision_boxes: bool`.

**Sandbox, `player.rs`.** The movement:

```rust
struct Body { position: Vec3, velocity: Vec3, on_ground: bool }
struct Stride { direction: Vec2, run: bool, jump: bool } // world x and z, length at most 1
struct Gait { walk_speed: f32, jump_height: f32, gravity: f32 }
fn walk(body: Body, stride: Stride, gait: Gait, dt: f32, world: &mut World) -> Body
```

- Horizontal velocity moves in a straight line towards `direction * speed`, by at
  most acceleration × `dt`, on the ground or in the air as the body was at the
  start of the tick. Its motion is the new velocity × `dt`.
- A jump, on the ground only, sets the vertical velocity `v` to
  `sqrt(2 * gravity * jump_height)`. The vertical motion is
  `v * dt - gravity * dt² / 2`, then `v` falls by `gravity * dt`; both are limited
  to 60 m/s downwards. This is the exact parabola, so the height of a jump does
  not depend on the tick rate, only on how close a tick comes to its top.
- The velocity of a stopped axis becomes 0.
- `NotLoaded`: the body stays, with velocity 0. `InsideBlock` (a slider moved the
  terrain over it): it goes up to the next whole height, `floor(y) + 1`, with
  velocity 0, one block a tick until it is free. `Invalid` cannot happen and is a
  `debug_assert`.

**Sandbox, modes** (`main.rs`). `Flying`, `Landing` and `Walking`, with
`body: Option<Body>`. `Sandbox::new` is `Flying` with no body, as the scenes and
tests expect; the window's terrain adds `.landing()`.

- *Landing*: the camera waits at the start view. Each tick casts four rays with
  `World::raycast` straight down, with a reach of 1024, from the camera's height at
  the four corners of a body centred on it, which cover every column the body is
  over. A ray ends without a hit where the world is not loaded, so landing waits
  until all four hit. The body is put on the highest block hit, at the camera's x
  and z, the pitch becomes 0 and the mode `Walking`; the camera cuts there (no
  interpolation). The body is free unless a slider raised the ground over the start
  view, and then `walk` lifts it out. The mouse turns the view
  meanwhile; the movement keys do nothing.
- *Walking*: the mouse turns first, then `walk` runs, with the direction from the
  yaw alone. The camera is at the eyes. Space and Left Shift are the actions `up`
  and `down` that flying uses.
- *Flying*: the keys fly the camera. A body, if there is one, keeps getting `walk`
  with no direction and no jump, so it stands, falls if its ground is broken, and
  the debug view shows it.
- *G* (`sandbox:walk`), ignored while a flight plays: from `Walking` or `Landing` to
  `Flying`, the camera where it is. From `Flying` to `Walking`, with a new body at
  rest whose eyes are at the camera, moved to fit: x and z are clamped to 0.301 to
  0.699 of the camera's cell, so the body is within one column, and its feet take
  the first height whose cells are all air (`World::block`) among: the camera's
  minus 1.62, the floor of the cell below the camera's, the floor of the camera's
  cell. If none is free it takes the first, and `walk` lifts it out. The camera
  goes to the eyes by the usual interpolation, not by a cut.
- When F starts a flight the mode becomes `Flying`, so the player flies when it
  stops. An F that starts none (`--world shapes` has no flight) changes nothing.
- The terrain streams around the camera in every mode, so a body left far behind
  is held by `NotLoaded` until the camera returns.

*Placing* (`editing.rs`): walking, a block is refused if its cell overlaps the
body's box (edges in `f64`, as in the engine). Flying, the rule stays the camera's
cell.

*Scene `collision`*: the shapes world, flying, with a body put on the fourth step
of the stairs at (9.0, 5.0, 7.5) and pushed towards +X against the fifth by a fixed
`Stride` (a field only the scene sets), the camera at about (4.5, 10, 17) looking at
(9.5, 5.5, 7.5), beyond the 8 m reach so that no target is outlined, collision boxes
on, chunk borders off. The implementer adjusts the
camera by looking at the picture.

Web: the same code. Larger scales and portals: see ADR 0026.

Dependencies: none.

## 1. feat(physics): move boxes through the world
- Status: done
- Changes: `hive-physics` (`boxes.rs`, crate docs, benchmark); ARCHITECTURE.md,
  "Where to start reading".
- Tests: falling onto a floor lands exactly on it and is `on_ground`; walls on both
  sides of x and z, also at negative positions and at chunk borders; sliding along
  a wall; a ceiling; a gap exactly as wide or as high as the box lets it in; a floor
  one block thick stops a fall of 1024 blocks; an edge of the floor stops a box
  whose middle is past it; walking off it clears `on_ground`; a chunk not loaded
  stops a box, and one it starts in holds it; `InsideBlock` and every `Invalid`; boxes
  at ±2^45 with the smallest size are `InsideBlock` in rock and `Free` in air; at
  2^30, where `f32` steps by 128, a motion of 512 is stopped by rock; contacts are the blocks that stopped it.
  The random moves of "Done when", with a fixed seed and a brute-force check
  written apart from the code: free at the end, never farther than asked on any axis,
  and short of it only where an axis is stopped.
- Benchmarks: `move_box/walk`, a player's box across the corner of eight chunks,
  stopped by the floor and a wall; `move_box/fall`, 2 m of free fall.
- Decisions:
  - The limits are private constants of `boxes.rs` (2^45, 1/16, 16, 1024), all
    inclusive: the values of the design, and no caller needs them yet.
  - A position within 2^45 stays within it without a check: near there `f32`
    steps by millions, far more than twice the longest motion.
  - The chunk cache holds a `Read` enum (not loaded, or the chunk if the world
    has one), since clippy refuses `Option<Option<_>>`. `loaded` is asked again
    when a box goes back to a chunk it left: only the last one is kept.
  - In the layer that stops an axis, a chunk not loaded stops the box and the
    blocks of the loaded ones are still contacts. No block is a contact twice in
    one move: a stopped axis leaves the box outside that layer.
  - `Moved` carries `allow(clippy::struct_excessive_bools)`: its four flags are
    the design's. `sweep` and `against` allow `float_cmp`: they compare `f32`
    positions that are either the same or not.
  - "Never farther than asked" is tested against the target as `f32` holds it,
    `(f64(p) + motion) as f32`: rounding to the nearest, as the design says, can
    pass `p + motion` by half a step of `f32`, half a block at 10^7.
  - The random test also has one chunk not loaded per world and checks the
    space swept by each axis, not only where the box ends, so that skipping a
    block fails it. Its five centres are 0, ±10^5 and ±10^7 (all chunk
    corners), 20 000 moves each, with the box respawned every 32 moves.
  - `move_box/walk` moves 1 m on x, faster than a tick of walking, so that one
    box both straddles the eight chunks and reaches the wall. It slides on z.
  - The description of `hive-physics` in `Cargo.toml` names boxes too.

## 2. feat(hive): let games move boxes
- Status: done
- Changes: `hive` (`world.rs`, `simulation.rs`, `lib.rs`); ARCHITECTURE.md,
  "Simulation and presentation" (`World::move_box`).
- Tests: in a streamed world a box stops at a chunk that is not loaded; the moves
  and contacts are those of the latest tick only; it builds without `client`. Until
  step 3 reads the two lists they carry an `allow(dead_code)`, which step 3 narrows
  to builds without `client`, as the other accessors of `World` do.
- Decisions:
  - A move is kept as `MoveRecord { from, to, size }` in `world.rs`, read by
    `World::moves` and `World::contacts`: `Moved` is what the game gets and has
    neither the start nor the size.
  - A move that starts in a block or in a chunk not loaded is recorded, with
    `to` equal to `from`: only `Invalid` ones are left out, as the design says,
    and a body that is held should still be seen.
  - Contacts are not deduplicated between the moves of a tick: a block that
    stopped two boxes is there twice and is drawn twice in the same place.
  - The `allow(dead_code)` is on `MoveRecord` too, whose fields only the tests
    read until step 3.
  - `Simulation::step` clears the lists right before `Game::tick`, so they
    outlive the tick for the frames drawn until the next one.

## 3. feat(hive): show collision boxes
- Status: done
- Look at: the scenes `panel` and `streaming`, whose panel gains a group (and in
  step 4 three sliders).
- Changes: `hive` (`client/bodies.rs`, `app.rs`, `screenshot.rs`, `Runner`), the
  sandbox's `Screenshot` literal; ARCHITECTURE.md, the paragraphs on settings and
  screenshots.
- Tests: a box is drawn at `alpha` between its ends; nothing is drawn with the
  setting off; a screenshot of a test game with it on has yellow and red pixels, and
  with it off is the picture without the call.
- Decisions:
  - One function, `outline_boxes` in `client/bodies.rs`, fills the frame's whole
    list of boxes (moves, contacts, then the target's), so the order is written
    once for the window and `screenshot`. The list is kept for its allocation.
  - `target.rs` gained `outline` and `outline_block`, which grow by its margin,
    used by the target's box and by `bodies.rs`: one margin, one place.
  - `physics` is last in the panel's list, after `frame`: it is the fourth group.
  - In the `panel` and `streaming` scenes the panel is cut above the new group
    (it scrolls), so neither picture shows it, unlike what "You see" expects.
  - `App::outline_boxes` and `screenshot.rs`'s `render_settings` exist to keep
    the two long functions under clippy's line limit.
  - The sandbox states `collision_boxes: false` for every scene; step 5 turns it
    on for its own.
  - The screenshot test drops a box every tick from the same place: with
    `alpha` 0 it is drawn where the move started, clear of the floor, and the
    floor is blue, apart from both line colors.

## 4. feat(sandbox): walk on the terrain
- Status: done
- Changes: sandbox (`player.rs`, `main.rs`, `editing.rs`); README; ARCHITECTURE.md,
  the sandbox's entry.
- Tests: `walk` gives the same body for the same arguments; a jump reaches 1.25 m
  within 0.02 at 30 and 240 Hz, clears one block and not two; walking speed is
  reached and kept; the minute of walking of "Done when"; landing puts the body on
  the ground; G in the open, beside a wall, in a tunnel two blocks high and inside
  rock; a body in flight mode falls when its ground is broken; terrain raised over
  the body lifts it out; a block cannot be placed in the body, and can below it in
  a jump; a flight played while walking ends flying.
- Decisions:
  - `player.rs` holds what only needs the body and the world (`walk`, `land`,
    `fit`, `overlaps`, the body's constants and slider ranges); `main.rs` holds
    the modes, the camera and reading the keys, as the design places them.
  - The three sliders are declared after `sandbox:sensitivity`, so before the
    terrain's. Parameters are read by one loop, `Sandbox::read_params`, which
    also keeps `tick` under clippy's line limit.
  - A jump is `down` or `pressed` of `up`, so a tap shorter than a tick jumps;
    one in the air does nothing and is not remembered.
  - `wish_direction` was split: `planar_wish` (W/S and A/D, not normalized) is
    shared with walking, which passes the yaw alone and normalizes x and z, so
    Space does not shorten the direction.
  - G toggles before the tick's mode acts, so the body it makes walks, with the
    keys held, on that same tick. `Landing` does not walk on the tick that
    lands. The tick that starts a flight ignores G.
  - On the tick a landing succeeds the pitch is set after the mouse has turned
    it, so it is exactly 0.
  - `Editing` takes the body as `Option<Vec3>`, its feet, `Some` only while
    walking: flying with a body left behind keeps the camera's cell rule, and
    can bury that body, which `walk` then lifts.
  - `fit` checks the cells the body's box really overlaps (`cells`, edges in
    `f64`, which `overlaps` also uses), not the column assumed from the 0.301
    margin: far from the origin `f32` can lose the margin.
  - On flat ground at rest a tick's fall can round to nothing where `f32` is
    coarse (small gravity, high tick rate): the engine still says `on_ground`,
    and the speed builds until a move reaches the floor and is zeroed. Nothing
    special is done for it.
  - A landing never happens where the ground is farther below the camera than
    what is loaded or than the 1024 of a ray (tall amplitude at a short view
    distance): the camera waits, and G flies.
  - Tests of the body run the sandbox inside a test game, `Built`, which writes
    its own blocks in the shapes world (a `World` exists only inside a tick),
    so they go through the game's modes and keys.
  - The minute of walking holds W, jumps in spells of 3 s and runs in spells of
    5 s, turns 0.7 rad after a tick that moved under 0.02 m and 1.7 rad every
    10 s. Measured: 255 m and 18 jumps that ended higher.

## 5. feat(sandbox): add the collision scene
- Status: done
- Changes: sandbox (`main.rs`); the list of scenes in CLAUDE.md and ARCHITECTURE.md.
- Tests: the scene has the yellow box and red blocks; the picture is opened and
  looked at.
- Decisions:
  - The fixed `Stride` is the field `Sandbox::push`, which `stand` always
    passes to `walk`: it is `Stride::default()` but in the scene, so `stand`
    needs no case for it. `Sandbox::colliding` sets it with the body and the
    camera, as `overlooking_mountains` does for `mountains`.
  - The camera moved from about (4.5, 10, 17) looking at (9.5, 5.5, 7.5) to
    (5, 9.5, 15) looking at (10.5, 4.8, 7.5): the box is larger and the
    crosshair no longer covers it. The stairs are still beyond the reach.
  - Two tests: one without a GPU, that the body ends against the fifth step,
    and one that looks for the line colors at a point of each of the three
    boxes, since brick is red too and a count of red pixels would be weak.
  - The scene `collision` is the one scene with a body, so
    `only_the_window_of_the_terrain_starts_landing` checks only that it flies.
