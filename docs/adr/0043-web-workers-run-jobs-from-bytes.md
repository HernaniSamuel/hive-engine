# 0043. Web Workers run jobs from bytes, in copies of the program

Status: Accepted
Date: 2026-12-28

## Context

On the web, generation and meshing share the frame's thread, 4 ms a frame (ADR
0020). ADR 0020 left Web Workers for later, "behind the same interface". That
interface takes a Rust closure over shared chunks, and a closure can reach a worker
only if both share their memory.

Sharing memory needs the target feature `atomics`: nightly only, with the standard
library built again, in the Rust documentation read for this ADR. The page must also be
served with two HTTP headers (COOP and COEP), which not every host lets one set. Without
it, a worker has a memory of its own and gets copies.

A prototype of the second way flew the first 10 s of the recorded flight in Brave
(development machine, 1080p, one run a case, 4 workers against none). "Slowed" is the
browser slowing the page's thread 4 times, **but not the workers**, so a slow
computer gains less than the slowed column says:

| | as is | slowed |
|---|---|---|
| view loaded | 1.18 → 0.97 s | 4.5 → 1.5 s |
| a frame's work, 95th percentile | 4.5 → 1.2 ms | 10.8 → 4.5 ms |
| a frame's work, 99th percentile | 7.1 → 3.4 ms | 14.9 → 15.4 ms |
| the page's thread, a frame, messages included | 0.97 → 0.96 ms | 4.1 → 3.7 ms |

With one message a job instead of a batch, a page slowed so spent more on messages
than on running the jobs itself.

## Decision

**Copies, not shared memory.** A worker runs a second instance of the page's own
compiled program (`wasm_bindgen::module()`), so any job in the program can run there
and there is no second file to build or serve. The worker's script is embedded and
started from a `Blob`, as the microphone's is (ADR 0029). It gives the program imports
that throw, never calls its start function, and calls four exports of `hive-jobs`.

**A job that can move is data.** Beside closures, `JobGroup` takes a `PortableJob`: a
type that runs, and that turns itself and its output into bytes and back. Natively it
runs as a closure does, with no bytes made. On the web it is sent to a worker once one
is ready, many jobs to a message. A closure stays on the page's thread.

**Which code to run is sent as a function's number**, its place in the program's table
of functions, the same in every instance of one program. Turning the number back into a
function is the one `unsafe` operation.

**Workers are never required.** Until one is ready, and where none starts, jobs run on
the page's thread as before. A job is pure, so the page keeps each one it sent until
the result comes, and can run it again itself.

This amends ADR 0020: on the web, jobs are no longer all inline.

## Consequences

- Stable Rust, and any static host. A page whose security policy forbids workers from
  a `blob:` plays as today.
- Dearer generation (biomes) falls on the workers, not on the frame.
- Each new kind of heavy job needs an encoding, with a test that it survives the trip.
  One that is forgotten still works, on the page's thread.
- The bytes live inside one running program: they are no format, have no version and
  are never stored or sent elsewhere.
- Code run by a job must not call the browser: no clock, no log, no `web-sys`. The gate
  runs the generator and the meshers in Node with imports that throw; the few lines
  around them in `hive` fail only in a browser, where the benchmark's script says so.
- A job that panics in a worker ends the page, with its message, once its result is
  taken. That is what a panic does in a web build, which cannot catch one.
- A worker takes at least 2.4 MiB, the program's memory as it starts, plus its jobs'.
- The slowest frames stay: they are the page storing and listing chunks that arrive.
- Generation stages written by mods (the phase "Mods and entities") will need their
  module started in each worker too. The script can be sent one.

## Alternatives considered

- **Shared memory:** no copies and one kind of job, but a nightly toolchain for the
  whole engine and a condition on every host. Not prototyped. If threads reach stable
  Rust, closures could run in workers and `PortableJob` go.
- **A second, smaller program for the workers:** less memory each, but another file for
  every launcher to build and serve, and a list of jobs kept in step by hand.
- **The page's generated JavaScript in the worker:** the usual way, but it runs `main`,
  which opens the window, and its address changes at each build.
- **Longer slices on the page's thread:** loads sooner, and makes every frame later.
