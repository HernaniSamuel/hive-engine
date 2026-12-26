//! The hook of Trunk's build (`build-module.mjs`, ADR 0037), run by Node on a
//! game of a test's own, with what Trunk would tell it.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use hive::Module;

use super::rebuild::tests::{SCRATCH_MANIFEST, Scratch};

/// A game with a function, so that a debug build has debug information of it.
const GAME: &str = "#[unsafe(no_mangle)]\npub extern \"C\" fn answer() -> u32 {\n    42\n}\n";

/// A game that does not compile.
const BROKEN: &str = "const FACTOR: f32 = \"four\";\n";

/// The directories of a Trunk build: the launcher's, beside the game's, the one
/// being built and the one being served.
struct Site {
    scratch: Scratch,
}

impl Site {
    fn new(name: &str, source: &str) -> Self {
        let scratch = Scratch::new(name);
        scratch.write("sandbox-game/Cargo.toml", SCRATCH_MANIFEST);
        scratch.write("sandbox-game/src/lib.rs", source);
        let site = Self { scratch };
        for dir in [site.path("sandbox"), site.path("dist")] {
            fs::create_dir_all(dir).unwrap();
        }
        site.empty_staging();
        site
    }

    fn path(&self, file: &str) -> PathBuf {
        self.scratch.0.join(file)
    }

    /// What Trunk has in its staging directory when the hook runs.
    fn empty_staging(&self) {
        let _ = fs::remove_dir_all(self.path("stage"));
        self.scratch
            .write("stage/index.html", "<script>sandbox-1.js</script>");
    }

    fn hook(&self, published: bool) -> Output {
        // As Trunk names it: on Windows, canonical paths begin with `\\?\`.
        let source = fs::canonicalize(self.path("sandbox")).unwrap();
        self.hook_of(source, published)
    }

    /// [`Site::hook`] with the launcher's directory named `source`.
    fn hook_of(&self, source: PathBuf, published: bool) -> Output {
        let mut node = self.command(source);
        if published {
            node.env("SANDBOX_DIST", "1");
        }
        run(&mut node)
    }

    /// The hook as Trunk would run it, for a build that is not to publish.
    fn command(&self, source: PathBuf) -> Command {
        let mut node = Command::new("node");
        node.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/build-module.mjs"))
            .env("TRUNK_SOURCE_DIR", source)
            .env("TRUNK_STAGING_DIR", self.path("stage"))
            .env("TRUNK_DIST_DIR", self.path("dist"))
            .env("TRUNK_PROFILE", "debug")
            .env("CARGO", env!("CARGO"))
            .env("CARGO_TARGET_DIR", self.path("target"))
            .env_remove("SANDBOX_DIST");
        node
    }

    /// A build that succeeds, served: what it staged is moved to `dist`.
    fn serve(&self) {
        succeeds(&self.hook(false));
        for file in ["sandbox_game.wasm", "sandbox_game.build"] {
            fs::copy(
                self.path(&format!("stage/{file}")),
                self.path(&format!("dist/{file}")),
            )
            .unwrap();
        }
        self.empty_staging();
    }

    /// The lines of the staged build file, the empty one after its last newline
    /// included.
    fn build_file(&self) -> Vec<String> {
        let text = fs::read_to_string(self.path("stage/sandbox_game.build")).unwrap();
        text.split('\n').map(str::to_owned).collect()
    }

    /// The SHA-256 of a file, by Node, in hexadecimal.
    fn hash(&self, file: &str) -> String {
        let script = "require('crypto').createHash('sha256')\
                      .update(require('fs').readFileSync(process.argv[1])).digest('hex')";
        let output = Command::new("node")
            .args(["-p", script])
            .arg(self.path(file))
            .output()
            .unwrap();
        succeeds(&output);
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }
}

fn run(node: &mut Command) -> Output {
    node.output()
        .expect("the tests need Node 18 or later on PATH")
}

fn succeeds(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The sections of a module, whole, and the name of each custom one.
fn sections(bytes: &[u8]) -> Vec<(Option<String>, &[u8])> {
    fn number(bytes: &[u8], at: &mut usize) -> usize {
        let (mut value, mut shift) = (0, 0);
        loop {
            let byte = bytes[*at];
            *at += 1;
            value |= usize::from(byte & 0x7f) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                return value;
            }
        }
    }
    let mut sections = Vec::new();
    let mut at = 8;
    while at < bytes.len() {
        let start = at;
        let id = bytes[at];
        at += 1;
        let size = number(bytes, &mut at);
        let end = at + size;
        let name = (id == 0).then(|| {
            let length = number(bytes, &mut at);
            String::from_utf8_lossy(&bytes[at..at + length]).into_owned()
        });
        sections.push((name, &bytes[start..end]));
        at = end;
    }
    sections
}

fn is_debug(name: Option<&String>) -> bool {
    name.is_some_and(|name| name.starts_with(".debug_"))
}

