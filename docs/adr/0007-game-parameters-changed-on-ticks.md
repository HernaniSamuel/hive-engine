# 0007. Games declare parameters, changed on ticks

Status: Accepted
Date: 2026-12-20

## Context

The debug panel (M1) lets a developer tune a game while it runs: a slider
for the sandbox's clear color now, the noise of the terrain generator at M6.
Those values are game state. ADR 0004 says only commands applied on a tick
change game state; ADR 0005 defines the per-tick command, `TickInput`, and
leaves "commands of a higher level" to a later ADR. ADR 0003 says games hand
the engine no callbacks and see only plain data, so a game cannot draw its
own widgets.

## Decision

A game declares **parameters** in `Game::init`, as it declares actions:
`Setup::param(name, min..=max, default)` returns a `ParamId`. The name
follows the rules of action names (`namespace:name`) and shares their
namespace; the range and the default are `f32`. A game has at most 32.

The engine keeps each parameter's current value, starting at its default.
Tools change it (the debug panel; later, whatever replaces the panel), and
the value is clamped to the range. The change reaches the game as part of
the next `TickInput`, which this ADR extends (the `TickInput` of ADR 0005):
`TickInput::param(id)` is `Some(value)` on the one tick after the change,
`None` otherwise. The first tick carries every parameter with its current
value, which is its default unless a tool changed it before that tick. The
game keeps the value in its state. Since `present` may run before the first
tick, a game's state must already be valid after `init`: it starts with the
same defaults it declares (one constant serves both).

## Consequences

- A slider changes the game the way a key does: on a tick, deterministically,
  with up to one tick of delay.
- `TickInput` grows by a fixed 132 bytes (32 values and a 32-bit mask), and
  stays plain, fixed-size data, cheap to copy and to send.
- After a module reload (M12), the engine can send every current value again
  on the next tick, the way it does on the first.
- Only `f32` ranges for now; integers, toggles and choices are added by the
  plan of the milestone that first needs them, as new parameter kinds.
- In multiplayer, a parameter change is a command like any other, and the
  server decides whether a client may send it (multiplayer phase).

## Alternatives considered

- **The panel overrides the frame's clear color, outside the game:** no API
  to add, but it never reaches the simulation, which M6 needs.
- **Every current value in every `TickInput`:** the game needs no state for
  them, but `TickInput::default()` would carry zeros instead of the defaults,
  and unchanged values would travel on every tick.
- **The game builds its own panel with egui:** most freedom, but egui types
  and callbacks would cross the boundary of ADR 0003.
