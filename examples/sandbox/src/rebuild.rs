//! The game's module (ADR 0035): where it comes from, and building it again
//! when a file of the game is saved.
//!
//! Under `cargo run`, which sets `CARGO_MANIFEST_DIR` for the program, the
//! module is built with cargo from `examples/sandbox-game`, into the target
//! directory the program is in and with its profile, and built again after
//! each change of the game's sources ([`window`]). Elsewhere it is the file
//! [`FILE`] beside the program, which `scripts/dist.sh` puts there. The path of
//! the game is read as the program runs, so none is compiled into it.
//!
//! The times a build takes from the save are written to stderr, as the
//! launcher has no logger; the engine logs the swap itself.

use std::collections::BTreeMap;
use std::env;
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, SystemTime};

use hive::{Module, ModuleUpdate};

/// The name of the module's file, as cargo names the library of `sandbox-game`.
const FILE: &str = "sandbox_game.wasm";

/// The target of a game module (ADR 0033).
const TARGET: &str = "wasm32-unknown-unknown";

/// How often the game's files are looked at. A change is built after one look
/// that finds nothing new, so a save waits 250 to 500 ms: little of the 5 s a
/// save may take to be played (the M12a plan), and long enough for an editor
/// to finish writing.
const LOOK: Duration = Duration::from_millis(250);

/// The most of a failed build the panel shows: the first error of rustc's
/// takes about 6 lines, with its notes about 12. The terminal has it all.
const PANEL_LINES: usize = 12;

/// A changed file dated this long before the look that first saw a change was
/// not just saved: it was renamed or copied in with its old date. Far longer
/// than the looks and a build between a real save and its being seen.
const STALE: Duration = Duration::from_mins(1);

/// Why there is no module to play.
pub(crate) struct ModuleFailure(String);

impl fmt::Display for ModuleFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

// `main` prints a returned error with `Debug`: show the message, not a quoted
// string.
impl fmt::Debug for ModuleFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Error for ModuleFailure {}

/// A line of progress for whoever runs the program. A closed stderr is no
/// reason to stop the game.
fn say(line: fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// How the module is built under `cargo run`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Build {
    /// The directory of the game's `Cargo.toml`.
    game: PathBuf,
    /// Cargo's target directory.
    target: PathBuf,
    /// The directory of the profile in `target`: `debug`, `release` or a
    /// profile's name.
    profile_dir: String,
}

impl Build {
    /// The build for the program at `exe`, run by cargo with the manifest
    /// directory `manifest_dir`; `None` when cargo does not run it, or the
    /// game's sources are not where the launcher's are.
    fn find(manifest_dir: Option<OsString>, exe: &Path) -> Option<Self> {
        // The launcher and the game are side by side in `examples/`.
        let game = PathBuf::from(manifest_dir?).parent()?.join("sandbox-game");
        if !game.join("Cargo.toml").is_file() {
            return None;
        }
        // `<target>/<profile>/sandbox`.
        let profile = exe.parent()?;
        Some(Self {
            game,
            target: profile.parent()?.to_path_buf(),
            profile_dir: profile.file_name()?.to_str()?.to_owned(),
        })
    }

    /// Builds the module and compiles it, writing what cargo says to stderr as
    /// it says it.
    ///
    /// # Errors
    ///
    /// The whole of cargo's output if it does not build, or why the file
    /// cannot be used.
    fn module(&self) -> Result<Module, String> {
        let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        // Cargo calls the profile `dev` and its directory `debug`.
        let profile = match self.profile_dir.as_str() {
            "debug" => "dev",
            other => other,
        };
        let mut child = Command::new(cargo)
            .args(["build", "--color", "never", "-p", "sandbox-game"])
            .args(["--features", "module", "--target", TARGET])
            .args(["--profile", profile])
            .arg("--manifest-path")
            .arg(self.game.join("Cargo.toml"))
            .arg("--target-dir")
            .arg(&self.target)
            // So that the `.cargo/config` files of the game's workspace
            // apply, wherever the program was started from. The toolchain does
            // not come from here: it is the one that ran the launcher, whose
            // own cargo `$CARGO` is.
            .current_dir(&self.game)
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("cargo does not run: {error}"))?;
        let mut output = String::new();
        if let Some(stderr) = child.stderr.take() {
            for line in BufReader::new(stderr).split(b'\n') {
                let Ok(line) = line else { break };
                let line = String::from_utf8_lossy(&line);
                let line = line.trim_end_matches('\r');
                say(format_args!("{line}"));
                output.push_str(line);
                output.push('\n');
            }
        }
        let status = child
            .wait()
            .map_err(|error| format!("cargo was lost: {error}"))?;
        if !status.success() {
            return Err(output);
        }
        let path = self.target.join(TARGET).join(&self.profile_dir).join(FILE);
        compile(&path)
    }
}

