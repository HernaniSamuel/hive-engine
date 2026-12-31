# 0056. Stages of games run in copies of the game, inside the generation jobs

Status: Accepted
Date: 2026-12-31

Amends 0003, 0019, 0020, 0033, 0036 and 0043.

## Context

A game's stage must run where chunks are made: in jobs, on several threads or in Web Workers,
apart from the tick (ADRs 0020, 0043). A game is one value that belongs to the simulation, and
a module's instance runs on one thread at a time. A worker runs a copy of the page's program
whose imports all throw, so it cannot reach the browser's WebAssembly today.

A prototype put floating islands over the sandbox's land (9171 chunks, 223 of them touched):
64 ms with 8 threads against 48 without them, and 269 against 223 with one. A fresh copy of the
sandbox's module takes some 1 to 4 ms to start and 4.3 MiB. In Node, a call from a copy of a
program through its script into another module, with 64 KiB back, took 1.2 µs.

## Decision

**`Game::stages`** gives, once after `init`, a value of the trait `Stages`, or nothing. It holds
what `init` learned, such as block ids, and never the state of the game: a stage depends on the
definition and the place alone (ADR 0051). **Each thread that makes chunks has a copy of its
own.** Linked, it is `Stages::copy`; hosted, another instance of the module, on which `hive_init`
ran with the same request. `Stages::start` gives a copy the definition before its first chunk and
at each change, so it may keep what it works out until the next `start`.

**A stage is given one chunk** (`Stages::run`). It can read the blocks that earlier stages wrote,
which cross only if it asks, and ask for the ground of any column, or of a whole chunk column at
once. It answers "untouched", one block, or all 32 768 ids. The engine checks every id.

**In a Web Worker**, `hive-jobs` hands each worker shared bytes once (the module and what its
`init` is given), and lets a few named imports of the program be answered by a script.
`hive-module` has that script: it runs modules inside the worker as it does on the page.

**A stage that fails pauses the game**, as a failed tick does (ADR 0036), and its chunk is not
stored, also while the world first loads. Only the running module's stages do: an error that
arrives from a module already replaced does not. A linked game's panic still ends the program.
There is no time limit, as for the tick (ADR 0034): the panel's `worldgen` shows what stages cost.

**The ABI's number goes from 4 to 5**; the module gains `hive_stages` and `hive_stage`.

## Consequences

- Rule 2 of ADR 0003 holds across the boundary, where these are fixed exports. A linked game
  hands the engine a value, as it already does with the game itself.
- What one copy works out, the others work out again. The region maps of M23b, which the
  engine keeps, are the answer for what is dear.
- Up to 9 copies on native and 4 workers, each with the module's memory: 40 MB for the sandbox.
- The first job of each copy also starts it, 1 to 4 ms where ADR 0020 asks for about 1, once a
  thread and a reload. In a browser without workers that is one longer frame.
- Copies agree only if `init` depends on nothing but its options, the tick rate and the known
  names, and a stage uses no platform-dependent math. Inside a module that math is the module's
  own; a linked game's `sin` may differ (ADR 0035).
- The names of the imports the script answers follow from how `wasm-bindgen` writes them; a test
  in Node fails if an update changes that.
- On the web, the stages of a linked game run on the page's thread: a value cannot travel.
- Several mods: each has its own copies; the order of their stages is for "Mods and entities".

## Alternatives considered

- **The tick writes the chunks:** no copies, but generation would wait for ticks, on one thread.
- **One instance behind a lock:** one memory, but the threads would wait for each other.
- **The module calls the engine for each block:** 32 768 calls of 0.05 µs, against one copy.
- **A declared range of heights, to skip chunks:** saved 2 of 52 ms in the prototype.
- **The page's thread runs the stages on the web:** no bridge, but generation is what M16 took
  off that thread.
- **Sending the compiled module to the workers:** saves a compilation of some milliseconds in
  each, but a value of JavaScript would have to pass between two crates of layer 0.
