# 0049. Games declare biomes in `init`, and they add up

Status: Accepted
Date: 2026-12-30

Amends 0025.

## Context

A game describes its terrain in every tick: `World::stream(&WorldGenDef, ..)`, plain
data (ADR 0025), so its sliders can change it. M20 brings biomes, each with a climate, a
shape of land and blocks. The roadmap asks how a mod adds a biome to another's list, and
what becomes of a world's edits when an update changes one. Today a changed definition is
another terrain, with edits of its own (ADR 0031). One module calls `stream`; with
several (the phase "Mods and entities"), the others have no way into its definition.

## Decision

**A biome is content, declared in `Game::init`** as blocks are (ADR 0012):
`Setup::biome(BiomeDef)`, with a name `namespace:name`, a color for the engine's debug
map, a climate, the shape and blocks of its land, and optionally other blocks above a
height. At most 256. The biomes of all modules make one list, which the engine sorts by
name, so the order of declaration and of the mods changes nothing. The engine ships none.

**The tick says that the land is made of biomes, and at what scale.** `WorldGenDef` holds
the seed and a `Land`: `Hills(TerrainDef)`, the terrain of today, block for block, or
`Biomes(BiomeLayout)`, every declared biome, with the size of the climate's zones and the
width of the blend, which can have sliders. Asking for biomes with none declared is
refused, and the request in force stays.

**ADR 0031 stands.** The terrain of a biome world is its seed, its layout and every
setting of every biome but the color. Adding, removing or changing one makes another
terrain: what was built stays in the save, out of view, and comes back when the biomes
are again what they were. The save's terrain record lists them by name, whole, with no
change of the format of ADR 0030.

**The ABI's number goes from 1 to 2** (ADR 0033), since the bytes of `init`'s answer and
of `stream` change.

## Consequences

- A mod adds a biome by declaring it, with blocks of its own or the game's. The biomes
  add up; the layout has one owner, whoever calls `stream`.
- A biome's shape has no slider. It changes by reloading the module, which runs `init`
  again (ADR 0036); the world then regenerates, and only then if a biome changed.
- Modules built before M20 are refused until built again.
- An update of a game that touches a biome hides what its players built. Since the save
  holds the whole definition, a later milestone can go on generating an old world as it
  was born; turning mods on and off in a world ("Mods and entities") needs that answer.
- Every region file repeats its terrain's record: about 2 KB for four biomes, some
  60 KB for a hundred (estimates). Large lists may want it in a file of its own.
- A generation job sent to a Web Worker carries the list (ADR 0043), some 65 bytes a
  biome: little for four, a cost to measure for a hundred.
- What names a biome later (the trees of M21, a mod that grows them in another's biome)
  uses its name, so `Setup::biome` returns no handle.
- **Dimensions:** a definition takes every biome. One that takes some of them is a new
  field of the layout.

## Alternatives considered

- **The list in the tick's definition:** every number could have a slider, but one owner
  builds the list, so a mod would need another way in, and it crosses at every tick.
- **A new import for biomes, keeping the ABI's number:** old modules would still run, but
  the API would have two ways to ask for a terrain, for modules that only we build.
- **An existing world keeps the biomes it was created with:** best for players, but
  whoever edits a biome would see nothing change; it needs a mode of its own. Left open.
- **Edits kept over the new land:** nothing goes out of view, but cubes of the old land
  stand in the new one, which ADR 0031 refused.
