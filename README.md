# HIVE — Highly Impressive Voxel Engine

A Rust voxel engine for native and web games, aiming at shaderpack-level
graphics as built-in features, with every subsystem optimizable on its own.

Early development: a window that clears to a color. See
[docs/ROADMAP.md](docs/ROADMAP.md).

## Running the sandbox

The sandbox is the test game: the window is cleared to a color whose hue turns
once every 10 seconds. Space pauses and resumes it; I turns interpolation
between ticks off and on.

Desktop:

```sh
cargo run -p sandbox
cargo run -p sandbox -- --tick-rate 2   # 2 ticks/s: the steps show
```

Web, in a browser with WebGPU (a current Chrome or Edge; Firefox and Safari
when WebGPU is on). Install [Trunk](https://trunkrs.dev) once, then serve:

```sh
cargo install trunk --locked
trunk serve examples/sandbox/index.html
```

Click the canvas once to give it the keyboard. Once a second the log (the
browser console on the web) prints ticks, frames and the most ticks run in
one frame.

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — crates, layers and contracts
- [docs/adr/](docs/adr/) — why things are the way they are
- [CLAUDE.md](CLAUDE.md) — workflow and quality gate
