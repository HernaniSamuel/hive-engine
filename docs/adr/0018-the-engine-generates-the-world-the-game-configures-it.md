# 0018. The engine generates the world; the game configures it

Status: Superseded by 0021
Date: 2026-12-22

## Context

M6 creates `hive-worldgen`. A generator must know which blocks to place, and
the engine has no blocks of its own (ADR 0012), so the game takes part. The
noise is tuned with sliders, which reach a game on a tick (ADR 0007), so the
configuration changes while the game runs. From M7 the engine loads chunks
around the camera; in multiplayer, clients generate terrain themselves
(ADR 0004, rule 6). ADR 0003 allows no callbacks and wants few calls.

Generation runs in the simulation, so it has no clock and must do the same
work on every machine. There are no threads before `hive-jobs` (M7). A
prototype measured about 0.35 s to generate and mesh 1024 chunks on one
thread in a release build: too long for one tick.

## Decision

The engine generates chunks; the game says how, as plain data, in `tick`:

```rust
world.generate(&WorldGenDef { seed, terrain: TerrainDef { .. } }, area)?;
```

`WorldGenDef` holds the seed and each engine stage's settings, blocks
included. `ChunkArea` is a box of chunks. The call replaces the previous
request and only records it: after each `Game::tick`, `Simulation` generates
the next `CHUNKS_PER_TICK` (64) chunks, columns nearest to the area's centre
first, until the area is done. Repeating the current request does nothing; a
different one starts again from the centre. A generated chunk replaces the
whole chunk that was there, edits included, and one equal to it is not a
change (its version stays).

`hive` therefore depends on `hive-worldgen` in every build, the headless one
included: a server generates too. This adds one crate to the list ADR 0013
led the `headless` gate to allow; `hive-worldgen` depends on `hive-world`
alone.

## Consequences

- M7 can choose the chunks itself and move the work to jobs, using the same
  definition and without calling the game per chunk.
- A slider refreshes the terrain as a wave, 16 ticks for 1024 chunks, and old
  and new terrain meet at its edge meanwhile. While a slider is being dragged,
  every change starts again, so only the centre follows it and the rest waits
  until it rests; the owner chose this over a freeze at each step. The time in seconds depends on
  the tick rate.
- The state after a given tick is the same on every machine.
- Regenerating discards edits in the area. Keeping them apart is for the
  milestones that need it: M8 (editing) and M11 (saves).
- A game can only tune the engine's stages until it can declare its own
  (after M12).
- Dimensions stay possible: the generator belongs to a `World`, not to the
  engine as a whole, so several worlds can each have one.

## Alternatives considered

- **The game writes generated blocks with `set_blocks`:** full freedom, but
  streaming would call the game for every chunk, across the module boundary
  from M12.
- **The generator declared once in `init`:** cannot follow the sliders.
- **The whole area in one tick:** simplest, but it freezes the window at
  every step of a slider.
- **A time budget per tick:** adapts to the machine, but the world after a
  tick would depend on its speed, against ADR 0004.
