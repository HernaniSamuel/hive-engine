# 0003. Game code runs as WebAssembly modules behind a narrow API

Status: Accepted
Date: 2026-12-19

## Context

Games built on HIVE should be developed by iterating on a running game: change
the game's code, rebuild, and see the change without closing the game or
losing the world. The same game code must run on native and on the web, and
third parties should be able to extend games (mods) without being able to
crash or corrupt the engine.

The engine is free to change its internals for performance at any time
(ARCHITECTURE.md, "Goal"), so games must not depend on those internals.

## Decision

Game code is compiled to WebAssembly modules that the engine hosts:

- **Native:** the engine embeds a WebAssembly runtime (wasmtime is the
  first candidate).
- **Web:** the engine is itself WebAssembly; the browser instantiates the
  game module, bridged to the engine through JavaScript.

A module reaches the engine only through the **Game API** (contract 6 in
ARCHITECTURE.md), defined in the crate `hive-api`, which depends on no other
HIVE crate and is versioned on its own. Hot reload swaps the module between
two ticks.

From M0 on, before any module exists, the API that `hive` offers to games
follows the rules that let it cross a WebAssembly boundary later:

1. **Handles, not references.** Games name things by ids (`EntityId`,
   `BlockId`, `ChunkPos`), never by `&` or `&mut` into engine data.
2. **Fixed entry points.** The engine calls the game (`init`, `update` once
   per tick, event handlers); the game never hands the engine closures or
   trait objects to call back.
3. **Plain data.** Values crossing the API are flat structs, enums and
   slices of them, with no lifetimes, generics or pointers in them.
4. **Batch calls.** Each crossing has a cost, so operations take many items
   at once (place these blocks, query these positions).
5. **State outside the code.** Game state lives in engine-owned storage, or
   the module saves and restores it through entry points, so that it
   survives a reload.

Settled by M12's plan, with research: how the interface is defined (the
WebAssembly Component Model and WIT, or a hand-written ABI), the runtime, the
web bridge, the versioning scheme, and the cost budget of a call.

## Consequences

- Game code reloads without restarting, on native and web alike.
- Mods are sandboxed: a module touches only what the API gives it.
- One build of a game's code runs on every platform.
- Engine crates stay free to change; only `hive-api` must stay compatible.
- Every engine feature games use needs an API that fits the five rules,
  which is more design work per feature.
- Crossing the boundary costs time: engine hot paths (meshing, rendering,
  physics) stay in the engine, and games drive them with batch calls.
- Debugging game code inside a WebAssembly runtime is harder than native.
- The web bridge (engine and game as two modules joined by JavaScript) is
  the largest technical risk, and is researched first in M12.
- Until M12 the rules apply with no real boundary to enforce them; reviews
  check them instead.

## Alternatives considered

- **Games as Rust crates linked into the engine:** fastest, but no reload
  without a restart, no sandbox for mods. It remains how the sandbox works
  until M12, and may stay available for shipping games that need the speed.
- **Native hot patching of Rust code** (hot-lib-reloader, subsecond):
  reloads, but for development only, not on the web, and with no sandbox.
- **An embedded scripting language** (Lua, Rhai): easy reloading, but a
  second language, slower code, and no reuse of Rust's tooling.
