//! Test: every `.wgsl` file under `crates/` parses and validates with naga, so
//! a shader error fails `cargo test` (the gate), not the window.

use std::fs;
use std::path::{Path, PathBuf};

use naga::valid::{Capabilities, ValidationFlags, Validator};

#[cfg(debug_assertions)]
use crate::SHADER_FILES;

/// What naga lets a shader use on a device created with no optional wgpu
/// features, which is what the renderer asks for and what a browser grants.
/// wgpu derives it in `wgpu-naga-bridge` 31.0.1 (`features_to_naga_capabilities`):
/// every capability comes from a feature (none requested here) except these
/// three, which come from the downlevel flags `MULTISAMPLED_SHADING`,
/// `CUBE_ARRAY_TEXTURES` and `LINEAR_INTERPOLATION`, all set on a
/// WebGPU-compliant adapter (`DownlevelFlags::compliant()`). Not
/// `Capabilities::all()`: a shader that needs an optional feature would pass
/// here and fail in the browser. `Capabilities::default()` is not it either,
/// since it lacks `LINEAR_INTERPOLATION`.
const DEVICE_CAPABILITIES: Capabilities = Capabilities::MULTISAMPLED_SHADING
    .union(Capabilities::CUBE_ARRAY_TEXTURES)
    .union(Capabilities::LINEAR_INTERPOLATION);

/// Parses and validates one WGSL source as wgpu does when it creates a shader
/// module (`ValidationFlags::all()`). `path` names the file in the message,
/// which carries the line and column of the first error.
fn validate_wgsl(path: &str, source: &str) -> Result<(), String> {
    let module = naga::front::wgsl::parse_str(source)
        .map_err(|error| error.emit_to_string_with_path(source, path))?;
    Validator::new(ValidationFlags::all(), DEVICE_CAPABILITIES)
        .validate(&module)
        .map_err(|error| error.emit_to_string_with_path(source, path))?;
    Ok(())
}

/// Every `.wgsl` file under `dir`, found recursively, in a stable order.
fn wgsl_files(dir: &Path, found: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("cannot read {dir:?}: {e}"));
    for entry in entries {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            wgsl_files(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "wgsl") {
            found.push(path);
        }
    }
    found.sort();
}

#[test]
fn every_wgsl_file_under_crates_validates() {
    // This crate's manifest is `<workspace>/crates/hive-render`; the walk starts
    // at `<workspace>/crates` so a shader added to any crate is covered.
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates directory");
    let mut files = Vec::new();
    wgsl_files(crates, &mut files);

    // An empty walk would pass without checking anything.
    assert!(
        files.iter().any(|f| f.ends_with("hive-render/src/ui.wgsl")),
        "the walk of {crates:?} did not find ui.wgsl; found {files:?}"
    );

    let failures: Vec<String> = files
        .iter()
        .filter_map(|file| {
            let source =
                fs::read_to_string(file).unwrap_or_else(|e| panic!("cannot read {file:?}: {e}"));
            validate_wgsl(&file.display().to_string(), &source).err()
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} shader(s) failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// A build without `debug_assertions` lists no paths to compare.
#[cfg(debug_assertions)]
#[test]
fn shader_files_lists_every_wgsl_file_of_this_crate() {
    // The reload and the watcher only know the shaders in `SHADER_FILES`: one
    // added to the crate and forgotten there would never be reloaded.
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut on_disk = Vec::new();
    wgsl_files(manifest, &mut on_disk);
    let canonical = |path: &Path| {
        fs::canonicalize(path).unwrap_or_else(|e| panic!("cannot find {path:?}: {e}"))
    };
    let mut on_disk: Vec<PathBuf> = on_disk.iter().map(|p| canonical(p)).collect();
    let mut listed: Vec<PathBuf> = SHADER_FILES
        .iter()
        .map(|file| canonical(Path::new(file.path.expect("a debug build"))))
        .collect();
    on_disk.sort();
    listed.sort();
    assert_eq!(on_disk, listed);
}

#[test]
fn a_valid_source_passes() {
    let source = "@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }";
    assert_eq!(validate_wgsl("ok.wgsl", source), Ok(()));
}

#[test]
fn a_syntax_error_names_its_file_and_line() {
    let source = "\n\nfn f() -> f32 {\n    return 1.0\n}\n";
    let message = validate_wgsl("broken.wgsl", source).expect_err("missing semicolon");
    // Reported where the `}` that should follow a `;` is, line 5.
    assert!(message.contains("broken.wgsl:5:"), "{message}");
}

#[test]
fn a_type_error_names_its_file_and_line() {
    let source = "fn f() -> f32 {\n    let a: f32 = 1.0;\n    let b: u32 = a;\n    return a;\n}\n";
    let message = validate_wgsl("typed.wgsl", source).expect_err("f32 into u32");
    assert!(message.contains("typed.wgsl:3:"), "{message}");
}

#[test]
fn a_validation_error_names_its_file_and_line() {
    // Parses, and fails in the validator: a runtime-sized array in the uniform
    // address space.
    let source = "\n\n@group(0) @binding(0) var<uniform> u: array<f32>;\n";
    let message = validate_wgsl("invalid.wgsl", source).expect_err("unsized uniform");
    assert!(message.contains("invalid.wgsl:3:"), "{message}");
}

#[test]
fn an_optional_feature_is_refused() {
    // `f16` needs the `SHADER_F16` feature, which the device does not have; with
    // `Capabilities::all()` this would pass here and fail on the device.
    let source = "enable f16;\nfn f() -> f16 { return 1h; }\n";
    let message = validate_wgsl("f16.wgsl", source).expect_err("f16 without the feature");
    // The refusal must be for the missing capability, not some other error in
    // the source.
    assert!(message.contains("FLOAT16"), "{message}");
}
