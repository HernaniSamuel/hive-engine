//! Builds a `wasm32` example and runs it in Node, whose engine (V8) is
//! Chrome's: how a test reaches what only the browser runs. Test files of more
//! than one crate include it by path; the package that does needs
//! `wasm-bindgen-cli-support` as a dev dependency.

use std::path::Path;
use std::process::Command;

use wasm_bindgen_cli_support::Bindgen;

/// Builds the example `example` of `package`, a `cdylib`, makes its JavaScript
/// and calls its export `run` in Node. Everything is written under `scratch`,
/// which is the test's `CARGO_TARGET_TMPDIR`. Returns what Node printed on
/// stdout.
///
/// # Panics
///
/// If it does not build, Node is not on `PATH`, or `run` fails.
pub(crate) fn run(package: &str, example: &str, scratch: &Path) -> String {
    // A target directory of its own, so that where the module lands is known
    // whatever the environment and cargo's config say.
    let target = scratch.join("node");
    let status = Command::new(env!("CARGO"))
        .args(["build", "--target", "wasm32-unknown-unknown"])
        .args(["-p", package, "--example", example])
        .arg("--target-dir")
        .arg(&target)
        // So that the workspace's `.cargo/config` files apply.
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .expect("cargo runs");
    assert!(status.success(), "the example {example} does not build");

    let wasm = target
        .join("wasm32-unknown-unknown/debug/examples")
        .join(format!("{example}.wasm"));
    let javascript = target.join("js").join(example);
    Bindgen::new()
        .input_path(&wasm)
        .typescript(false)
        .nodejs(true)
        .and_then(|bindgen| bindgen.generate(&javascript))
        .expect("wasm-bindgen makes the JavaScript");

    let output = Command::new("node")
        .args(["-e", "require(process.argv[1]).run()"])
        .arg(javascript.join(format!("{example}.js")))
        .output()
        .expect("the tests need Node 18 or later on PATH");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{example} failed in Node:\n{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    stdout
}
