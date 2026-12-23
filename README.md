# HIVE — Highly Impressive Voxel Engine

A Rust voxel engine for native and web games, aiming at shaderpack-level
graphics as built-in features, with every subsystem optimizable on its own.

Early development: a sandbox to fly over generated, textured terrain, on
desktop and in the browser. See [docs/ROADMAP.md](docs/ROADMAP.md).

## Prerequisites

`cargo test` and the quality gate need a GPU or a software adapter (WARP on
Windows, lavapipe on Linux); without one the tests fail by design.

The quality gate also needs [Node](https://nodejs.org) 18 or later on `PATH`:
its `worldgen-wasm` gate runs the world generator compiled to WebAssembly and
compares its chunks with native's.

## Running the sandbox

The sandbox is the test game. It opens on hills of grass, dirt and stone that
never end, generated from a seed around the camera, on a background whose hue
turns once every 10 seconds. The debug panel has sliders for the terrain's seed,
amplitude, wavelength, octaves and roughness, which regenerate it from the
camera outwards, and for the view distance (4 to 16 chunks of 32 m).
`--world shapes` opens one chunk of test shapes instead (a checkerboard
floor, a staircase and a sphere, textured: stone, dirt, brick and grass). The
debug panel's `chunk borders` toggle shows or hides the chunks' edges, and
`textures` off shows each block type in a flat color. P pauses and resumes the
hue; I turns interpolation between ticks off and on. A left click captures the
mouse: move it to look, W/A/S/D to fly, Space and Left Shift to go up and down,
Left Control to fly four times faster, Escape to release the mouse.

Desktop:

```sh
cargo run -p sandbox
cargo run -p sandbox -- --world shapes  # the chunk of test shapes
cargo run -p sandbox -- --tick-rate 2   # 2 ticks/s: the steps show
```

The web build always opens the terrain.

Web, in a browser with WebGPU (a current Chrome or Edge; Firefox and Safari
when WebGPU is on). Install [Trunk](https://trunkrs.dev) once, then serve from
the repository root:

```sh
trunk -C examples/sandbox serve
```

This repository pins Rust 1.95.0 (`rust-toolchain.toml`), older than the Rust
that current Trunk releases need to compile, so `cargo install trunk` run
inside it fails. Install Trunk instead from its prebuilt binary (the
[GitHub releases](https://github.com/trunk-rs/trunk/releases), put on your
`PATH`), or build it with a newer toolchain:
`cargo +stable install trunk --locked`.

Click the canvas once to give it the keyboard. Once a second the log (the
browser console on the web) prints ticks, frames and the most ticks run in
one frame.

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — crates, layers and contracts
- [docs/adr/](docs/adr/) — why things are the way they are
- [CLAUDE.md](CLAUDE.md) — workflow and quality gate
