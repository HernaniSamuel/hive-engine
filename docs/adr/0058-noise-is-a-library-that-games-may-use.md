# 0058. Noise is a library that games may use

Status: Accepted
Date: 2026-12-31

Amends 0019 and 0035.

## Context

A stage written by a game (ADR 0056) needs noise and seeds that give the same bits everywhere.
The engine has them inside `hive-worldgen` (ADR 0019). A game uses only `hive-api` (ADR 0035),
which depends on no HIVE crate.

## Decision

**A new crate, `hive-noise`, in layer 0**, holds the noise and the mixing of seeds that
`hive-worldgen` has today, bit for bit, with ADR 0019's lints. It is arithmetic alone: it
depends on nothing, knows nothing of blocks or worlds, and builds into a module.

**Games may use it**, beside `hive-api`. It is the first of what the crate map calls *libraries
for games*: crates a game compiles into itself, that need no engine at run time. The test of the
layers lists them by name, and adding one needs an ADR.

## Consequences

- An island and a hill can be made of the same noise, and a game writes none.
- `hive-worldgen` depends on `hive-noise` and on `hive-world`.
- Its output is now a promise to games: a change moves the engine's land
  (`GENERATOR_VERSION`) and every stage that uses it. A new kind of noise is a new function, and
  its own hashes are committed.
- If the engine's land becomes a library (ADR 0055), it has a place to go.
- `hive-api` stays alone, so its version still says nothing of the engine's crates.

## Alternatives considered

- **Each game brings its own:** no change to the rule, but some 100 lines copied into each, and
  the mistakes that ADR 0019's lints refuse.
- **The engine computes it on request:** native speed on every platform, but each new kind of
  noise would be a new import, and a stage could not use it value by value.
- **Inside `hive-api`:** one crate for games, but then `hive-worldgen` would keep a second copy,
  since only `hive`, games and launchers may depend on `hive-api`.
