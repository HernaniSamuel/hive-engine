# 0045. Games edit whole regions with orders, which the engine completes

Status: Accepted
Date: 2026-12-28

Amends 0033.

## Context

A game changes blocks with `set_blocks`, a list of positions. A ball of radius 64 is 1.1
million of them: 28 MB across the module's boundary, and 27 ms to build and write
(development machine, native, boundary not counted). The whole list is refused if one block
is not loaded, so a game cannot edit near the edge of what is loaded, which moves with the
player and depends on the machine (ADR 0025).

A prototype that writes a shape straight into the chunks takes 3 to 5 ms for a ball of
radius 100 and 5 to 10 ms for one of 128, native and WebAssembly alike.

## Decision

**A new operation, `World::fill(&Fill)`, takes an order:** a *shape* (a box or a ball), the one
*block* to write, and *over* which blocks (any, only those listed, or all but those listed). The
engine carries it out in the tick, in the order of the calls, with `set_block` and `set_blocks`:
later reads of loaded blocks see it. A shape is at most 257 blocks across; a larger one is
refused, and is several orders.

**An order does what it would do if all it reaches were loaded.** A chunk that is loaded
changes at once, in the terrain it shows (ADR 0031). One that is not is *owed* the order, in
the terrain the game asks for: the engine generates it, or decodes its saved edit, in a job,
wanted by the stream or not, applies what it is owed, oldest first, and only then lets it into
the world or, if it is out of reach, straight into the save. Until then it reads as not
loaded. In a world that does not stream, every chunk is loaded; its first `stream` removes
what orders wrote before it, as it does all else.

**Owed orders are not saved, so the last save waits for them.** A save holds the owed chunks
that are done, and the format of ADR 0030 does not change. Playing never waits: the periodic
save leaves the rest to the next one. Before the save made when the window closes, is hidden
or falls asleep, `Runner::finish_orders` completes them all.

**Adding a shape, or another variant at the end of an enum that only modules send, does not
raise the ABI's number** (ADR 0033 raises it for any change but a new import): the bytes of
older modules mean what they meant. An engine too old for the new one finds an unknown tag,
a fault with that message.

## Consequences

- An order is some 60 bytes whatever its size, and its result does not depend on the
  machine, only when it is there does. Replication and recordings can send the order itself.
- Compound shapes are several orders in one tick; a crater with a burnt rim is two.
- One order costs a tick up to about 10 ms, and the engine sets no limit on how many a game
  gives: the size is the game's to choose.
- A far order makes chunks nobody sees: up to 729 for a box, about 1.4 KB each in the save.
- A crash while chunks are owed, a second or so after an order, loses that part for good, even
  if a periodic save kept the rest of the crater.
- Completing the orders holds the thread, while the window is out of sight: for one order of the
  largest size, some 0.1 s on native and half a second in a page, where the wait runs the jobs
  itself (estimates). It is longer for a game that orders faster than the chunks are made.
  Whoever runs a server calls it before the last save.
- Level of detail finds the result where every other edit is: in the edited chunks.
- **Dimensions, structures that move:** an order acts on the grid of one world, the tick's,
  as every operation does (ADR 0033).

## Alternatives considered

- **Only the loaded part:** simpler, but a crater can end in a straight wall, and where
  depends on the machine.
- **Refusing an order that is not all loaded:** predictable, but no bomb near the edge.
- **Every save waits for what is owed:** no part is ever lost, but a page would stop for up to
  half a second in the middle of play.
- **Keeping the orders in the save, applied when a chunk loads:** no chunk generated for
  nothing, but a new format, and every later order of a world would stay for good.
- **A bitmap from the game:** any shape, but it brings back the bytes. It can be a later
  variant.
- **A mix of blocks by weight:** more natural rubble, but fewer faces merge. Later too.
