# 0046. A large edit appears whole, in one frame

Status: Accepted
Date: 2026-12-28

Amends 0023.

## Context

ADR 0023 meshes the chunks a game's write put out of date on the frame's thread, at most 8 a
frame, and leaves the rest to jobs. An edit of more shows its chunks as they are done, with
gaps at the borders between new and old meshes. Orders (ADR 0045) put 230 chunks out of date
with a ball of radius 100, and 350 with one of 128: 13 and 19 ms of meshing on one thread
(greedy, development machine), 18 and 27 ms in WebAssembly.

## Decision

**Edits that put at most 8 chunks out of date are drawn as today**, by the first frame after
their tick. **A frame that finds more starts a *swap*:** it takes a snapshot of every chunk
they put out of date (chunks are shared, so none is copied), has jobs mesh them all, and keeps
drawing the old meshes. When the last one is done, one frame replaces them all. The snapshots
are of one moment, so what appears is a world that existed, whatever was written meanwhile.

- What counts is what the frame finds, not who wrote it: one order, several, or a hundred
  single blocks broken in one tick.
- There is one swap at a time. Until it ends, an edit waits if it shares an out-of-date chunk
  with the swap, directly or through another edit that waits, and so do edits elsewhere that
  together put more than 8 chunks out of date. All that waited is then drawn by the rule
  above, perhaps in the next swap. Smaller edits elsewhere are not held back.
- A swap's jobs are submitted all at once, before other chunks' of the same frame, with no
  limit. The pool has no priorities (ADR 0020), so they still wait behind what it already has.
- A reload starts the swap again with the new blocks. If it changed a block's look, or if the
  drawing changed, the swap is dropped instead: every chunk is meshed again anyway (ADR 0036),
  with gaps possible until they all are.

This replaces, in ADR 0023, "The rest are submitted as jobs" and the gaps it accepts.

## Consequences

- No gaps and no half-made crater, and no frame meshes more than 8 chunks.
- The picture is late: the blocks change in the tick, so for some frames a player can fall
  into a hole not drawn yet. The metric `mesh.swap` says for how long.
- A small edit beside a large one, and a second large one anywhere, are late too, which ADR 0023
  did not allow.
- A game that gives large orders on every tick sees every state a swap caught, not every
  tick's, and never waits for ever, since a swap does not grow.
- Chunks written again during a swap are held twice, 64 KiB each.
- The frame that ends a swap uploads all of its meshes, about 0.8 MB for a radius of 128.
  Several orders in one swap add up, with no limit.
- A chunk that streaming brings beside a swap is meshed as the world is, so its border may not
  match the old meshes until the swap ends.
- Light (phase 3) will spread an edit over more chunks: the same swap can carry it.

## Alternatives considered

- **Raising the limit of 8:** greedy meshing takes 0.05 ms a chunk, so 8 is cautious, but 350
  chunks are still 19 ms, and four times that in a slow browser.
- **Letting a swap take in later writes:** always the latest world, but edits on every tick
  would keep it from ending.
- **From the centre outwards, over frames:** looks like a blast, but has the gaps, and hides
  nothing when an order fills instead of digging.
- **Holding back every edit during a swap:** simpler, but a far explosion would delay the
  block the player breaks.
