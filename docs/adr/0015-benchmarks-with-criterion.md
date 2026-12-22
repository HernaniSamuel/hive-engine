# 0015. Benchmarks with criterion

Status: Accepted
Date: 2026-12-21

## Context

M4 adds the first benchmark (the meshers). Phase 2 is a series of
optimizations, each started by recording the current number and done when
the new number beats it, and CLAUDE.md asks for numbers before and after in
the commit body of every performance claim. Algorithm variants live side by
side, "measured by the same benchmark". The harness chosen now is the one
every later benchmark uses.

## Decision

Benchmarks use **criterion 0.8** (`default-features = false, features =
["cargo_bench_support"]`: no rayon, no plotting), as a dev-dependency of the
crate they measure, in `crates/<crate>/benches/<name>.rs` with `harness =
false`. One benchmark per swappable trait, with every implementation listed
in it over the same inputs, so that a new variant is one more line.

A run is `cargo bench -p <crate>` on a release build (the `bench` profile).
Before and after numbers come from criterion's baselines: `cargo bench -p
<crate> -- --save-baseline before` on the old commit, then `-- --baseline
before` on the new one; the commit body quotes the medians and the change
criterion reports, with the machine they were measured on.

The quality gate does not run benchmarks (they take minutes and need a quiet
machine); `clippy --all-targets` compiles them, so they never rot.

## Consequences

- Statistics (outliers, confidence intervals) and saved baselines come with
  the tool; nothing of our own to maintain.
- Compile time of the benchmarks grows by criterion's dependencies, on
  native only: dev-dependencies are not built for `wasm32` by the gate.
- A crate with benchmarks sets `[lib] bench = false`; without it `cargo bench
  -p <crate> -- --save-baseline before` hands criterion's flags to libtest,
  which refuses them.
- `--baseline` panics (criterion 0.8.2) when a measurement has no saved
  baseline, as those of a newly added variant; `--baseline-lenient` runs it
  without a comparison.
- Benchmarks measure native code; web performance is read from the
  `hive-diagnostics` metrics in a browser.
- Numbers from different machines are not comparable: a claim names its
  machine.

## Alternatives considered

- **divan:** lighter and quicker to compile, but no saved baselines to
  compare against, which is what every phase 2 item needs.
- **Our own harness (`Instant`, median):** no dependency, but no statistics
  and no baselines, and code of ours to keep.
