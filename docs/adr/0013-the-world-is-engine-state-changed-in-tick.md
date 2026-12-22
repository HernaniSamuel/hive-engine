# 0013. The world is engine state, which games change in `tick`

Status: Accepted
Date: 2026-12-21

## Context

M3 creates the first world: chunks of blocks that a game fills and the
engine draws. ADR 0012 says games declare the blocks; it does not say who
holds the chunks or how a game places blocks in them. Until now a game kept
all its state in `self` and handed presentation a `Frame` of cubes.

ADR 0003 asks that game state live outside the game's code (rule 5), so that
it survives a module reload at M12. ADR 0004 asks that every world change be
observable (rule 4), so that replication can send it, and contract 1 of
ARCHITECTURE.md says systems learn which chunks changed. Meshing (M4),
streaming (M7), editing (M8), physics (M9) and saves (M11) all read the
world without the game's help.

## Decision

The engine owns the world. `hive` builds a `World` after `Game::init`, from
the frozen block registry (ADR 0012), and keeps it beside the game; its
chunks are stored by `hive-world`.

A game reads and writes blocks only in `Game::tick`, which takes the world
as a new parameter:

```rust
fn tick(&mut self, input: &TickInput, world: &mut World);
```

`hive::World` wraps the `hive_world::World` and offers only the Game API's
operations, shaped by ADR 0003: blocks are named by `WorldPos` and `BlockId`
(handles), values are plain data, and writes come one at a time or in
batches (a slice of position and block pairs). At M12 each operation becomes
a call into the host. Games, and anything outside `hive`, see only this
facade; engine systems inside `hive` (presentation now) read the
`hive_world::World` it wraps, and `hive-world`'s own types (chunks, the
registry) are not part of the Game API. Code outside `hive` that needs to
read chunks or the registry, such as a dedicated server for replication
(phase 4) or saves (M11), gets a read surface from the milestone that first
needs it, without widening what games are given in `tick`. `present` receives no
world: the engine draws the world itself; the game's `Frame` still holds the
camera and anything drawn beside the world.

The world tracks changes per chunk: each chunk carries a version, taken from
one counter of the whole world that grows on every write that changes a
block, so a version never repeats within a world, even for a chunk that is
dropped and made again (M7, M11). A reader (the renderer now, the mesher at
M4) keeps the version it last saw. This is how M3 meets ADR 0004's rule 4
("every world change is observable"): it says which chunks changed, not
which blocks. Events for single block changes, which replication needs, are
deferred to the milestone that first consumes them (editing at M8, or
replication in phase 4); nothing in the world's design stands in their way,
since every write already goes through `World`.

## Consequences

- The world survives a game module reload (M12) without the game saving it.
- Every engine system reads the world directly: none of them needs the game
  to describe chunks each frame, and an unchanged chunk costs nothing.
- Every `Game` implementation changes signature: the sandbox and the test
  games of `hive`, while there are few.
- Later outputs of a tick (sounds at M10, events) may need another
  parameter or a context struct; that milestone decides.
- A game cannot hold a reference into the world; reading many blocks from a
  module will need batch reads, added when a game needs them.

## Alternatives considered

- **The game keeps its chunks and pushes one cube per block into `Frame`:**
  no new API, but the engine cannot tell what changed, the state lives in
  the game's code against ADR 0003, and M4 to M11 would redo it.
- **A context struct (`tick(&mut self, ctx: &mut TickContext)`):** the
  signature would not change again, but it adds a layer before a second
  member exists.
- **Edits returned from `tick` as a list of commands:** easy to replicate,
  but the game cannot read the world, and its own writes show only on the
  next tick.
