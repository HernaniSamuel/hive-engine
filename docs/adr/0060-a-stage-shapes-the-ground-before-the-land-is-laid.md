# 0060. A stage shapes the ground before the land is laid on it

Status: Accepted
Date: 2027-01-01

Amends 0033, 0051, 0055, 0056 and 0057. The ABI's new number is in 0059.

## Context

A road flattens the ground and a river cuts it. Trees and other stages must see the change for any
column, without its chunk (ADR 0051); until now the ground they are told is the land's alone (ADR
0055). If a stage wrote the blocks and, apart from that, told the new ground, the two could differ.

## Decision

**Before the land is laid, each listed stage that declares it may shape the ground.**
`Stages::shape` is given one chunk column: its ground as earlier stages left it, and the stage's map
(ADR 0059). It leaves each block column as it was given, with the top block an earlier
stage chose, or sets it: a height, and either a top block or the land's own, which takes an earlier
choice away. It sees no other chunk column and no block, and its answer depends on the definition
and the place alone.

**The engine then lays its land on that ground**: the top block given or else the one the biome has
at that height, its soil and rock below, and the sea over what is under its level. Every question
about the ground, from the trees and from any stage that runs, gets the shaped one. So blocks and
answers cannot disagree.

**A stage declares how far it moves the ground at most**, 0 to 256 blocks up or down; what goes
beyond is brought to that. The limit is not in a save: the stage's version speaks for it, as for
the blocks it writes (ADR 0057). All shaping comes before all blocks, in the order the stages run,
and so apart from their place before or after the trees.

## Consequences

- No tree starts on a road if its top block is not one the tree grows on.
- A chunk column no stage touches costs one short call a shaping stage and keeps its blocks, bit
  for bit. One that is touched is worked out whole, also for a tree that asks for one block column
  of it. Either is done once and kept. A world whose stages shape nothing pays nothing.
- The declared limits widen the range of heights in which a chunk must be looked at.
- A stage that runs and asks for the ground of a far column may need another stage to shape it
  first. A copy cannot be called while it runs, so the thread makes a second one, and a third if
  that one reads a far region of its map: some MB each, only for games that ask so.
- **Only the sea brings water.** A river above its level needs a water height and block here too:
  M22b adds them.
- The land stays one height a column: no caves and no overhangs this way.
- `Land::Empty` has no ground, so nothing to shape. Making a ground there is left for later.
- The debug map of the biomes goes on showing the land alone.

## Alternatives considered

- **The stage writes the blocks and tells the ground apart:** more freedom, but the work twice, and
  trees in the air where the two differ.
- **The engine reads the ground back from the blocks:** no second answer, but a tree would need the
  chunks of its neighbours (ADR 0051).
- **A stage shapes with the neighbours in view:** it could smooth a slope by itself, but each
  column would wait for those around it, through every stage. The map serves for that.
- **No declared limit:** nothing to declare, but the land and the trees, which leave a chunk high
  in the sky or deep in the rock at once, would have to look at its columns first.
