//! Keeps binary assets small (ADR 0017): a file in an `assets/` directory of
//! the workspace is at most 64 KB, since a larger one belongs in Git LFS.
//!
//! No LFS pattern exists yet, so every file over the limit fails. The first
//! large asset adds its pattern to `.gitattributes` and teaches [`too_large`]
//! to let the files it covers pass.

use std::path::{Path, PathBuf};

/// The most bytes of an asset committed as a plain file: 64 KB (ADR 0017).
const MAX_PLAIN_BYTES: u64 = 65_536;

/// One message for each of `files` (a path and its size in bytes) that is too
/// large to be a plain file.
fn too_large(files: &[(PathBuf, u64)]) -> Vec<String> {
    files
        .iter()
        .filter(|(_, bytes)| *bytes > MAX_PLAIN_BYTES)
        .map(|(path, bytes)| {
            format!(
                "{} is {bytes} bytes, over {MAX_PLAIN_BYTES}: put it in Git LFS (ADR 0017)",
                path.display()
            )
        })
        .collect()
}

/// Adds to `files` every file under a directory named `assets`, at any depth
/// below `dir`; `inside` says that `dir` is already under one. Build output
/// (`target`) and hidden directories (`.git`, worktrees of agents) are not the
/// workspace's sources and are skipped.
fn find_assets(dir: &Path, inside: bool, files: &mut Vec<(PathBuf, u64)>) {
    for entry in std::fs::read_dir(dir).expect("a workspace directory is readable") {
        let entry = entry.expect("a directory entry is readable");
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if entry
            .file_type()
            .expect("an entry has a file type")
            .is_dir()
        {
            if name != "target" && !name.starts_with('.') {
                find_assets(&entry.path(), inside || name == "assets", files);
            }
        } else if inside {
            let bytes = entry.metadata().expect("a file has metadata").len();
            files.push((entry.path(), bytes));
        }
    }
}

#[test]
fn no_asset_of_the_workspace_is_too_large_for_git() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    find_assets(&root, false, &mut files);
    // The search must not pass by finding nothing.
    assert!(
        files
            .iter()
            .any(|(path, _)| path.ends_with("examples/sandbox-game/assets/textures/stone.png")),
        "the sandbox's textures were not found: {files:?}"
    );
    let found = too_large(&files);
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_file_over_the_limit_is_named() {
    let files = [
        (PathBuf::from("assets/at_the_limit.ogg"), MAX_PLAIN_BYTES),
        (PathBuf::from("assets/over.ogg"), MAX_PLAIN_BYTES + 1),
    ];
    let found = too_large(&files);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("over.ogg"), "{found:?}");
}

/// Every WAV file among the assets is a sound the engine can play, so that a
/// game finds out here and not when it starts. A game cannot check its own
/// files: the decoder is below it (ARCHITECTURE.md, the dependency rule).
#[cfg(feature = "client")]
#[test]
fn every_sound_of_the_workspace_decodes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    find_assets(&root, false, &mut files);
    let sounds: Vec<&PathBuf> = files
        .iter()
        .map(|(path, _)| path)
        .filter(|path| path.extension().is_some_and(|extension| extension == "wav"))
        .collect();
    // The sandbox's twelve: the search must not pass by finding nothing.
    assert!(sounds.len() >= 12, "{sounds:?}");
    for path in sounds {
        let bytes = std::fs::read(path).expect("an asset is readable");
        if let Err(error) = hive_assets::SoundClip::from_wav(&bytes) {
            panic!("{}: {error}", path.display());
        }
    }
}
