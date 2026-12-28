# 0044. Streamed changes are taken in shares

Status: Accepted
Date: 2026-12-28

## Context

When the centre of a stream enters another chunk, one tick unloads every chunk that is
now too far (about 500 at view distance 12, 900 at 16), and the next frame looks again at
each of them and at its six neighbours. Chunks that arrive, up to 256 a tick, are looked at
in the same way. All of it is on the frame's thread, all at once.

In a browser slowed 4 times, a frame that did this took 12.5 ms of work at the 99th
percentile, and 23.4 ms at view distance 16. A prototype that spread it, and cut repeated
work besides (the M17 plan), took 9.9 and 12.4 ms. The view loaded later: 1.31 → 1.48 s,
and 3.4 → 3.7 s at view distance 16.

ADR 0025 unloads chunks beyond `radius + 2`, and says nothing of when. ADR 0023 promises
that a game's edit is drawn by the first frame after its tick.

## Decision

**Work that streaming brings is a queue, and each tick or frame takes a share of it:** a
fixed least amount, or an eighth of what waits if that is more. So a step of the centre is
spread over several frames, and a long queue (the first load, a jump) still empties fast.

- **Unloading**, in the tick: at least 64 chunks. The simulation reads no clock, so the
  share is a count, and chunks leave in the order they were found to be too far, so that
  the same moves over the same loaded chunks unload them on the same ticks (what is loaded
  still depends on the machine, ADR 0025). A chunk that is too far stays
  loaded, with all that this means (`is_loaded`, reads, writes, saves), until its turn. If
  the centre comes back first, it never leaves.
- **Looking at what streaming changed**, in the client's frame: at least 64 changes, and
  more until 1 ms has passed.

**A game's writes are not in that queue.** The stream keeps them in a log of their own,
which every frame reads whole, so ADR 0023 stands.

`Runner::finish_loading`, and a screenshot of a finished world, take everything. A
screenshot of a partly loaded one takes the tick's shares but reads every change, with no
limit of time, so that its picture does not depend on the machine. This amends ADR 0025:
"unloads those beyond `radius + 2`" becomes "within some ticks".

## Consequences

- The slowest frames grow with the share, not with the view distance.
- More frames each cost a little more: the 95th percentile rises (5.0 to 6.5 ms of work,
  slowed) while the 99th falls.
- Loading takes some 10 % longer in a slowed browser.
- After a jump the old and the new surroundings are in memory together, for about 30 ticks
  at view distance 12, and the frames of a jump are still dear.
- "No job in flight" no longer means "nothing left to do". Whoever asks must also see that
  both queues are empty.
- Mass edits and lighting will bring more work of this kind: the same rule can serve them,
  but a game's writes must keep their own way.

## Alternatives considered

- **Only making the work cheaper:** no change of behaviour, but the cost would still grow
  with the view distance.
- **A share of time in the tick too:** adapts to the machine, but the simulation would read
  a clock.
- **A fixed share, without the eighth:** the first load, 9200 chunks, would take 144 frames
  at 64 changes each, and a queue that grows faster than it empties would never end.
- **Taking fewer arrived chunks a tick:** also bounds the frame, but slows every load, on
  fast machines too.
