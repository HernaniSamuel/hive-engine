//! The module of `hive-api`'s example `module_fixture`, built with cargo. The
//! tests and the benchmarks of hosting include this file.

use std::process::Command;

/// Builds the fixture for `wasm32-unknown-unknown`, in release, and returns its
/// bytes. It needs that target installed, as the gate does.
///
/// # Panics
///
/// If it does not build.
pub(crate) fn wasm() -> Vec<u8> {
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    let status = Command::new(env!("CARGO"))
        .args(["build", "--release", "--target", "wasm32-unknown-unknown"])
        .args(["-p", "hive-api", "--example", "module_fixture"])
        .args(["--manifest-path", manifest])
        .status()
        .expect("cargo runs");
    assert!(status.success(), "the fixture module does not build");
    // Cargo says where it built: the environment and its config can move it.
    let target = cargo_metadata::MetadataCommand::new()
        .manifest_path(manifest)
        .no_deps()
        .exec()
        .expect("cargo metadata runs")
        .target_directory;
    std::fs::read(target.join("wasm32-unknown-unknown/release/examples/module_fixture.wasm"))
        .expect("cargo built the fixture")
}
