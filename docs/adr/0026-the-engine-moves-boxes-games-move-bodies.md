# 0026. The engine moves boxes through the world; games decide the motion

Status: Accepted
Date: 2026-12-23

## Context

M9 brings a player that walks, jumps and falls. ADR 0004 wants movement to be a
function of state and input that client and server both run, ADR 0003 keeps hot
paths out of game modules, and the roadmap moves the sandbox's walking into such
a module at M12. ADR 0025 says a body never moves into a chunk that is not
loaded.

Positions are `f32` (ADR 0010). A box pushed against a wall and rounded to `f32`
can end up slightly inside it, and then falls through or sticks. The usual cure,
a small gap or tolerance, has to grow with the distance from the origin.

## Decision

**The engine offers one operation**, a pure function in `hive-physics` (layer 2)
that games call in `tick` as `World::move_box(&BoxMove) -> Moved`. It takes an
upright box (the middle of its base, its size) and the motion wanted, and gives
where the box ends, on which axes it was stopped, and whether it stands on a
block. Gravity, jumping, speeds and the body's state belong to the game, as a
pure function of its own that calls `move_box`.

- **Axis by axis:** y, then x, then z, each swept through every layer of blocks
  it enters, so no speed skips a block. Motion along the free axes continues,
  which is what makes a body slide along walls.
- **Exact, with no tolerance.** The edges of a box are computed in `f64` from its
  `f32` position and size, by one function. Touching is not overlapping. A
  stopped box gets the `f32` position nearest the block that is not inside it. So
  a box that starts free always ends free. This holds for positions up to 2^45
  blocks from the origin on each axis and sizes from 1/16 of a block, where the
  two edges are always distinct in `f64`; anything beyond is refused.
- **Every block that is not air is solid**, and so is every chunk that is not
  loaded.
- **A box that does not start free does not move:** it overlaps a block, or
  overlaps a chunk that is not loaded. The result says which, and the game
  decides what to do.

**Collision boxes are the engine's to draw**, as a debug setting: it remembers
the boxes the last tick moved, and the blocks that stopped them, and draws each
box interpolated between ticks. A game does nothing for it.

## Consequences

- Any game can move players, animals or dropped items, each by its own rules.
- The result depends only on the blocks, the loaded chunks and the request, and
  uses only math that IEEE 754 makes exact, so client and server agree on it. A
  game that turns a view into a direction with `sin` and `cos` may differ in the
  last bits between platforms, which reconciliation (phase 4) corrects.
- Near a corner the axis order shows: the box takes an L-shaped path instead of
  the straight line, by at most one tick of motion.
- Climbing a step without jumping, blocks that are not full cubes, and blocks
  that do not stop a body (water) are additions to this operation or to the block
  properties (ADR 0012).
- **Larger worlds:** blocks are walked in `i64`, and `f32` enters only where a
  position becomes edges and back. Positions with a chunk part (ADR 0010) change
  those two places. Until then a body far away never enters a block, but its
  speed is wrong: a motion is rounded to the spacing of `f32`, and one under half
  of it does nothing. At 4.5 m/s and 30 ticks a second walking stops altogether
  about 4 million blocks out, and at 240 ticks a second about 500 000.
- **Portals:** a move belongs to one world, as a ray does (ADR 0022). A body
  halfway through a portal needs a rule of its own, on top of this operation.
- One call per box: a batch call can be added when a game has many bodies.

## Alternatives considered

- **A character controller in the engine (walk, jump, gravity):** less code in
  each game, but it fixes one way of moving, and the roadmap has walking in the
  game's module.
- **The game collides by reading blocks:** no new API, but every game writes the
  same subtle code, and each block is a call across the module boundary.
- **Sweeping all axes at once and sliding on what is left:** follows the straight
  line, but needs several passes and rules for ties at edges and corners, for a
  difference under one tick of motion.
- **A gap or tolerance around the box:** simpler rounding, but any fixed value is
  too small far from the origin or visible near it.
- **`f64` or chunk-relative positions now:** wider reach, but the camera and
  drawing need the same change, which is the ADR that ADR 0010 announces.