/// The module in the file at `path`.
fn compile(path: &Path) -> Result<Module, String> {
    let bytes =
        fs::read(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    Module::compile(&bytes).map_err(|error| format!("{}: {error}", path.display()))
}

/// Where this program and the build of its game are.
fn here() -> Result<(PathBuf, Option<Build>), ModuleFailure> {
    let exe = env::current_exe()
        .map_err(|error| ModuleFailure(format!("cannot tell where the program is: {error}")))?;
    let build = Build::find(env::var_os("CARGO_MANIFEST_DIR"), &exe);
    Ok((exe, build))
}

/// The module built by `build`, or without one that beside `exe`.
fn first(exe: &Path, build: Option<&Build>) -> Result<Module, ModuleFailure> {
    match build {
        Some(build) => {
            say(format_args!("building the game's module"));
            build.module().map_err(|_| {
                // Cargo's errors are on stderr already.
                ModuleFailure("the game's module does not build".to_owned())
            })
        }
        None => compile(&exe.with_file_name(FILE)).map_err(|error| {
            ModuleFailure(format!(
                "{error}\nthe game's module goes beside the program, as `sh scripts/dist.sh` puts it"
            ))
        }),
    }
}

/// The module to play, built first under `cargo run`.
///
/// # Errors
///
/// A [`ModuleFailure`] if it does not build or cannot be read: an older module
/// is never taken in its place.
pub(crate) fn module() -> Result<Module, ModuleFailure> {
    let (exe, build) = here()?;
    first(&exe, build.as_ref())
}

/// [`module`] for the window, with what `hive::run_module` takes afterwards:
/// under `cargo run`, a thread that builds the module again after each change
/// of the game's files and sends it.
///
/// # Errors
///
/// Those of [`module`].
pub(crate) fn window() -> Result<(Module, Receiver<ModuleUpdate>), ModuleFailure> {
    let (exe, build) = here()?;
    // Looked at before the first build, so that a file saved during it is
    // built after it.
    let files = build.as_ref().map(|build| snapshot(&build.game));
    let module = first(&exe, build.as_ref())?;
    let (updates, received) = mpsc::channel();
    if let (Some(build), Some(files)) = (build, files) {
        thread::spawn(move || watch(&build, Watch::new(files), &updates));
    }
    Ok((module, received))
}

/// Builds the module each time `watch` finds the game changed, until nothing
/// receives the updates.
fn watch(build: &Build, mut watch: Watch, updates: &Sender<ModuleUpdate>) {
    loop {
        thread::sleep(LOOK);
        let Some(saved) = watch.look(snapshot(&build.game), SystemTime::now()) else {
            continue;
        };
        say(format_args!(
            "building the game's module, {:.2} s after the save",
            seconds_since(saved)
        ));
        if updates.send(ModuleUpdate::Building).is_err() {
            return;
        }
        let update = match build.module() {
            Ok(module) => {
                say(format_args!(
                    "the game's module was built {:.2} s after the save",
                    seconds_since(saved)
                ));
                ModuleUpdate::Ready(module)
            }
            Err(output) => ModuleUpdate::Failed(trimmed(&output)),
        };
        if updates.send(update).is_err() {
            return;
        }
    }
}

/// The seconds from `saved` to now; 0 if the clock went back.
fn seconds_since(saved: SystemTime) -> f64 {
    saved.elapsed().unwrap_or_default().as_secs_f64()
}

/// What the panel shows of the output of a failed build: from its first
/// error, to the blank line that ends it, at most [`PANEL_LINES`]. Without an
/// error line, the last lines.
pub(crate) fn trimmed(output: &str) -> String {
    let lines: Vec<&str> = output.lines().collect();
    let shown: Vec<&str> = match lines.iter().position(|line| line.starts_with("error")) {
        Some(first) => lines[first..]
            .iter()
            .take_while(|line| !line.trim().is_empty())
            .take(PANEL_LINES)
            .copied()
            .collect(),
        None => lines[lines.len().saturating_sub(PANEL_LINES)..].to_vec(),
    };
    let mut text = shown.join("\n");
    if shown.len() < lines.len() {
        text.push_str("\n(the terminal has the whole output)");
    }
    text
}

/// The time and size of each file of the game.
type Snapshot = BTreeMap<PathBuf, (Option<SystemTime>, u64)>;

/// The files of the game at `game` that its module is built from: those of
/// `src/` and `assets/`, and `Cargo.toml`. Hidden files and backups (a name
/// that starts with `.` or ends with `~`), which editors write as one types,
/// are left out. A file that is gone as it is looked at is left out too.
fn snapshot(game: &Path) -> Snapshot {
    fn add(path: &Path, files: &mut Snapshot) {
        let Ok(metadata) = fs::metadata(path) else {
            return;
        };
        if !metadata.is_dir() {
            files.insert(
                path.to_path_buf(),
                (metadata.modified().ok(), metadata.len()),
            );
            return;
        }
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            if !is_scratch(&entry.file_name()) {
                add(&entry.path(), files);
            }
        }
    }
    let mut files = Snapshot::new();
    for name in ["src", "assets", "Cargo.toml"] {
        add(&game.join(name), &mut files);
    }
    files
}

