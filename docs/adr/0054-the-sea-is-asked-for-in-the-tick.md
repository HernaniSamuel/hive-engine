# 0054. The sea is asked for in the tick, with the layout of the biomes

Status: Accepted
Date: 2026-12-31

Amends 0049.

## Context

The game declares the sea (ADR 0012): its level, its water, how much there is. ADR 0049 has
two places for what shapes a land: `init`, where the declarations of all modules add up, and
the layout in the tick's `WorldGenDef`, which has one owner and can follow sliders. What the
sea is made of is part of the terrain that edits belong to (ADR 0031), so a world that gets a
sea hides what was built in it.

## Decision

**`BiomeLayout` gains `sea: Option<SeaDef>`**: the level, the share of the world under the
sea, the size of the seas and continents, the width of the coast, the depth, and the blocks
of the water, the bed and the beach, with the height of the beach. A block nobody declared
refuses the request, as in the hills, whatever the share. Only a land of biomes has a sea.

**Without a sea, or with a share of 0, the definition is the one from before**: the same
chunks, the same record in the save, and so the same edits. The save's record names the
sea's settings only where there is one. `GENERATOR_VERSION` stays.

**The ABI's number goes from 3 to 4** (ADR 0033), since the bytes of `stream` change.

## Consequences

- A game puts the level and the share on sliders. The sandbox does, and its slider at 0
  brings back the world of M21 with what was built in it.
- There is one sea and one level. Whoever calls `stream` decides them; a mod cannot add a
  second sea, as it adds a biome.
- Every number of the sea makes another terrain, so an update that moves the level hides what
  players built, though it stays in the save.
- Water is an ordinary block, opaque and solid, until liquids arrive. The engine knows it only
  as the block to write; what makes it flow will be a property of the block, not of the sea.
- Rivers (M22b) need a sea to run to, so they belong in or beside `SeaDef`.
- Modules built before M22a are refused until built again.

## Alternatives considered

- **`Setup::sea` in `init`:** beside the biomes, but two modules could declare two seas and
  one would have to lose, and the level could have no slider.
- **A sea in the hills too:** more general, but no world needs it, and it doubles the cases
  to test.
- **A new kind of land, `Land::Sea`:** leaves the layout alone, but repeats all of it.
