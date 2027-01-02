//! Modules in Web Workers (ADR 0056): the engine built for `wasm32`, without
//! `client`, has the stages of hosted games run in the workers of its pool.
//! `tests/web_workers.rs` builds this and runs its export `run` in Node, with
//! `hive-jobs`' shim of the browser's `Worker`, and compares what it prints with
//! what the same games make on native. On native it is empty.
#![cfg(target_arch = "wasm32")]

use std::time::Duration;

use hive::{Module, ModuleGame, Options, Runner, TickRate, WorldPos};
use hive_jobs::{Jobs, PortableJob};
use js_sys::{Array, Function, Promise};
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen_futures::JsFuture;

// `hive-module` may not use `hive-jobs`, a crate of its own layer, so its cases
// run in a worker from here.
#[path = "../../hive-module/tests/cases/mod.rs"]
mod cases;
#[path = "../tests/worker/mod.rs"]
mod worker;

use cases::{for_each_case, for_each_web_case, web};
use worker::{BALL, FILLED, TRENCH, ball, chunks, text, trench};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console, js_name = log)]
    fn print(line: &str);
    #[wasm_bindgen(js_namespace = console, js_name = error)]
    fn print_error(line: &str);
    #[wasm_bindgen(js_name = setTimeout)]
    fn set_timeout(callback: &Function, milliseconds: u32);

    /// The module instances made on this thread so far.
    #[wasm_bindgen(js_namespace = hivePage)]
    fn instances() -> u32;
    #[wasm_bindgen(js_namespace = hiveShim, js_name = setProcessors)]
    fn set_processors(count: u32);
    /// The workers that answered that they are ready.
    #[wasm_bindgen(js_namespace = hiveShim, js_name = ready)]
    fn ready_workers() -> u32;
    /// The messages of jobs since the last call: each a worker and how many.
    #[wasm_bindgen(js_namespace = hiveShim, js_name = takeMessages)]
    fn take_messages() -> Array;
    /// The messages of shared bytes since the last call: each a worker, the
    /// number of the bytes and their length, or -1 to forget them.
    #[wasm_bindgen(js_namespace = hiveShim, js_name = takeShares)]
    fn take_shares() -> Array;
}

/// The workers of each pool here, with two processors more.
const WORKERS: u32 = 2;

/// The cases of `hive-module`, as a job: it gives how many passed, and a case
/// that fails is a panic of the job's.
struct Cases;

impl PortableJob for Cases {
    type Output = u32;

    fn run(&self) -> u32 {
        let mut passed = 0;
        macro_rules! shared {
            ($($case:ident)*) => {
                $(
                    cases::$case();
                    passed += 1;
                )*
            };
        }
        macro_rules! web_only {
            ($($case:ident)*) => {
                $(
                    web::$case();
                    passed += 1;
                )*
            };
        }
        for_each_case!(shared);
        for_each_web_case!(web_only);
        passed
    }

    fn encode(&self, _: &mut Vec<u8>) {}

    fn decode(_: &[u8]) -> Self {
        // Only a worker decodes a job.
        cases::IN_WORKER.set(true);
        Self
    }

    fn encode_output(passed: &u32, out: &mut Vec<u8>) {
        out.extend_from_slice(&passed.to_le_bytes());
    }

    fn decode_output(bytes: &[u8]) -> u32 {
        u32::from_le_bytes(bytes.try_into().expect("4 bytes"))
    }
}

/// Runs the cases of `hive-module` in a worker, and then the games: of the module
/// `fixture`, which is `hive-api`'s, with its ball, with its trench and with the
/// ball's panic, and of `first`, which `second` replaces while the world loads. Prints what
/// they made.
///
/// # Panics
///
/// If a case fails, after printing why.
#[wasm_bindgen]
pub async fn run(fixture: Vec<u8>, first: Vec<u8>, second: Vec<u8>) {
    // Without a hook, a panic is only the trap it ends in.
    std::panic::set_hook(Box::new(|info| print_error(&info.to_string())));
    set_processors(WORKERS + 2);
    module_cases().await;

    let [fixture, first, second] =
        [fixture, first, second].map(|wasm| Module::compile(&wasm).expect("a module"));
    for (name, options, center) in [("ball", ball(false), BALL), ("trench", trench(), TRENCH)] {
        let whole = stages_run_in_the_workers(&fixture, options, center).await;
        print(&format!("{name}: {whole}"));
    }
    let fault = a_panic_in_a_worker_pauses_the_game(&fixture).await;
    print(&format!("panic: {fault}"));
    let whole = a_reload_while_the_workers_run_the_old_module(&first, &second).await;
    print(&format!("reload: {whole}"));
}