#[test]
fn a_build_writes_the_module_without_debug_information_and_the_build_file() {
    let site = Site::new("hook-build", GAME);
    succeeds(&site.hook(false));

    let written = fs::read(site.path("stage/sandbox_game.wasm")).unwrap();
    let built =
        fs::read(site.path("target/wasm32-unknown-unknown/debug/sandbox_game.wasm")).unwrap();
    // Cargo's module has debug information, and it is all that is missing.
    let want: Vec<_> = sections(&built)
        .into_iter()
        .filter(|(name, _)| !is_debug(name.as_ref()))
        .collect();
    assert!(want.len() < sections(&built).len(), "no debug information");
    assert_eq!(sections(&written), want);
    Module::compile(&written).unwrap();

    let file = site.build_file();
    assert_eq!(
        file,
        [
            "hive-build 1",
            &site.hash("stage/index.html"),
            &site.hash("stage/sandbox_game.wasm"),
            "",
        ]
    );
    // The same page and module again: the same text, so nothing is swapped.
    site.empty_staging();
    succeeds(&site.hook(false));
    assert_eq!(site.build_file(), file);
}

/// Trunk's `\\?\` does not reach cargo, which would take the same sources for
/// others than those a build without it saw, and build them again. Elsewhere
/// than on Windows a canonical path has no prefix.
#[test]
fn a_directory_named_as_trunk_names_it_builds_nothing_again() {
    let site = Site::new("hook-paths", GAME);
    let canonical = fs::canonicalize(site.path("sandbox")).unwrap();
    let canonical = canonical.to_str().unwrap();
    let plain = canonical.strip_prefix(r"\\?\").unwrap_or(canonical);
    succeeds(&site.hook_of(PathBuf::from(plain), false));
    site.empty_staging();
    let output = site.hook(false);
    succeeds(&output);
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(!said.contains("Compiling"), "{said}");
}

#[test]
fn a_failed_build_keeps_the_module_and_says_why() {
    let site = Site::new("hook-failed", GAME);
    site.serve();
    site.scratch.write("sandbox-game/src/lib.rs", BROKEN);
    succeeds(&site.hook(false));

    assert_eq!(
        fs::read(site.path("stage/sandbox_game.wasm")).unwrap(),
        fs::read(site.path("dist/sandbox_game.wasm")).unwrap()
    );
    let file = site.build_file();
    assert_eq!(file[0], "hive-build 1");
    assert_eq!(file[1], site.hash("stage/index.html"));
    assert_eq!(file[2], site.hash("dist/sandbox_game.wasm"));
    // The first error alone, then the note that there is more.
    assert_eq!(file[3], "error[E0308]: mismatched types", "{file:?}");
    assert!(file[4].contains("lib.rs:1:"), "{file:?}");
    let [.., last, end] = &file[..] else {
        panic!("{file:?}");
    };
    assert_eq!(
        (last.as_str(), end.as_str()),
        ("(the terminal has the whole output)", "")
    );
    assert!(file[3..file.len() - 1].iter().all(|line| !line.is_empty()));
}

#[test]
fn a_long_error_is_cut_at_12_lines() {
    let site = Site::new("hook-long", GAME);
    site.serve();
    // One error of 20 lines and no blank one among them.
    let message: Vec<String> = (1..=20).map(|line| format!("line {line}")).collect();
    let source = format!("compile_error!(\"{}\");\n", message.join("\\n"));
    site.scratch.write("sandbox-game/src/lib.rs", &source);
    succeeds(&site.hook(false));

    let file = site.build_file();
    // The header and the versions, 12 lines of the error, the note and what
    // follows the last newline.
    assert_eq!(file.len(), 3 + 12 + 2, "{file:?}");
    assert_eq!(file[3], "error: line 1");
    assert_eq!(file[14].trim(), "line 12");
    assert_eq!(file[15], "(the terminal has the whole output)");
}

/// A failure with no output of cargo's is a failed build all the same.
#[test]
fn a_cargo_that_does_not_run_keeps_the_module_and_says_so() {
    let site = Site::new("hook-no-cargo", GAME);
    site.serve();
    let mut node = site.command(site.path("sandbox"));
    node.env("CARGO", site.path("no-such-cargo"));
    succeeds(&run(&mut node));

    assert_eq!(
        fs::read(site.path("stage/sandbox_game.wasm")).unwrap(),
        fs::read(site.path("dist/sandbox_game.wasm")).unwrap()
    );
    let file = site.build_file();
    assert_eq!(file.len(), 5, "{file:?}");
    assert!(
        file[3].starts_with("error: cargo does not run: "),
        "{file:?}"
    );
}

#[test]
fn a_failed_build_with_no_module_to_keep_fails_the_hook() {
    let site = Site::new("hook-none", BROKEN);
    let output = site.hook(false);
    assert!(!output.status.success());
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("error[E0308]"), "{said}");
    assert!(!site.path("stage/sandbox_game.wasm").exists());
    assert!(!site.path("stage/sandbox_game.build").exists());
}

#[test]
fn a_build_to_publish_has_no_build_file_and_any_failure_fails_it() {
    let site = Site::new("hook-dist", GAME);
    succeeds(&site.hook(true));
    let written = fs::read(site.path("stage/sandbox_game.wasm")).unwrap();
    Module::compile(&written).unwrap();
    assert!(!site.path("stage/sandbox_game.build").exists());

    // Even with a module to keep.
    fs::write(site.path("dist/sandbox_game.wasm"), written).unwrap();
    site.empty_staging();
    site.scratch.write("sandbox-game/src/lib.rs", BROKEN);
    assert!(!site.hook(true).status.success());
    assert!(!site.path("stage/sandbox_game.wasm").exists());
    assert!(!site.path("stage/sandbox_game.build").exists());
}