/// Whether a file of this name is an editor's own.
fn is_scratch(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    name.starts_with('.') || name.ends_with('~')
}

/// What tells a save from the looks at the game's files.
#[derive(Debug)]
struct Watch {
    /// The files of the last build.
    built: Snapshot,
    /// Those of the last look.
    seen: Snapshot,
    /// When a look first differed from `built`: the time of a change that
    /// left no file with a time, a deletion.
    noticed: Option<SystemTime>,
}

impl Watch {
    fn new(files: Snapshot) -> Self {
        Self {
            seen: files.clone(),
            built: files,
            noticed: None,
        }
    }

    /// Takes the `files` of a look made at `now`. Once they differ from the
    /// last build's and are the same as at the look before, so that nothing is
    /// still being written, returns when they were saved: the latest time of a
    /// file that changed, or when the change was first seen if none has a time
    /// or the latest is [`STALE`].
    fn look(&mut self, files: Snapshot, now: SystemTime) -> Option<SystemTime> {
        if files == self.built {
            self.seen = files;
            self.noticed = None;
            return None;
        }
        let noticed = *self.noticed.get_or_insert(now);
        if files != self.seen {
            self.seen = files;
            return None;
        }
        let saved = files
            .iter()
            .filter(|&(path, entry)| self.built.get(path) != Some(entry))
            .filter_map(|(_, &(modified, _))| modified)
            .max()
            .filter(|&modified| {
                // An error is a file saved after the change was noticed.
                noticed
                    .duration_since(modified)
                    .map_or(true, |age| age < STALE)
            })
            .unwrap_or(noticed);
        self.built = files;
        self.noticed = None;
        Some(saved)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A directory of its own for a test, removed when dropped.
    pub(crate) struct Scratch(pub(crate) PathBuf);

    impl Scratch {
        pub(crate) fn new(name: &str) -> Self {
            let dir = env::temp_dir().join(format!("hive-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        pub(crate) fn write(&self, file: &str, text: &str) {
            let path = self.0.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The module of the game, built once for the tests, as `cargo run` builds
    /// it for a program in this test's profile.
    pub(crate) fn built_module() -> Module {
        static MODULE: std::sync::OnceLock<Module> = std::sync::OnceLock::new();
        MODULE
            .get_or_init(|| test_build().module().expect("the game's module builds"))
            .clone()
    }

    /// The build of a program in this test's target directory and profile.
    fn test_build() -> Build {
        // `<target>/<profile>/deps/<test>`.
        let exe = env::current_exe().unwrap();
        let profile = exe.parent().unwrap().parent().unwrap();
        Build::find(
            Some(env!("CARGO_MANIFEST_DIR").into()),
            &profile.join("sandbox"),
        )
        .expect("the game is beside the launcher")
    }

    /// Cargo's target directory of this test.
    pub(crate) fn target_dir() -> PathBuf {
        test_build().target
    }

    /// The file of the game's module, built in release if `release`, else as
    /// [`built_module`] builds it.
    pub(crate) fn built_module_file(release: bool) -> PathBuf {
        let mut build = test_build();
        if release {
            "release".clone_into(&mut build.profile_dir);
            build.module().expect("the game's module builds");
        } else {
            built_module();
        }
        build
            .target
            .join(TARGET)
            .join(&build.profile_dir)
            .join(FILE)
    }

    #[test]
    fn the_build_is_that_of_the_programs_target_directory_and_profile() {
        let manifest: OsString = env!("CARGO_MANIFEST_DIR").into();
        let exe = Path::new("t").join("release").join("sandbox");
        let build = Build::find(Some(manifest.clone()), &exe).unwrap();
        assert_eq!(build.target, Path::new("t"));
        assert_eq!(build.profile_dir, "release");
        assert!(build.game.ends_with("sandbox-game"), "{build:?}");
        // Not run by cargo, or by a cargo of other sources.
        assert_eq!(Build::find(None, &exe), None);
        assert_eq!(Build::find(Some("no/such/dir".into()), &exe), None);
    }

    #[test]
    fn a_save_a_half_written_file_and_a_deletion_are_built_once_they_settle() {
        let game = Scratch::new("watch");
        game.write("Cargo.toml", "a");
        game.write("src/lib.rs", "a");
        game.write("assets/textures/stone.png", "a");
        let mut watch = Watch::new(snapshot(&game.0));
        let now = SystemTime::now();
        let look = |watch: &mut Watch| watch.look(snapshot(&game.0), now);
        assert_eq!(look(&mut watch), None);

        // A save: one look to see it, one to see that it settled. An editor's
        // own files change nothing.
        game.write("src/.lib.rs.swp", "x");
        game.write("src/lib.rs~", "x");
        assert_eq!(look(&mut watch), None);
        assert_eq!(look(&mut watch), None);
        game.write("src/lib.rs", "ab");
        assert_eq!(look(&mut watch), None);
        let saved = look(&mut watch).unwrap();
        let modified = fs::metadata(game.0.join("src/lib.rs")).unwrap().modified();
        assert_eq!(saved, modified.unwrap());
        assert_eq!(look(&mut watch), None);

        // A file still being written waits.
        game.write("assets/textures/stone.png", "ab");
        assert_eq!(look(&mut watch), None);
        game.write("assets/textures/stone.png", "abc");
        assert_eq!(look(&mut watch), None);
        assert!(look(&mut watch).is_some());

        // A deletion has no file to date it: it is when it was first seen.
        fs::remove_file(game.0.join("assets/textures/stone.png")).unwrap();
        assert_eq!(look(&mut watch), None);
        assert_eq!(look(&mut watch), Some(now));
        assert_eq!(look(&mut watch), None);
    }

    #[test]
    fn a_file_brought_in_with_an_old_date_counts_from_when_it_was_seen() {
        let game = Scratch::new("old-date");
        let mut watch = Watch::new(snapshot(&game.0));
        game.write("assets/old.png", "a");
        let now = SystemTime::now();
        let yesterday = now - Duration::from_hours(24);
        fs::File::options()
            .write(true)
            .open(game.0.join("assets/old.png"))
            .unwrap()
            .set_modified(yesterday)
            .unwrap();
        assert_eq!(watch.look(snapshot(&game.0), now), None);
        assert_eq!(watch.look(snapshot(&game.0), now), Some(now));
    }

    #[test]
    fn outside_cargo_the_module_is_the_file_beside_the_program() {
        let dir = Scratch::new("beside");
        let exe = dir.0.join("sandbox");
        let why = first(&exe, None).unwrap_err().to_string();
        let wanted = dir.0.join(FILE).display().to_string();
        assert!(why.contains(&wanted), "{why}");
        assert!(why.contains("goes beside the program"), "{why}");
        // The smallest module there is: the magic number and the version.
        dir.write(FILE, "\0asm\u{1}\0\0\0");
        first(&exe, None).unwrap();
    }

    /// The `Cargo.toml` of a game of a test's own, a workspace of its own.
    pub(crate) const SCRATCH_MANIFEST: &str = "[package]\nname = \"sandbox-game\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\
         [lib]\ncrate-type = [\"cdylib\"]\n[features]\nmodule = []\n[workspace]\n";

    /// A game of its own for cargo to build as a module, of `source`.
    fn scratch_game(name: &str, source: &str) -> (Scratch, Build) {
        let game = Scratch::new(name);
        game.write("Cargo.toml", SCRATCH_MANIFEST);
        game.write("src/lib.rs", source);
        let build = Build {
            game: game.0.clone(),
            target: game.0.join("target"),
            profile_dir: "debug".to_owned(),
        };
        (game, build)
    }

    #[test]
    fn a_change_sends_building_then_what_came_of_it_until_nothing_receives() {
        // Far longer than cargo takes on an empty crate: only a hang reaches it.
        const PATIENCE: Duration = Duration::from_mins(2);
        let (game, build) = scratch_game("sends", "const FACTOR: f32 = \"four\";\n");
        let (updates, received) = mpsc::channel();
        // Nothing built yet, so what is there is a change.
        let thread = thread::spawn(move || watch(&build, Watch::new(Snapshot::new()), &updates));
        let next = || received.recv_timeout(PATIENCE).unwrap();

        assert!(matches!(next(), ModuleUpdate::Building));
        let update = next();
        let ModuleUpdate::Failed(why) = update else {
            panic!("{update:?}");
        };
        assert!(why.starts_with("error[E0308]"), "{why}");
        assert!(
            why.ends_with("(the terminal has the whole output)"),
            "{why}"
        );

        game.write("src/lib.rs", "//! Mended.\n");
        assert!(matches!(next(), ModuleUpdate::Building));
        let update = next();
        assert!(matches!(update, ModuleUpdate::Ready(_)), "{update:?}");

        drop(received);
        game.write("src/lib.rs", "//! Saved once more.\n");
        let since = SystemTime::now();
        while !thread.is_finished() {
            assert!(since.elapsed().unwrap() < PATIENCE, "still watching");
            thread::sleep(LOOK);
        }
        thread.join().unwrap();
    }

    #[test]
    fn a_module_that_does_not_compile_gives_cargos_errors() {
        let (_game, build) = scratch_game("broken", "const FACTOR: f32 = \"four\";\n");
        let output = build.module().unwrap_err();
        assert!(output.contains("error[E0308]"), "{output}");
        let shown = trimmed(&output);
        assert!(
            shown.starts_with("error[E0308]: mismatched types"),
            "{shown}"
        );
        assert!(shown.contains("lib.rs:1:"), "{shown}");
        assert!(
            shown.ends_with("(the terminal has the whole output)"),
            "{shown}"
        );
    }

    #[test]
    fn the_panel_gets_the_first_error_and_not_too_much_of_it() {
        let output = "   Compiling a\nwarning: w\n\nerror: first\n --> a.rs:1\n\nerror: second\n";
        assert_eq!(
            trimmed(output),
            "error: first\n --> a.rs:1\n(the terminal has the whole output)"
        );
        let long = format!("error: long\n{}", "  note\n".repeat(40));
        assert_eq!(trimmed(&long).lines().count(), PANEL_LINES + 1);
        assert_eq!(trimmed("error: short"), "error: short");
        assert_eq!(
            trimmed("something else\nwent wrong"),
            "something else\nwent wrong"
        );
    }
}
