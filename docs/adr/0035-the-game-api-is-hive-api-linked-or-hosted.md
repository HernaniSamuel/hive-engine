# 0035. Games are written against `hive-api`, and run linked or hosted

Status: Accepted
Date: 2026-12-25

## Context

ADR 0003 defines the Game API in `hive-api`, which depends on no other HIVE crate.
Today it lives in `hive`, and some of its types belong to engine crates (`BlockId`
and `WorldPos` to `hive-world`, `Ray` to `hive-physics`, `TerrainDef` to
`hive-worldgen`). ADR 0003 also left open whether a game may still be linked into
the program. The sandbox's tests, screenshots, benchmark and recorded flights all
run the game inside the process and look into its state.

## Decision

**`hive-api` holds everything a game sees**: the `Game` trait, `Setup`, `World`, the
types they use and the glam re-export. It depends only on glam. `World` is a thin
type over the trait `Host`, whose methods are the operations of the API. Engine
crates keep types of their own, and `hive` converts and checks at that trait.

**The same game source runs in two ways:**

- **linked**: the program contains the game, and `hive` implements `Host`;
- **hosted**: the game is built as a module, where `Host` is implemented by the
  imports of ADR 0033, and `hive` answers them with the same `Host`.

The window runs the module. Tests, screenshots, benchmarks and recordings may use
the linked game, and so may a game that needs the speed. A test plays the same
input both ways and compares.

**A game is two packages:** the game itself, which uses only `hive-api` (its tests
may use `hive`), and a launcher, the program that opens the window. Launchers are
a new layer, 6, above games: they may use `hive`, `hive-api` and games.

## Consequences

- Game tests stay quick and native, and a debugger works on game code.
- Engine crates can change their types without touching games.
- `BlockId`, `WorldPos` and a few more exist twice, with conversions in `hive`; the
  compiler rejects mixing them.
- The two ways can differ: a linked game uses the platform's `sin` and `cos`, a
  module its own, so positions agree closely, not bit by bit.
- Entry points and types added to the API need an encoding too, or the module
  build does not compile.
- What a game needs to know at the start (which world to open) reaches it as named
  text options, since a module has no command line.

## Alternatives considered

- **Modules only:** one path, but every game test compiles and hosts WebAssembly,
  and debugging is harder.
- **`hive-api` re-exporting the engine's types:** no duplicates, but a game would
  depend on engine crates, against ADR 0003.
- **Engine crates using `hive-api`'s types:** no duplicates either, but the
  published API would hold up changes inside the engine.
- **One package with the game and the launcher:** Cargo would build the engine into
  the module's dependencies.
