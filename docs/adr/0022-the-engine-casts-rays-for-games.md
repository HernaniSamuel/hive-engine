# 0022. The engine casts rays; a game names its target in `Frame`

Status: Accepted
Date: 2026-12-23

## Context

From M8 a player breaks and places blocks, so a game must find the block the
player looks at. The same search serves reverb (M10) and later AI and tools. It
belongs in the engine: ADR 0003 keeps hot paths out of game modules, and ADR
0004 (rules 8 and 9) wants physics to be a function of state and input that a
headless server runs too.

The targeted block is also outlined on screen. The view turns on the frame the
mouse moves, ahead of the tick (ADR 0009), so an outline found in `tick` would
trail the crosshair by up to 33 ms at 30 Hz. `present`, which knows the view,
receives no world (ADR 0013).

## Decision

**`hive-physics`** (layer 2) has a pure function that walks a ray block by
block and gives the first block that is not air. A game calls it in `tick` as
`World::raycast(&Ray) -> Option<RayHit>`: the ray is an origin, a direction and
a reach; the hit is the block, its distance and the block the ray crossed just
before it, which is where a new block goes. A ray stops, with no hit, at the
first chunk that is not loaded, since what is behind is unknown.
`hive` depends on `hive-physics` in every build, the headless one included.

**The outline is found by the engine, each frame.** A game sets
`Frame::target` (a reach and a color), and the client casts that ray from the
frame's camera and outlines the block it hits. `Frame::crosshair` (a color)
asks for a small cross in the middle of the picture. Both are presentation:
what a click changes is decided by the game's own raycast in `tick`.

## Consequences

- The outline follows the mouse with no delay, `present` still receives no
  world, and nothing but plain data crosses the API.
- While the camera moves, the picture is interpolated and the tick is not, so
  the block broken can differ from the one outlined by up to a tick of
  movement. Standing still they agree.
- A game cannot outline something other than what the middle of the picture
  shows. The renderer draws any list of boxes, so a field for that can be added.
- Every block that is not air stops a ray. When a game needs otherwise
  (water), that becomes a block property (ADR 0012).
- One ray per call: a batch call is added when a game needs many, as ADR 0013
  says of block reads.
- **Larger worlds:** rays take `Vec3` world positions, as ADR 0010 sets, and
  walk in `f64` from the block of the origin, so only the entry point changes
  when positions gain a chunk part or blocks become `i64` (M8b). "Loaded" is
  asked per chunk, not per column, so vertical streaming fits.
- **Portals:** a ray belongs to one world. Passing through a portal is a second
  ray in the other world, from the caller, so nothing here prevents it.

## Alternatives considered

- **The game casts in `tick` and hands boxes to `Frame`:** outlines anything,
  but trails the view by up to a tick.
- **`present` receives the world read-only:** precise and flexible, but it
  reopens ADR 0013 and adds calls across the module boundary every frame.
- **The game walks the ray with `World::block`:** no new API, but every game
  writes the same subtle code, and each block is a call across the boundary.
- **A raycast against the drawn meshes, or read back from the GPU:** a server
  has neither.
