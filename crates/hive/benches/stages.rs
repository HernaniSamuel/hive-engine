//! Benchmark of the stages of generation a game writes (ADRs 0015, 0056, 0059 and
//! 0060): run it with `cargo bench -p hive --bench stages`.
//!
//! Each `view/<game>/<threads>` starts a game, asks for the terrain within 12
//! chunks of chunk (0, 4, 0) and takes all of it into the world: the 9171
//! chunks that a player sees at the sandbox's view distance, and the one around
//! them, of the biomes, trees and sea of the `load` benchmarks of
//! `hive-worldgen`. The jobs run on 1 and on 4 threads.
//!
//! - `none`: the engine's land alone.
//! - `linked`: with the stage `fixture:ball` of the fixture of `hive-api`
//!   (`module_fixture`), linked into the program: a ball 80 blocks wide in each
//!   cell of 8×8 chunk columns, which touches at least 100 of those chunks (a
//!   test of `hive` counts them).
//! - `hosted`: the same as a module. M23a asks for at most 1.3 times `none` and
//!   1.2 times `linked`.
//! - `linked-trench` and `hosted-trench`: with the stage `fixture:trench` in place
//!   of the ball, which plans a map, four regions of it in this view, and has its
//!   say in the ground of every chunk column: it digs a trench in one of each 16
//!   rows of them. M23b asks for at most 1.35 times `none`, hosted.
//!
//! What is timed has the start of each thread's copy of the stages, some
//! milliseconds for a module, which a game pays once. The start of the game
//! itself and its end are left out.

// The criterion macros generate undocumented public items.
#![allow(missing_docs)]
// Clippy exempts `unwrap` only inside `#[test]` functions; a benchmark may
// stop at the first error, as a test does.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use hive::{BlockId, Module, ModuleGame, Options, Program, Runner, TickRate, WorldPos};

#[path = "../tests/support/fixture.rs"]
mod build;
// The fixture is written to be a crate of its own.
#[allow(unreachable_pub)]
#[path = "../../hive-api/examples/module_fixture.rs"]
mod fixture;

/// The first block the fixture declares, which its balls and the floors of its
/// trenches are made of and nothing else of this world is.
const WRITTEN: BlockId = BlockId::new(1);

/// The view, and no call of the fixture's own in its tick.
fn options() -> Options {
    Options::new()
        .with("terrain", "1")
        .with("land", "load")
        .with("view", "0:4:0:12")
        .with("calls", "0")
}

/// Loads the view of `runner`, whose game just started, and gives it back, so
/// that its end is not timed.
fn load<P: Program>(mut runner: Runner<P>) -> Runner<P> {
    runner.step();
    runner.finish_loading();
    runner
}

/// Whether the stage wrote or chose a block that is loaded: on a grid of 16 by 4
/// blocks, half the width of a trench, from under the lowest land to the middles
/// of the balls.
fn has_written<P: Program>(runner: &Runner<P>) -> bool {
    let line = |step| (-384..=384).step_by(step);
    let mut columns = line(16).flat_map(|x| line(4).map(move |z| (x, z)));
    columns
        .any(|(x, z)| (-64..=232).any(|y| runner.world().block(WorldPos::new(x, y, z)) == WRITTEN))
}

/// Measures the games that `game` makes, which have a stage or none, under
/// `name`, on each number of threads.
fn measure<P: Program>(c: &mut Criterion, name: &str, staged: bool, game: impl Fn() -> P) {
    let mut group = c.benchmark_group("view");
    // Each sample is some tenths of a second.
    group
        .sample_size(20)
        .measurement_time(Duration::from_secs(10));
    for threads in [1, 4] {
        let start = || Runner::with_threads(game(), TickRate::DEFAULT, threads).unwrap();
        let loaded = load(start());
        assert!(loaded.fault().is_none(), "{:?}", loaded.fault());
        assert_eq!(has_written(&loaded), staged, "{name}");
        drop(loaded);
        group.bench_function(format!("{name}/{threads}"), |b| {
            b.iter_batched(start, load, BatchSize::PerIteration);
        });
    }
    group.finish();
}

fn bench_stages(c: &mut Criterion) {
    let module = Module::compile(&build::wasm()).unwrap();
    measure(c, "none", false, || fixture::create(&options()));
    for (stage, suffix) in [("ball", ""), ("trench", "-trench")] {
        let with = || options().with(stage, "1");
        measure(c, &format!("linked{suffix}"), true, || {
            fixture::create(&with())
        });
        measure(c, &format!("hosted{suffix}"), true, || {
            ModuleGame::new(&module, with()).unwrap()
        });
    }
}

criterion_group!(benches, bench_stages);
criterion_main!(benches);
