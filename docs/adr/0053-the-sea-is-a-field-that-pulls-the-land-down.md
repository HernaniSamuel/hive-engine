# 0053. The sea is a field of its own that pulls the land down

Status: Accepted
Date: 2026-12-31

Amends 0050.

## Context

M22a gives the world of biomes a sea. ADR 0050 makes a column a function of its x and z,
places biomes by climate, and says that heights that follow from the sea act after the
blend. It also says that M22 takes the climate from a region map. Every biome's land is
declared around its own height, plains near 68 and mountains near 150, so a sea level alone
gives ponds and no ocean. Rivers (M22b) must be able to ask, anywhere, where the sea is and
how high the land is.

## Decision

**A third field of noise says where the sea is**, apart from the climate: below 0 is sea,
above is land, and its size and the share of the world it covers are settings. **Near the
shore the blended land is pulled to the sea's level**: at the shore it is at that level, and
a set width inland it is what the biomes say, bit for bit. Under the sea the bed goes down
from the level to a set depth.

**Water is what stands over ground below the level**, up to the level, wherever that is: low
land inside a continent is a lake. A **beach** is ground at or just above the level, close
to the shore; it and the bed have blocks of their own in place of the biome's. All of it is a
function of the column, which `Generator::ground` answers, water included.

**The climate stays as it is**, two fields of noise. This replaces "M22: the region map
replaces the two fields" in ADR 0050; the map of M22b reads the climate and does not hold it.

## Consequences

- Adding the sea moves no biome. Land farther from the shore than the coast's width, and
  above the level, keeps its ground, block for block. Its trees may differ within a tree's
  spacing and crown of the coast: a tree gone from the shore makes room for a weaker one
  inland (ADR 0051).
- Level of detail and trees ask one column whether it is under water, without its chunk (ADR
  0051). No tree starts there.
- Mountains by the sea come down to it within the coast's width, steeply: there are no
  cliffs that fall into the water.
- The noise's slope varies, so the coast is wider in some places than in others: with 160
  blocks asked for, about 90 to 400 between the 10th and the 90th percentile.
- In a prototype, filling the view of 12 chunks took 218 ms instead of 179 inland, 199
  instead of 186 on a coast and 149 instead of 181 at sea, where no land is worked out (one
  thread).
- The sea has no biomes: its bed is one block everywhere. Kinds of ocean are a later choice,
  which the climate, known there too, can make.
- A climate that follows the sea (wet coasts, dry interiors) stays possible, and would move
  the biomes of existing worlds.
- **Dimensions:** the sea belongs to one world's definition, as the rest of the land does.

## Alternatives considered

- **A sea level alone, as a height:** no new noise, but only ponds, unless every biome is
  declared low.
- **The ocean as a biome, placed by climate:** nothing new to declare, but the sea would
  always lie between the same biomes, and a mod's biome could close it.
- **A true distance to the shore:** beaches of one width, but a column would have to search
  around it.
- **The climate kept on the region map, at spaced points:** what the roadmap said. It moves
  the borders of the biomes and shows nothing new.
