# 0025. Chunks stream in a sphere, each on its own

Status: Accepted
Date: 2026-12-23

Supersedes 0021.

## Context

ADR 0021 streams whole columns of a fixed range of heights around a centre. The
roadmap wants no limit on height or depth. ADR 0021 rejected loading each chunk
on its own because "is the ground here?" had no simple answer, for a terrain 4
chunks high; without a range of heights a column has no end, so it cannot be the
unit any more.

At view distance 12 the engine would generate the 9200 chunks within 13 of the
centre and hold up to 11 500, those within 14 (measured with the generator,
sandbox terrain): 5000 to 11 500 of them all rock, about 1000 of
mixed blocks, the rest air. At 64 KiB a chunk that is 370 MB at the surface and
720 MB deep down, against at most about 150 MB in today's four layers.

## Decision

These decisions of ADR 0021 stay: the engine generates, and the game calls
`World::stream` every tick with a `WorldGenDef` (blocks included) and an area,
plain data that is only recorded; a generated chunk replaces the whole chunk
that was there, and one equal to it is no change; `hive` depends on
`hive-worldgen` in every build, the headless one included; generated chunks
arrive at the start of a tick, so *what* a chunk holds depends only on the
definition and *when* it arrives depends on the machine; a different definition
regenerates everything from the centre and discards edits;
`Runner::finish_loading` waits; a world that never calls `stream` is loaded
everywhere. The unit and the shape change:

```rust
world.stream(&WorldGenDef { .. }, &StreamArea { center, radius })?;
```

- **The unit is the chunk.** The engine loads the chunks within `radius + 1`
  chunks of the centre's, in a straight line in all three axes, nearest first,
  and unloads those beyond `radius + 2`. Every chunk within `radius` then has
  its six neighbours; one past the edge of the world counts as loaded. `radius`
  is at most 16, the largest measured.
- **Loaded** is a property of one chunk: its blocks, air included, are what the
  world holds there. `World::is_loaded(pos)` asks it. It says nothing of the
  chunks above or below. Reading a chunk that is not loaded gives air, writing
  to it is refused, and a ray ends at it (ADR 0022).
- **Edits are kept** per chunk: one the game wrote to stays in memory when it
  leaves and comes back with its edits.
- **A chunk written whole with a single block is stored as that block**, not as
  64 KiB. The first different block written by position expands it, and writes
  by position never compact it back. This is inside `hive-world` (contract 1),
  and the memory above depends on it: about 65 MB for the 1000 mixed chunks.

## Consequences

- Solid ground however deep, air however high.
- More jobs wait in ADR 0020's queue than its "few": up to 256, one a chunk
  instead of one a column. Those wholly above or below the terrain's range of
  heights are far cheaper than the rest, but a change of mind can cost up to
  about 30 ms of work, which the web, with no threads, spreads over several
  frames.
- **M9** asks `is_loaded` for each chunk a body touches and does not move it
  into one that is not. **M11** saves and loads by chunk, never by column.
- **Sunlight.** No loaded chunk tells whether the sky is above it: the chunks
  above may be missing. M8b offers nothing in its place and nothing may assume
  it. Phase 3 decides, and has two sources to build on: the generator, which
  knows the terrain's height at any (x, z), and the kept edits.
- High above the ground, the terrain leaves the view from its edges inwards.
- Terrain in which most chunks are mixed (caves) brings back hundreds of MB,
  until palette compression (phase 2). At radius 16 the worst case, every chunk
  mixed, is 1.5 GiB.
- Kept edits still have no limit until M11.
- **Portals and several players** need several centres: the loaded set becomes a
  union of spheres, an additive change, as in ADR 0021.

## Alternatives considered

- **A cylinder, with a vertical radius:** lets a game trade height for memory,
  but at equal reach it holds half as many chunks again (17 800), and
  single-block chunks already make the memory small.
- **An ellipsoid:** the same trade with two numbers to choose; a vertical radius
  can still be added.
- **Columns of a moving range of heights:** keeps ADR 0021's unit, but moving up
  or down changes every column, and "loaded" needs the range anyway.
- **Palette compression now:** also shrinks mixed chunks, but is a milestone of
  its own (phase 2) and slows each read of a block.