async fn module_cases() {
    let jobs = Jobs::with_worker_script(hive_module::WORKER_SCRIPT);
    let mut group = jobs.group();
    group.submit_portable(Cases, |passed| passed);
    workers_are_ready().await;
    jobs.run_pending(Duration::ZERO);
    let passed = loop {
        if let Some(finished) = group.try_next() {
            break finished.value;
        }
        turn().await;
    };
    assert_eq!(jobs.threads(), WORKERS as usize, "no worker was lost");
    assert_eq!(jobs_sent(), 1);
    print(&format!(
        "the {passed} cases of hive-module pass in a worker"
    ));
}

/// The world around the chunk `center` of the fixture with `options`, all of it
/// made by the workers.
async fn stages_run_in_the_workers(fixture: &Module, options: Options, center: [i64; 3]) -> String {
    jobs_sent();
    take_shares();
    let before = instances();
    let mut runner = play(fixture, options);
    load(&mut runner, |runner| is_loaded(runner, center)).await;
    assert_eq!(runner.fault(), None);
    // The page has the game's own instance, which never runs a stage, and no
    // other: each chunk's stage ran in a worker.
    assert_eq!(instances(), before + 1);
    let (sent, wanted) = (jobs_sent(), chunks(center).count());
    assert!(sent >= wanted, "{sent} of {wanted}");
    // Each worker got the module and what its `hive_init` is given, once.
    assert_eq!(take_shares().length(), 2 * WORKERS);
    text(&runner, center)
}

/// The fault of the fixture's game, whose stage panics on a chunk.
async fn a_panic_in_a_worker_pauses_the_game(fixture: &Module) -> String {
    let before = instances();
    let mut runner = play(fixture, ball(true));
    load(&mut runner, |_| false).await;
    assert_eq!(instances(), before + 1);
    // The module's panic is none of the worker's own, which goes on.
    assert_eq!(ready_workers(), WORKERS);
    runner.fault().expect("paused").to_string()
}

/// The world of `second`, which replaces `first` when the workers have jobs of
/// it and none has answered.
async fn a_reload_while_the_workers_run_the_old_module(first: &Module, second: &Module) -> String {
    jobs_sent();
    take_shares();
    let before = instances();
    let mut runner = play(first, Options::new());
    runner.step();
    workers_are_ready().await;
    runner.run_jobs(Duration::ZERO);
    assert!(jobs_sent() > 0, "the workers have jobs of the first");
    runner.reload(second).expect("the second starts");
    load(&mut runner, |runner| {
        // What the first made is in view until the second's is there.
        let made = |at: WorldPos| runner.world().block(at).index() == 2;
        is_loaded(runner, FILLED) && chunks(FILLED).all(made)
    })
    .await;
    assert_eq!(runner.fault(), None);
    assert_eq!(instances(), before + 2);

    // The workers were sent both, and told to forget the first once nothing was
    // left to make with it.
    runner.run_jobs(Duration::ZERO);
    let shares: Vec<f64> = take_shares()
        .iter()
        .map(|share| Array::from(&share).get(2).as_f64().expect("a length"))
        .collect();
    let forgotten = shares.iter().filter(|&&length| length < 0.0).count();
    assert_eq!(
        (shares.len() - forgotten, forgotten),
        (4 * WORKERS as usize, 2 * WORKERS as usize)
    );
    text(&runner, FILLED)
}

fn play(module: &Module, options: Options) -> Runner<ModuleGame> {
    let game = ModuleGame::new(module, options).expect("it instantiates");
    Runner::new(game, TickRate::DEFAULT).expect("the game starts")
}

fn is_loaded(runner: &Runner<ModuleGame>, center: [i64; 3]) -> bool {
    chunks(center).all(|first| runner.world().is_loaded(first))
}

/// Ticks `runner` until its world is as `done` says, or the game is paused. The
/// shim ends Node if that never comes.
async fn load(runner: &mut Runner<ModuleGame>, done: impl Fn(&Runner<ModuleGame>) -> bool) {
    // The first tick asks for the world: before it, every chunk is there, empty.
    loop {
        runner.step();
        if done(runner) || runner.fault().is_some() {
            return;
        }
        // Until then, this thread would run the jobs itself.
        workers_are_ready().await;
        runner.run_jobs(Duration::ZERO);
        turn().await;
    }
}

/// Waits for the workers of the one pool there is, which its first job starts.
async fn workers_are_ready() {
    while ready_workers() < WORKERS {
        turn().await;
    }
}

/// The jobs sent to workers since the last call.
fn jobs_sent() -> usize {
    take_messages()
        .iter()
        .map(|message| Array::from(&message).get(1).as_f64().expect("a count") as usize)
        .sum()
}

/// Gives the thread back to the event loop, for the workers' messages to come.
async fn turn() {
    let turn = Promise::new(&mut |resolve, _| set_timeout(&resolve, 1));
    let turned: Result<JsValue, JsValue> = JsFuture::from(turn).await;
    turned.expect("a timer does not fail");
}
