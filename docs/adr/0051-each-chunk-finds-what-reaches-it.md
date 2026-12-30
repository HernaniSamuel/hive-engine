# 0051. Each chunk finds, by itself, what reaches it from its neighbours

Status: Accepted
Date: 2026-12-30

## Context

A stage writes only the chunk it is given (ADR 0019), so a tree at the edge of a chunk
needs a rule to be whole in the next one. Chunks are made in any order, on several threads
or in Web Workers with no shared memory (ADR 0043), one at a time and far from any other
for an order (ADR 0045), and a chunk that arrived is not made again. The rule must give the
same world in every case, and serve the structures, building templates and stages of mods
that come later.

## Decision

**What crosses borders has a *start* and a *reach*.** The start is a column and all that was
drawn for it (which tree, how tall); the reach is the farthest it writes from there, known
before anything is generated. **A chunk looks for every start whose reach touches it, its
neighbours' included, and writes only the part inside itself.** The same start is found again
by each chunk it touches.

Three rules make every chunk agree:

1. **A start depends on nothing but its place:** the world's definition, seeds, and
   `Generator::ground` (ADR 0050). Never on blocks, which its neighbours may not have.
2. **A start that must give way** (two trees too close) does so to any stronger *candidate*
   within a declared distance, whether or not that one gives way in its turn. So the answer
   needs the candidates near, not a chain without end.
3. **Where several write one block**, a fixed order decides, the same in every chunk: here,
   what the land wrote, then trunks, then leaves, and between two trees the stronger.

**Where it stops.** The work grows with the area searched, so a larger kind of thing is
drawn in larger cells and is rarer: a village drawn once per 512 blocks costs a chunk a look
at a few cells. The rule does not serve what is decided *between* places, such as a river or a road
from one village to the next. The region map of M22 plans those; a chunk then reads the plan
and writes its own part, as here.

## Consequences

- No chunk waits for another, and jobs, workers and orders stay as they are.
- In a prototype (view of 12 chunks of the M20 world with a forest; one thread) trees add
  19 to 21 ms to 170, with the starts of a column kept for the chunks near it. A chunk made
  with nothing kept takes some 0.4 ms instead of 0.13. Chunks made forwards, backwards and
  each with nothing kept were equal.
- The cost follows the number of candidates, not only that of trees: 30 kinds, all dense in
  one forest, give up to 1242 candidates in the ground of a chunk, and placing the trees of
  the whole view took 49 ms in the prototype. What is kept of them has a limit in memory;
  past it, some are worked out again.
- **A tree does not see what later stages do.** A cave or a river must also be a function of
  place, so that a tree can ask whether its ground is still there; if not, trees will stand
  over holes. The planners of M22 and of caves take this up.
- Giving way to candidates that themselves gave way leaves small gaps, and limits how dense a
  forest gets.
- **Level of detail:** starts are found without making a chunk, so distant terrain can draw
  simpler trees at the same places; farther still, the declared densities say how much of the
  ground a forest covers. How it shows them is that milestone's choice.
- **Stages of mods** will need the ground of any column, and to declare their reach.
- **Dimensions:** starts belong to one world's definition, as the rest of generation does.

## Alternatives considered

- **Land first, then trees once the neighbours have theirs:** trees see real blocks, but each
  chunk waits for up to 26 others, more must be loaded than is seen, and workers would be
  sent whole chunks.
- **Blocks that stick out are handed to the neighbour:** each tree is worked out once, but a
  chunk already loaded, meshed or saved changes later, and which of two trees wins depends
  on the order.
- **Trees kept inside their chunk:** no rule needed, but the grid shows in every forest.
