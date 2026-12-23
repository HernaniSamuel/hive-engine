# 0020. Background jobs on our own pool, over shared chunks

Status: Accepted
Date: 2026-12-22

## Context

Contract 2 of ARCHITECTURE.md: heavy work is submitted as jobs, on threads on
native and time-sliced on the web, and systems never spawn threads. M7 moves
generation and meshing there; lighting and saves follow. On the development
machine a surface chunk takes 0.11 ms to generate and about 0.27 ms to mesh,
and a chunk's blocks are 64 KiB.

ADR 0014 left open how a mesh job reads a chunk and its six neighbours, since
a job cannot borrow the `World`. What is most urgent changes as the camera
moves. `wasm32-unknown-unknown` has no threads without a nightly toolchain and
special HTTP headers.

## Decision

`hive-jobs` (layer 0) is our own small pool, on `std` and `web-time`:

- **`Jobs`** is a cloneable handle to a first-in, first-out queue. On native,
  worker threads (the machine's logical processors less 2, between 1 and 8)
  start with the first job. On the web, or if no thread can start, it is
  *inline*: jobs run in `run_pending(budget)`, which the loop calls once a
  frame and which starts no new job once the budget is spent.
- **`JobGroup<T>`** submits closures that return a `T` and hands back each
  result with the time its job took. Each system has its own group.
- **No priorities and no cancelling.** A system keeps its own ordered list of
  what it wants and has only a few jobs in flight, so a change of mind costs
  at most those; it drops results it no longer wants.
- A job is **pure**: owned or shared input, a returned value, no lock on
  engine state. It should take about 1 ms at most, since the web cannot
  interrupt one. A job's panic reaches whoever takes its result.

**Chunks are shared.** `hive-world` stores each chunk behind an `Arc`. A job
holds clones of the `Arc`s it reads; a write to a chunk that a job still holds
copies it first (`Arc::make_mut`), so a job sees blocks that never change.

## Consequences

- Taking the input of a mesh job is seven reference counts, not 450 KB.
- An edit copies 64 KiB if a job holds that chunk, and nothing otherwise.
- When a job finishes depends on the machine: whoever takes results decides
  what that may influence (ADR 0021 for the world).
- **This amends ADR 0008**, which says the job system records the timings of
  its jobs. `hive-jobs` cannot see `hive-diagnostics`, in the same layer, so it
  only measures them, and whoever takes a result records its time. The rest of
  ADR 0008 stands.
- The headless build of `hive` gains `hive-jobs`; the `headless` gate allows it.
- On the web, generation and meshing still share the frame's thread. Web
  Workers can come later behind the same interface.

## Alternatives considered

- **rayon:** work stealing suits splitting one computation that is waited for;
  we submit independent work and collect it later, and the web would still
  need our own path.
- **An async runtime:** for waiting on input and output, not for computing.
- **Copying the seven chunks for each job:** simplest, but 450 KB per mesh.
- **A lock around the world:** jobs would stall the tick, and the tick the jobs.
- **Priorities in the pool:** they go stale when the camera moves, and need a
  way to be updated.
