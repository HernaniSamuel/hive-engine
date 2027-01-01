//! The Web Workers of the web, in Node: `examples/job_cases.rs`, built for
//! `wasm32`, over the worker threads that `worker_shim.js` dresses as the
//! browser's `Worker`.
#![cfg(not(target_arch = "wasm32"))]

use std::path::Path;

#[path = "../../../scripts/node_example.rs"]
mod node_example;

fn example(export: &'static str, shim: &'static Path) -> node_example::Example<'static> {
    node_example::Example {
        package: "hive-jobs",
        name: "job_cases",
        export,
        release: false,
        default_features: true,
        prelude: Some(shim),
        files: &[],
    }
}

fn shim() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/worker_shim.js"))
}

/// Every case passes, and Node ends: no worker is left running.
#[test]
fn jobs_run_in_web_workers() {
    let output = node_example::run(
        &example("run", shim()),
        env!("CARGO_TARGET_TMPDIR").as_ref(),
    );
    assert_eq!(
        output.lines().last(),
        Some("workers turned off are sent no more"),
        "{output}"
    );
}

/// A trap leaves no panic message: the page's panic carries the trap's own
/// text, not what the job before it left.
#[test]
fn a_trap_in_a_worker_ends_the_page_with_its_text() {
    let output = node_example::run_failing(
        &example("traps", shim()),
        env!("CARGO_TARGET_TMPDIR").as_ref(),
    );
    for text in [
        "the job before the trap came back",
        "page panic:",
        "a job panicked in a worker: RuntimeError: unreachable",
    ] {
        assert!(output.contains(text), "no {text:?} in:\n{output}");
    }
}

/// An import that the workers' script does not answer throws, though every
/// object of JavaScript has something of its name.
#[test]
fn an_import_the_script_does_not_give_ends_the_page_with_its_name() {
    let output = node_example::run_failing(
        &example("calls_an_import_not_given", shim()),
        env!("CARGO_TARGET_TMPDIR").as_ref(),
    );
    for text in [
        "the import given came back",
        "a job panicked in a worker",
        "a job called the import ./job_cases_bg.js.__wbg_toString_",
    ] {
        assert!(output.contains(text), "no {text:?} in:\n{output}");
    }
}

#[test]
fn a_panic_in_a_worker_ends_the_page_with_its_message() {
    let output = node_example::run_failing(
        &example("panics", shim()),
        env!("CARGO_TARGET_TMPDIR").as_ref(),
    );
    for text in [
        "the other jobs came back",
        "page panic:",
        "a job panicked in a worker",
        "this job panics on purpose",
    ] {
        assert!(output.contains(text), "no {text:?} in:\n{output}");
    }
}
