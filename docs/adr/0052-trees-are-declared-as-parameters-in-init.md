# 0052. Trees are declared in `init`, as parameters, and name their biomes

Status: Accepted
Date: 2026-12-30

Amends 0049.

## Context

M21 grows trees that the game declares (ADR 0012) in the biomes it chooses. ADR 0049 made
biomes content of `init` that adds up between mods, and left trees to name a biome by its
name, so that a mod can grow its own in another's biome. What a tree is becomes part of the
Game API and of the terrain a save's edits belong to (ADR 0031).

## Decision

**`Setup::tree(TreeDef)`, in `Game::init`**, with a name `namespace:name`: a trunk (block,
lowest and highest height), optionally a crown (leaves, and a ball or a cone with its size),
the distance it keeps from other trees, the surface blocks it stands on, and a list of
biomes by name, each with a density. The engine draws the height of each tree and places
them by ADR 0051. At most 256, each on at most 16 surfaces and in at most 64
biomes, so that a save can always record them; the trees of all modules make one list,
sorted by name. The engine ships none.

**A biome nobody declared is no error**, since the mod that brings it may be absent: the
engine warns in the log and leaves that biome out.

**The tick can scale them all:** `BiomeLayout` gains `trees`, a factor on every density, 0
to 4, which a game can put on a slider. Hills (`Land::Hills`) have no trees.

**Trees are part of the terrain** (ADR 0031): changing, adding or removing one that has
a declared biome with a density above 0, or the factor, shows another terrain with its own
edits, even if no such tree ever stood. Without trees, or with the factor at 0, the
definition and its record are those of M20.

**The ABI's number goes from 2 to 3** (ADR 0033): the bytes of `init`'s answer and of
`stream` change.

## Consequences

- An oak, a pine and a cactus (a trunk with no crown) are a few numbers each, and no two
  trees of a kind need look the same.
- A mod's trees add to a biome of the game's. They take the place of some of the trees that
  were there, where the two are close, and leave the others as they were.
- A density counts the places tried in the ground of a chunk, 32 × 32 columns, up to 64; the
  distance between trees takes some away. In the prototype, 44 tried left 15 in a forest.
- Snow lines, and later beaches, keep trees away through the surface block, with no rule of
  their own.
- What the owner built in the world `biomes` of M20 goes out of view when the sandbox gets a
  forest and trees; it stays in the save.
- A generation job sent to a Web Worker carries the list of trees too (ADR 0043), some 100
  bytes for each of the sandbox's: little for a few, a cost to measure for a hundred.
- Modules built before M21 are refused until built again.
- Leaves are full opaque blocks, solid to bodies and rays, and stay in the air when the trunk
  is cut. Falling leaves are a game's rule; see-through ones have a roadmap item.
- Branches, roots and hollow trunks cannot be said.

## Alternatives considered

- **A drawing, block by block:** any shape, but the same trees again and again, more data in
  every job and save, and it brings forward the roadmap's building templates. Those can add
  a second way to say a tree later.
- **Trees inside a biome's declaration:** one call, but a mod could not add trees to
  another's biome.
- **An unknown biome refuses the module:** finds a typing mistake at once, but a mod could
  not support another that may be absent.
- **Trees in the tick's definition:** every number on a slider, but one owner builds the
  list (ADR 0049).
