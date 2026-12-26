# 0034. Modules run on wasmtime, behind a crate of their own

Status: Accepted
Date: 2026-12-25

## Context

On native the engine must embed a WebAssembly runtime (ADR 0003). A dedicated
server hosts the game too, so the build of `hive` without a window needs it, and
that build may have only the dependencies its ADRs list. ARCHITECTURE.md keeps
code that differs by platform in `hive-platform` or `hive-jobs`.

Measured in a prototype (development machine, release), with a module of 32 KB:

| | wasmtime 48 | wasmi 2 (interpreter) |
|---|---|---|
| 10 000 steps of vector math | 0.31 ms | 2.7 ms |
| a call from the game to the engine | 0.07 µs | 0.06 µs |
| compiling the module | 5 to 10 ms | under 1 ms |
| crates in the dependency tree | 109 | 17 |
| size added to a program | 11 MB | 2 MB |
| first build | about 3 min | 46 s |

V8 takes 0.32 ms for the same steps.

## Decision

**wasmtime 48**, with only the features `runtime`, `cranelift`, `std` and
`parallel-compilation`. Every twelfth version is a long-term one, with 24 months
of security fixes, and 48 is the newest that builds with our Rust 1.95. We move
from one long-term version to the next.

It lives in a new crate, **`hive-module`** (layer 0), which compiles a module,
calls its exports and answers its imports, all as bytes (ADR 0033). It knows
nothing of games or worlds. On the web the same interface will use the browser's
WebAssembly (M12b); until then it says it is unsupported there. `hive` depends on
it in every build, the headless one included. It joins the crates where code may
differ by platform, and so does the module's side of `hive-api`, which exists only in
WebAssembly.

## Consequences

- Game code runs at nearly native speed, about as fast as in a browser.
- Changing the runtime touches one crate.
- A module cannot reach the engine's memory, files or network: it has only the
  imports the engine gives it.
- The first build after a clean takes minutes longer, and a program is about
  11 MB larger, a dedicated server's too.
- An endless loop in a module hangs the window, as it does in linked code.
  wasmtime can interrupt one, a browser cannot. Modding beyond M12, the first to
  run code its user did not write, decides.
- Platforms that forbid generating code (iOS, consoles) would need modules
  compiled ahead or an interpreter.

## Alternatives considered

- **wasmi:** small and quick to build, but game code runs about nine times slower,
  which grows with every entity a game has.
- **wasmer:** also compiles to native code; not measured. wasmtime was ADR 0003's
  first candidate and publishes a long-term support policy.
- **Inside `hive-platform`:** no new crate, but that crate is layer 3 and about the
  window and devices, which a server does without.
