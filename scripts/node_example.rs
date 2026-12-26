//! Builds a `wasm32` example and runs it in Node, whose engine (V8) is
//! Chrome's: how a test reaches what only the browser runs. Test files of more
//! than one crate include it by path; the package that does needs
//! `wasm-bindgen-cli-support` as a dev dependency.

use std::path::Path;
use std::process::Command;

use wasm_bindgen_cli_support::Bindgen;

/// What [`run`] builds and calls.
pub(crate) struct Example<'a> {
    pub(crate) package: &'a str,
    /// An example of `package`, a `cdylib`.
    pub(crate) name: &'a str,
    /// The function it exports that Node calls.
    pub(crate) export: &'a str,
    /// Built with the release profile, for measuring.
    pub(crate) release: bool,
    /// Files whose bytes the export takes, one `&[u8]` parameter each.
    pub(crate) files: &'a [&'a Path],
}

/// Builds `example`, makes its JavaScript and calls its export in Node, which
/// runs with `--expose-gc` so that a measurement can collect garbage.
/// Everything is written under `scratch`, which is cargo's directory for the
/// tests' files (`CARGO_TARGET_TMPDIR`). Returns what Node printed on stdout.
///
/// # Panics
///
/// If it does not build, Node is not on `PATH`, or the export fails.
pub(crate) fn run(example: &Example<'_>, scratch: &Path) -> String {
    let name = example.name;
    // A target directory of its own, so that where the module lands is known
    // whatever the environment and cargo's config say.
    let target = scratch.join("node");
    let (profile, directory) = if example.release {
        ("release", "release")
    } else {
        ("dev", "debug")
    };
    let status = Command::new(env!("CARGO"))
        .args(["build", "--target", "wasm32-unknown-unknown"])
        .args(["-p", example.package, "--example", name])
        .args(["--profile", profile])
        .arg("--target-dir")
        .arg(&target)
        // So that the workspace's `.cargo/config` files apply.
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .expect("cargo runs");
    assert!(status.success(), "the example {name} does not build");

    let wasm = target
        .join("wasm32-unknown-unknown")
        .join(directory)
        .join("examples")
        .join(format!("{name}.wasm"));
    // Each profile its own, so that two tests do not write over each other.
    let javascript = target.join("js").join(directory).join(name);
    Bindgen::new()
        .input_path(&wasm)
        .typescript(false)
        .nodejs(true)
        .and_then(|bindgen| bindgen.generate(&javascript))
        .expect("wasm-bindgen makes the JavaScript");

    // With `-e`, `argv[1]` is the first argument after the script.
    let call = "const [, javascript, name, ...files] = process.argv; \
                require(javascript)[name](...files.map(f => require('fs').readFileSync(f)))";
    let output = Command::new("node")
        .args(["--expose-gc", "-e", call])
        .arg(javascript.join(format!("{name}.js")))
        .arg(example.export)
        .args(example.files)
        .output()
        .expect("the tests need Node 18 or later on PATH");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{name} failed in Node:\n{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    stdout
}
