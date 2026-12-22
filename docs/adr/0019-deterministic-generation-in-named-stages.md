# 0019. Deterministic generation in named stages

Status: Accepted
Date: 2026-12-22

## Context

ADR 0004 (rule 6) requires the same terrain from the same seed on native and
web, without library `sin`, `exp` or `pow` and without randomly ordered
collections. The roadmap wants generation as ordered stages (terrain, later
caves, ores, structures), each with its own seed, so that stages from games
and mods fit in without shifting the others. The tests ran only on native.

Rust's `+ - * /`, `sqrt`, `floor` and conversions on `f32` and `f64` are
exact IEEE 754 operations on both targets, and the compiler does not fuse
them. A prototype noise built from them gave the same hash of 160 000 heights
on x86-64 and as WebAssembly in Node.

## Decision

**Stages.** A `Generator` runs an ordered list of `Stage`s over one chunk:

```rust
pub trait Stage: Send + Sync {
    fn name(&self) -> &str; // `namespace:name`, unique in a generator
    fn run(&self, context: &StageContext, blocks: &mut ChunkBlocks);
}
```

A stage sees the chunk's position, what earlier stages wrote in that chunk,
and two seeds: `context.stage_seed()`, from the world's seed and the stage's
name, for fields that must continue across chunk borders (noise); and
`context.chunk_seed()`, which adds the chunk's position, for choices made
inside one chunk. No stage draws from a shared random sequence, so adding,
removing or reordering stages never changes another stage's seeds.

**Math.** Noise, hashing and seed derivation are our own code in
`hive-worldgen` (gradient noise in `f64`; FNV-1a for names, SplitMix64 to
mix). Floats use only the operations above. A `clippy.toml` in the crate
refuses the others, `mul_add`, `HashMap` and `HashSet`.

**Test.** Hashes of fixed chunks are committed. `cargo test` checks them on
native; a new gate, `worldgen-wasm`, compiles the same cases to WebAssembly
(in release, as the web build is) and checks them with **Node**, whose engine (V8) is Chrome's. Node becomes a
requirement of the quality gate; no crate is added.

## Consequences

- Any change of the output fails a test, so it is always deliberate. Until
  saves exist (M11) the hashes may be updated freely, saying so in the commit;
  M11 decides how a save names the generator that made it.
- The gate proves V8 and one native CPU, not Firefox or Safari; the standard
  requires the same results there.
- A stage writes only its own chunk. Structures that cross borders need a
  rule of their own, decided with the first such stage.
- Dimensions stay possible: a dimension's seed can be derived from the world's
  seed and the dimension's name, the same way as a stage's.
- We maintain a small noise implementation.

## Alternatives considered

- **A noise crate (`noise`, `fastnoise-lite`):** more kinds of noise, but an
  update could change every world, and we would have to audit its math.
- **Fixed-point integers:** deterministic by construction, but harder to
  write and read, for no gain over exact IEEE operations.
- **One random sequence per chunk shared by the stages:** simplest, but each
  new stage shifts all later ones.
- **`wasm-bindgen-test`:** the usual runner, but one more crate, a tool whose
  version must match, and Node or a browser as well.
- **A WebAssembly interpreter in `cargo test` (wasmi):** no Node, but a new
  dependency, and it does not test a browser's engine.
