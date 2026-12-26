//! The game's module hosted in the browser's engine: the engine built for
//! `wasm32`, without `client`, playing the script of `tests/script`. The
//! launcher's tests (`examples/sandbox/src/hosted_tests.rs`) build this and run
//! it in Node, whose engine (V8) is Chrome's, giving it the bytes of
//! `sandbox_game.wasm`; on native it is empty.
#![cfg(target_arch = "wasm32")]

use hive::Module;
use wasm_bindgen::prelude::wasm_bindgen;

#[path = "../tests/script/mod.rs"]
mod script;
#[path = "../tests/script/transcript.rs"]
mod transcript;

/// Reloads that [`times`] measures: the M12b plan's "Done when", which compares
/// the memory at the 100th and at the 200th.
const RELOADS: u32 = 200;

/// The most the median of a `Runner::step` and of a `Runner::reload` may take,
/// in milliseconds, and the most the process may grow from the 100th reload to
/// the 200th, in MB: the M12b plan's "Done when". A leaked instance has at
/// least 1 MB of memory, so 100 of them are far above the last.
const MAX_STEP_MS: f64 = 0.1;
const MAX_RELOAD_MS: f64 = 5.0;
const MAX_GROWTH_MB: f64 = 20.0;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console, js_name = log)]
    fn print(line: &str);
    #[wasm_bindgen(js_namespace = console, js_name = error)]
    fn print_error(line: &str);

    /// Milliseconds since the program started, with fractions.
    #[wasm_bindgen(js_namespace = performance)]
    fn now() -> f64;
    /// Node's, with `--expose-gc`.
    #[wasm_bindgen(js_name = gc)]
    fn collect_garbage();

    type MemoryUsage;
    #[wasm_bindgen(js_namespace = process, js_name = memoryUsage)]
    fn memory_usage() -> MemoryUsage;
    /// The resident memory of the process, in bytes.
    #[wasm_bindgen(method, getter)]
    fn rss(this: &MemoryUsage) -> f64;
}

fn compile(bytes: &[u8]) -> Module {
    // Without a hook, a panic is only the trap it ends in.
    std::panic::set_hook(Box::new(|info| print_error(&info.to_string())));
    Module::compile(bytes).expect("the game's module compiles")
}

/// Prints what the script leaves, with a reload in the middle
/// ([`transcript::text`]).
///
/// # Panics
///
/// If the module does not run, after printing why.
#[wasm_bindgen]
pub fn run(module: &[u8]) {
    let module = compile(module);
    let (played, files) = transcript::record(&module);
    print(transcript::text(&played, &files).trim_end());
}

fn median(times: &mut [f64]) -> f64 {
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

/// Times each tick of the script and then [`RELOADS`] reloads, a tick after
/// each, and prints the medians and the growth of the process's memory.
///
/// # Panics
///
/// If the module does not run, or a number is above its limit.
#[wasm_bindgen]
pub fn times(module: &[u8]) {
    let module = compile(module);
    let mut runner = transcript::hosted(&module);
    let mut steps = Vec::new();
    script::play(&mut runner, |runner, _| {
        let start = now();
        runner.step();
        steps.push(now() - start);
    });
    let mut reloads = Vec::new();
    let mut resident = Vec::new();
    for reload in 1..=RELOADS {
        let start = now();
        runner.reload(&module).expect("the module reloads");
        reloads.push(now() - start);
        runner.step();
        assert!(runner.fault().is_none(), "{:?}", runner.fault());
        runner.finish_loading();
        if reload == RELOADS / 2 || reload == RELOADS {
            // Twice: after one, what it freed is still partly resident, and
            // two readings of a process that does not grow differ by 15 MB;
            // after two, by about 1 MB at most (Node 22, Windows).
            collect_garbage();
            collect_garbage();
            resident.push(memory_usage().rss() / 1e6);
        }
    }
    let step = median(&mut steps);
    let reload = median(&mut reloads);
    let growth = resident[1] - resident[0];
    print(&format!(
        "median Runner::step: {step:.4} ms over {} ticks",
        steps.len()
    ));
    print(&format!(
        "median Runner::reload: {reload:.3} ms over {RELOADS} reloads"
    ));
    print(&format!(
        "resident memory: {:.1} MB at reload {}, {:.1} MB at reload {RELOADS}, {growth:+.1} MB",
        resident[0],
        RELOADS / 2,
        resident[1]
    ));
    assert!(step <= MAX_STEP_MS, "a step takes {step} ms");
    assert!(reload <= MAX_RELOAD_MS, "a reload takes {reload} ms");
    assert!(growth <= MAX_GROWTH_MB, "the process grew {growth} MB");
}
