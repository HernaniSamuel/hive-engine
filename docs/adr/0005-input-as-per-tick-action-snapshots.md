# 0005. Input reaches the simulation as per-tick action snapshots

Status: Accepted
Date: 2026-12-20

## Context

ADR 0004 says input never changes the world directly: it becomes commands
that the simulation applies on a tick, and over a network the same commands
arrive from clients. ADR 0003 says what games receive from the engine is
plain data, named by handles. Something must define what a command is.

Ticks run at a fixed rate (30 Hz by default, decided at M0), slower than
frames and slower than a quick key tap: a key pressed and released between
two ticks is invisible to a simulation that only looks at which keys are down
when a tick starts.

## Decision

Games declare **actions** at start-up, each with a text name
(`namespace:name`, like content names) and a default button, and get an
`ActionId` handle back. The engine maps buttons (keys and mouse buttons) to
actions. Games never see raw input events or engine key types from a
windowing library.

Each tick, the simulation receives one **`TickInput`**: the tick number and
three fixed-size sets of actions, filled from every input event since the
previous tick:

- `down`: held when the tick's input was taken;
- `pressed`: went down at least once since the previous tick;
- `released`: went up at least once since the previous tick.

`TickInput` is the command of ADR 0004: in multiplayer, clients send it for
each tick. Analog input (mouse look, from M2) is added to it as fields.
Commands of a higher level (place this block here) are not part of this
decision; a game that needs them gets them through a later ADR.

## Consequences

- A tap shorter than a tick is never lost: it shows as `pressed` and
  `released` on the same tick.
- `TickInput` is plain, fixed-size data: cheap to copy, to send over a
  network and to pass into a WebAssembly module.
- Rebinding keys needs no change in game code.
- A game has a fixed maximum number of actions (256 at M0), and declares
  them all before the first tick.
- Text entry (chat, naming a world) does not fit actions and needs its own
  path when a game needs it.
- Input reaches the simulation up to one tick late (ADR 0004 accepts this).

## Alternatives considered

- **Game-defined command types**, mapped from input events by game code:
  most flexible, but a generic type per game crosses the WebAssembly
  boundary badly, and every game reimplements key mapping.
- **Raw input events forwarded to each tick:** exact, but ties the Game API
  to a windowing library's types and makes every game decode events.
- **Only the keys held when the tick starts:** simplest, but loses taps
  shorter than a tick (33 ms at 30 Hz).
