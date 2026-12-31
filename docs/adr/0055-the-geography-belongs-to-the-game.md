# 0055. The geography belongs to the game, and the engine's land has no privilege

Status: Accepted
Date: 2026-12-31

## Context

The engine ships a generator and no biome (ADR 0012). Until M22a the only way to shape a
world is data: hills, or biomes with a sea and trees (ADRs 0049 to 0054). The roadmap wants
geographies the engine never thought of: floating islands, a planet's ground, the roads of a
city. Caves, structures, rivers and level of detail come next, and each could be built for
the engine's own land alone. Today the trees read the inside of the biomes and of the sea.

## Decision

A world is made in one of three ways, or a mix: **data** the engine places, **data and code**
(the engine's land with stages written by the game, ADR 0056), or **code alone**, with
`Land::Empty`. Four rules keep the three open:

1. **One door.** The engine's stages and a game's run in one list. What a stage may ask of the
   land goes through `StageContext`, and the engine's trees ask there too.
2. **The engine's land can be left out**, and its parts do not read each other's inside: a
   stage that needs the ground asks for it, and gets its height, water, top block and biome.
3. **The rest of the engine sees only chunks.** The ground of a column may have no answer
   (`None`), and nothing outside the generator may fail for lack of it.
4. **The engine's land does not grow by default.** A new way to shape a world starts as a stage
   outside the engine, and enters it only for a reason its plan gives, with numbers.

Whether the land of today leaves the engine for a library is decided at the end of M23b.

## Consequences

- Rivers, caves and structures are planned as stages that a game could have written.
- The debug map of the biomes, and later distant terrain, must do without a ground.
- The trees lose their shortcuts into the biomes; the plan of M23a holds their speed to 5 %.
- Until M23b, the ground a stage gets is the land's: it does not see what other stages wrote.
- **For the decision of M23b**, a prototype made the sandbox's land (9171 chunks, sea and trees)
  in a module: the same blocks, in 217 ms of one thread against 210 natively. With 8 threads it
  took 136 ms against 48, since each copy of the module works out the same columns again. So
  the boundary costs little, and what copies cannot share costs much.

## Alternatives considered

- **The engine's land as a special case beside the stages of games:** faster to write, but each
  later system would be built for it first and for games never.
- **Moving the land out now:** the numbers above say it needs something the copies share, which
  the region maps of M23b may be.
