# 0059. A region map belongs to a stage and is made where it is first read

Status: Accepted
Date: 2027-01-01

Amends 0020, 0033, 0051 and 0056.

## Context

A road between two villages cannot be decided one chunk at a time (ADR 0051). Copies of a game's
stages share nothing, so each works out again what another already did (ADR 0056). In a Web Worker
nothing of the page's memory can be read.

A prototype planned villages and the roads between them over the sandbox's land, natively, on one
thread: a region of 512 blocks took 4.7 ms (median of 256, at most 11.0), one of 1024 took 19.2 ms
(at most 40.6). Most of it is the ground, 0.3 µs a block column. A region became a few KB.

## Decision

**A stage may have one map**, cut into square regions of a side it declares: a power of two from 1
to 256 chunks, so that regions end where the world does. `Stages::map` makes one region and gives
bytes that only the game reads, at most 1 MiB. It depends on the definition and the region alone.
It may ask for the ground of **the engine's land**, anywhere and many columns in one call, and
never for blocks, for another map or for what stages did to the ground. So maps do not wait for
each other.

**The engine keeps the regions, by stage and place**, in the generator, which all threads of a
program share. The first job that needs a region makes it, and another that needs it meanwhile
waits. At most 64 MiB and 4096 regions are kept, the oldest leaving first; they go with the
generator, when the definition or the game's code changes. A stage reads its own map, any region of
it, while it runs or shapes the ground (ADR 0060).

**Each Web Worker makes the regions it reads**, as it already does with the columns of the land.

**The ABI's number goes from 5 to 6**, for this and ADR 0060: a declared stage has two more fields,
and a module gains the exports `hive_map` and `hive_shape` and three imports.

## Consequences

- No chunk is scheduled after a map, and nothing crosses to the page: streaming does not change.
- A job that makes a region takes longer than the 1 ms of ADR 0020, as long as the game's code does.
  Threads and workers absorb it. In a browser without workers it is one longer frame.
- With 4 workers a region is worked out up to 4 times. If that weighs, the page can hand regions
  out instead, and no game changes.
- A road planned here does not go round a river that an earlier stage dug; it can cross it when it
  shapes the ground. Maps that see earlier stages can come later, as a new question to ask.
- The map is covered by the stage's version (ADR 0057): a save does not name its side.
- What is between two places must be found the same by every region that sees it: the game keeps it
  within regions it can tell beforehand, as the sandbox keeps a road within the cells it joins.
- Later stages, the tick and distant terrain may want to read a map: each is a new question too.

## Alternatives considered

- **Regions made by jobs of their own, before the chunks that need them, and sent to the workers
  once:** each is made once and no thread waits, but streaming must know which chunk needs which
  region, the trees' neighbours included, and each waits for a round trip. Too much for 4.7 ms.
- **Maps of the game's own, kept in each copy:** nothing new, but up to 9 copies make each region.
- **A map declared apart from the stages:** several stages could share it, but it would need a name,
  a version and values of its own in the save.
- **Maps that see the ground as earlier stages left it:** roads would avoid rivers, but each region
  would need those of every earlier map around it, and a declared reach to bound that.
- **A grid of numbers the engine understands:** it could be drawn for debugging, but a list of
  roads is no grid.
