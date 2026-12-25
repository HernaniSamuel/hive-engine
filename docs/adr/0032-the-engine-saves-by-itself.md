# 0032. The engine saves by itself; the game gives its state as bytes

Status: Accepted
Date: 2026-12-24

## Context

The engine owns the world (ADR 0013) and the parameters' values (ADR 0007), but
the player's position and the like live in the game. ADR 0003 (rule 5) lets a
module save and restore its state through entry points, which M12 needs to reload
it. A browser gives no guarantee that a write begun as a page closes will finish.

## Decision

**The game's state is bytes only the game reads.** `Game` gains two entry points,
both optional:

```rust
fn save(&self, out: &mut Vec<u8>) {}
fn restore(&mut self, saved: &[u8]) -> Result<(), RestoreError> { Ok(()) }
```

`restore` runs once, after `init` and before the first tick, only when the save
holds the game's state (one interrupted the first time it was written may not). If
it fails the save does not open and stays as it was. The game encodes explicitly,
with a version of its own, and names blocks by name, since ids change between runs.

**The engine decides when.** A game names its save in `Config::save`; the window
opens it before the first tick, then saves what changed every 5 s (a setting, 1 to
60), when the window is minimized or hidden, and when it closes. Saving happens
between ticks. Parameters are saved by name and reach the game on the first tick.
Whoever drives a `Runner` without a window does the same with `Runner::open` and
`Runner::save`, which take and give files as bytes.

**Storage** is `hive-platform`'s: on native a directory per save under the user's
data directory, written by a thread, each file replaced whole; on the web an
IndexedDB database per save, each save one transaction. One process or tab at a
time holds a save.

## Consequences

- A crash, or a tab closed at a bad moment, loses at most about one interval.
- Games get saves without calling anything. M12 can call the same two entry points
  around a reload.
- A game's bytes must stay readable by its later versions; the engine cannot help.
- From M12 a game may set the interval. Where saves are stored is the engine's, and
  which save opens is the player's or the host's.
- If storage cannot be used at all, the game runs unsaved and says so on the panel
  and in the log; a write that fails is tried again at the next save. A save that
  exists but cannot be read stops the game from starting instead.
- Benchmarks and screenshots never open a save.
- A browser may delete a site's data, by its own rules or the user's.

## Alternatives considered

- **The game calls `World::save()`:** suits checkpoints, and can be added; nothing
  needs it yet, and a game that forgets would lose work.
- **Saving only on closing:** a crash loses the session, and the web may lose it on
  any close.
- **State as named values the engine understands:** tools could show it, but every
  type a game needs would become part of the API.
- **`localStorage`:** immediate, but about 5 MB, and text only.
