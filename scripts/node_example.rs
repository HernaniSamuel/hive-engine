//! Builds a `wasm32` example and runs it in Node, whose engine (V8) is
//! Chrome's: how a test reaches what only the browser runs. Test files of more
//! than one crate include it by path; the package that does needs
//! `wasm-bindgen-cli-support` as a dev dependency.

use std::path::Path;
use std::process::{Command, Output};

use wasm_bindgen_cli_support::Bindgen;

/// What [`run`] builds and calls.
pub(crate) struct Example<'a> {
    pub(crate) package: &'a str,
    /// An example of `package`, a `cdylib`.
    pub(crate) name: &'a str,
    /// The function it exports that Node calls. A promise it returns is
    /// awaited.
    pub(crate) export: &'a str,
    /// Built with the release profile, for measuring.
    pub(crate) release: bool,
    /// Built with the default features of `package`.
    pub(crate) default_features: bool,
    /// A script Node runs first: what dresses Node as a browser.
    pub(crate) prelude: Option<&'a Path>,
    /// Files whose bytes the export takes, one `&[u8]` parameter each.
    pub(crate) files: &'a [&'a Path],
}

/// The line Node prints once the export is done: without it, an export whose
/// promise never settles would pass, as Node ends with nothing left to wait for.
const DONE: &str = "node_example: done";

/// Builds `example`, makes its JavaScript and calls its export in Node, which
/// runs with `--expose-gc` so that a measurement can collect garbage.
/// Everything is written under `scratch`, which is cargo's directory for the
/// tests' files (`CARGO_TARGET_TMPDIR`). Returns what Node printed on stdout.
///
/// # Panics
///
/// If it does not build, Node is not on `PATH`, or the export fails or never
/// ends.
pub(crate) fn run(example: &Example<'_>, scratch: &Path) -> String {
    let name = example.name;
    let output = call(example, scratch);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let printed = stdout.strip_suffix(&format!("{DONE}\n"));
    match printed {
        Some(printed) if output.status.success() => printed.to_owned(),
        _ => panic!(
            "{name} failed in Node:\n{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}

/// As [`run`], for an export that must fail. Returns what Node printed on
/// stdout and then on stderr.
///
/// # Panics
///
/// If it does not build, Node is not on `PATH`, or the export does not fail.
// Not every test crate that includes this file has such an export.
#[allow(dead_code)]
pub(crate) fn run_failing(example: &Example<'_>, scratch: &Path) -> String {
    let name = example.name;
    let output = call(example, scratch);
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !output.status.success(),
        "{name} did not fail in Node:\n{printed}"
    );
    printed
}

/// Builds `example` and calls its export in Node.
fn call(example: &Example<'_>, scratch: &Path) -> Output {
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
        .args((!example.default_features).then_some("--no-default-features"))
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
    // Each profile and export its own, so that two tests do not write over each
    // other.
    let javascript = target
        .join("js")
        .join(directory)
        .join(name)
        .join(example.export);
    Bindgen::new()
        .input_path(&wasm)
        .typescript(false)
        .nodejs(true)
        .and_then(|bindgen| bindgen.generate(&javascript))
        .expect("wasm-bindgen makes the JavaScript");

    // With `-e`, `argv[1]` is the first argument after the script. A rejected
    // promise ends Node with an error.
    let script = format!(
        "const [, javascript, name, prelude, ...files] = process.argv; \
         (async () => {{ \
             if (prelude !== '-') require(prelude); \
             const data = files.map(f => require('fs').readFileSync(f)); \
             await require(javascript)[name](...data); \
             process.stdout.write('{DONE}\\n'); \
         }})();"
    );
    Command::new("node")
        .args(["--expose-gc", "-e", &script])
        .arg(javascript.join(format!("{name}.js")))
        .arg(example.export)
        .arg(example.prelude.map_or("-".as_ref(), Path::as_os_str))
        .args(example.files)
        .output()
        .expect("the tests need Node 18 or later on PATH")
}
