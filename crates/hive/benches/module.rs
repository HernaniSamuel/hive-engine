//! Benchmark of a hosted game against the same game linked (ADR 0015, 0033):
//! run it with `cargo bench -p hive --bench module`.
//!
//! The game is the fixture of `hive-api`'s example `module_fixture`, built as a
//! module for `hosted` and included as source for `linked`. `tick/*` is one
//! tick that makes 10 calls to the engine, and `present/*` one `present` with
//! one cube. M12a asks for a hosted tick at most 20 µs above the linked one,
//! and a hosted `present` at most 10 µs above it. A hosted tick here includes
//! its share of the state taken every second.

// The criterion macros generate undocumented public items.
#![allow(missing_docs)]
// Clippy exempts `unwrap` only inside `#[test]` functions; a benchmark may
// stop at the first error, as a test does.
#![allow(clippy::unwrap_used)]

use criterion::{Criterion, criterion_group, criterion_main};
use hive::{Frame, Module, ModuleGame, Options, Program, Runner, TickRate};

#[path = "../tests/support/fixture.rs"]
mod build;
// The fixture is written to be a crate of its own.
#[allow(unreachable_pub)]
#[path = "../../hive-api/examples/module_fixture.rs"]
mod fixture;

fn options() -> Options {
    Options::new().with("calls", "10")
}

/// Measures the tick and the `present` of the game of `runner`, under `name`.
fn measure<P: Program>(c: &mut Criterion, name: &str, mut runner: Runner<P>) {
    let mut group = c.benchmark_group("tick");
    group.bench_function(name, |b| b.iter(|| runner.step()));
    group.finish();
    let mut frame = Frame::default();
    let mut group = c.benchmark_group("present");
    group.bench_function(name, |b| b.iter(|| runner.present(&mut frame)));
    group.finish();
    assert!(runner.fault().is_none(), "{:?}", runner.fault());
    assert_eq!(frame.cubes.len(), 1);
}

fn bench_module(c: &mut Criterion) {
    let linked = Runner::new(fixture::create(&options()), TickRate::DEFAULT).unwrap();
    measure(c, "linked", linked);
    let module = Module::compile(&build::wasm()).unwrap();
    let game = ModuleGame::new(&module, options()).unwrap();
    measure(c, "hosted", Runner::new(game, TickRate::DEFAULT).unwrap());
}

criterion_group!(benches, bench_module);
criterion_main!(benches);
