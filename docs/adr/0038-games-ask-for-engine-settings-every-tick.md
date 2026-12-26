# 0038. Games ask for the engine's settings every tick, and the player's hand wins

Status: Accepted
Date: 2026-12-26

Amends 0033.

## Context

The engine's values (the echo, the save interval, later lighting and more) change
only on the debug panel. The roadmap wants a game to read and set them while it runs,
from its module, with what is the player's alone kept out. Three parties may want the
same value: the engine's default, one or more games or mods, and the player. A game's
code can also be swapped at any tick (ADR 0036), and nothing that reaches the
simulation may come from outside its input (ADR 0004).

## Decision

**A game asks in `tick`**, through `World`: `set_setting(Setting, f32)`, or
`set_settings` for many in one call. `Setting` is an enum of `hive-api`, and each
setting has a name, a range and a default. A value out of its range is clamped; one
that is not finite is refused.

**A request holds for one tick.** Before each tick every setting goes back to its
default, so a game asks for what it wants on every tick, and what it stops asking for
is over. What the last tick left is in force until the next one.

**With several modules, the last in the load order wins.** They tick in that order, and
`World::setting` reads what was asked so far in this tick, or the default, so a later
module may also combine (1.5 times the echo of the others).

**The player wins over all of them.** A slider of the panel that the player moves holds
its value until the group's reset gives it back to the game. The game is never told:
`World::setting` does not show it.

**What a game may set** is what shapes how the game looks, sounds and feels, and how
often it is saved. Out of its reach, and absent from the enum: the microphone and its
gain (ADR 0029), the player's volume, vsync, time budgets and the engine's debug views.
A value both want exists twice: the game's volume multiplies the player's, and is at
most 1.

**A new setting leaves the ABI's number alone**, as a new import does (this amends ADR
0033): it takes the next number of the enum, which older modules never send. An engine
that does not know the number a module sends finds it at fault, as for any bytes that do
not decode.

## Consequences

- A reload, a restored save or a mod turned off never leaves an old value behind, and
  there is nothing to save, release or migrate.
- A game that asks once hears its change for one tick: the docs of `set_setting` say so.
- Asking costs one call a tick, of the 100 of ADR 0033, however many settings it has.
- A milestone that adds a value worth tuning adds a variant and the place of its slider,
  and nothing else: the panel, the encoding and the rules above follow.
- An unknown setting shows when it is asked for, not when the module loads. Engine and
  game are built together until third parties ship modules (ADR 0033).
- The mod manager can tell who asked for what by watching a tick; a list known before a
  world opens needs each mod to declare it, which the phase "Mods and entities" decides.
- Settings are `f32`. A switch or a choice needs another kind of value, added by whoever
  first needs one.
- Values change 30 times a second at the default rate, so their user smooths them, as the
  mixer does. One that must move with the picture, such as the sun, belongs in `Frame`.
- **Servers:** a request is output of the simulation, like a sound (ADR 0027), and a
  server can send it to its clients. One set per world does not fit players in different
  places; phase 4 adds whom a request is for, or runs the asking on each client.
- **A value the simulation itself depends on** can use the same requests, since they come
  from the tick, but then the player's hand must not reach it.

## Alternatives considered

- **Values that stay until changed:** fewer calls, but each reload, save and removed mod
  needs a rule for who lets go.
- **Fields of `Frame`, filled by `present`:** smooth at any frame rate, but a server has
  no `present`, and the save interval is no part of a picture.
- **The last to write wins, player or game:** simpler, but a game that asks every tick
  undoes the player's slider at once.
- **One owner per setting, declared in `init`:** conflicts are known early, but two mods
  about sound could never be combined.
- **The game reads what the player chose:** a menu could show it, but the simulation would
  depend on something outside its input. A menu made by the game holds its own values.
- **Settings by name, as text:** an unknown one could be refused politely, but a typo
  shows only when the game runs, and the docs would not list them.
