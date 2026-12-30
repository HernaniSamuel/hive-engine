# 0050. The nearest climate chooses the biome, and near ones blend

Status: Accepted
Date: 2026-12-30

## Context

The engine chooses the biome of each place and blends the land where two meet, with no
seam, the same on native and web (ADR 0019) and in any order of chunks. M22 will take the
climate from a region map, and must not change how a biome is declared. Level of detail
needs the height and the biome of a distant place without generating its chunks. How
biomes are placed decides every world made with them, so changing it later moves the
ground under what players built.

## Decision

**A column is a function of its x and z alone.** Two fields of noise give its temperature
and humidity, each in 0..=1. Each biome has a point in that square, its climate. The
nearest point chooses the column's biome, which gives its blocks.

**The height is a weighted mean.** With `d` the distance to a biome's point, `d0` that to
the nearest one and `blend` the layout's width, a biome weighs `s(1 - (d - d0) / blend)`,
where `s(t) = t²(3 - 2t)`, and nothing if `d - d0 >= blend`. Each biome that weighs
something computes its height with noise of its own, as the hills do, seeded by its name.
The weights go from one to the other without a jump, so the height does too. The blocks
change along a line, where the nearest biome changes.

**The generator answers for one column** (`Generator::ground(x, z)`: height and biome)
without making a chunk or the columns around it.

## Consequences

- Measured in a prototype (seed 7, zones of 1024 blocks, `blend` 0.12, four biomes from
  plains to mountains 280 high): 41 % of the land blends, over 161 blocks at the median
  and 73 at the 10th percentile; the steepest step between two columns is 4.2 blocks.
- **A new biome changes only the places whose climate is near its own.** Elsewhere every
  height keeps its bits. The nearer two points are, the smaller their zones.
- Two biomes with the same climate blend by half everywhere, and only the first by name
  gives its blocks. The engine warns in the log.
- How rare a biome is follows from where its point is, not from a number. Neighbours in
  climate are neighbours on the ground, so a desert seldom meets tundra.
- Under a border between biomes of different rock there is a wall between the two.
- **M22:** the region map replaces the two fields and nothing else: a biome still says a
  climate. Heights that follow from it (the sea, a river's bed) act after the blend.
- **M21 and the stages of mods** can ask for the ground of any column, also in a
  neighbouring chunk.
- A column costs about three times that of today's hills (noise alone, 260 against 83 µs
  for the 1024 of a chunk), so the heights of a chunk's columns are kept for the chunks
  above and below. In the prototype the view of 12 chunks then takes 165 ms of one thread,
  against 271 for the hills with nothing kept.
- More than two axes of climate is a change of this ADR and of what biomes declare.

## Alternatives considered

- **Boxes of climate for each biome, as ranges:** clearer limits, but boxes overlap or
  leave holes, and a mod's would do both to the game's.
- **A map of cells (Voronoi) on the ground:** zones of one size, but a biome has no
  climate, and blending needs the cells around each column.
- **Blending by averaging the heights of the columns around:** the same width everywhere,
  but each column needs dozens of others, and a far one is as dear.
- **Blocks scattered at random along the border:** softer to the eye, but it breaks the
  merged faces of the mesh there. A game's choice for later.
