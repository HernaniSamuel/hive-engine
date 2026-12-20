# 0008. Metrics are recorded explicitly, by our own recorder

Status: Accepted
Date: 2026-12-20

## Context

Contract 5 of ARCHITECTURE.md: every system reports its time per frame under
a stable name, and optimization claims are backed by those numbers. The
systems that report sit in layers 2 and 3, which cannot depend on
`hive-platform`, the owner of time; `std::time::Instant` panics on
`wasm32-unknown-unknown`. From M7 some work runs on worker threads. The
algorithms behind swappable traits (`Mesher`) should stay pure functions, so
every implementation is tested and measured the same way.

## Decision

`hive-diagnostics` (layer 0) owns the metrics, written by us:

- **Names** are constants, `Metric::new("render.ui")`: lowercase segments
  joined by dots, checked by a `const fn`: declared as a `const`, as names
  are, a malformed name does not compile (elsewhere it panics).
- **Time** comes from `Stopwatch`, built on `web-time` (the crate behind
  `hive_platform::time`), so the crate has no `cfg` of its own.
- **Recording is explicit:** a `Metrics` value is passed as `&mut Metrics`
  to whoever records. There is no global or thread-local recorder.
- **The caller times a system**, at the system's boundary. Only a system
  with parts worth showing (`render.acquire`, `render.ui`) takes `&mut
  Metrics` itself. Work done on another thread (M7) returns its timings with
  its result, and the job system records them.
- **Statistics** are per name, over the last second: mean and maximum.

## Consequences

- No hidden state: a test builds a `Metrics`, runs a system and reads it.
- Algorithm traits stay free of metrics; their callers time them.
- A function that reports sub-scopes gains a parameter.
- No timeline or flame graph. A deep profiler (Tracy, puffin) can be added
  later beside the metrics, without changing their names.

## Alternatives considered

- **puffin:** a timeline profiler with an egui viewer, but a global recorder
  per thread, and a dependency for what a few hundred lines do.
- **tracing, with a subscriber that adds up span times:** the ecosystem's
  standard, but heavy and generic for per-frame timings, and its spans
  reach a global subscriber.
- **A thread-local recorder of our own:** no extra parameters, but hidden
  state, and work on job threads still needs merging.
