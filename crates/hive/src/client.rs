//! The window and the app loop: [`run`] opens a window, draws what a game
//! presents and feeds the game's simulation with the keyboard and mouse.
//!
//! Only built with the Cargo feature `client` (on by default). Everything
//! that touches winit, the GPU or the clock is here; the loop's decisions
//! that can be tested without them live in [`Runner`](crate::Runner).
//!
//! The window shows the debug panel (ADR 0006): [`panel`] draws it from
//! plain data, [`debug`] runs it, records the loop's metrics and routes input
//! between the panel and the game, and [`app`] connects them to the window.
//! The panel is two columns, the metrics at the left and the settings at the
//! right, or the tabs of one window on a narrow screen. It lists a row per
//! metric that stays in its place ([`readings`]), each with a small graph of its
//! last frames, one of them large on top, and a frame picked there freezes the
//! panel; the group `frame` holds the frame's budget ([`history`]). The rows
//! and the groups of settings
//! scroll inside their windows. For a streamed world a window of its own maps
//! the state of the chunks around the camera ([`map`]); in a world of biomes
//! it also holds, under that, a map of the biomes ([`biome_map`]).
//! The key left of `1` hides and shows all of them.
//!
//! A left click outside the panel captures the mouse for mouse look and Escape
//! releases it ([`capture`] holds the rules, [`app`] applies them).
//!
//! The world's chunks reach the renderer through [`chunks`]: a cache of each
//! chunk's geometry, as instanced cubes or as a mesh from `hive-mesh`
//! ([`ChunkDrawing`], chosen live in the panel's `chunks` group, [`drawing`]),
//! rebuilt only when the chunk or a neighbour it reads changes. A streamed
//! world's are meshed by jobs, and a frame takes only so many bytes of them,
//! so that no frame waits for a mesher, except for the chunks a write of the
//! game's put out of date: a frame meshes a few of those itself, so that an
//! edit is drawn at once (ADR 0023).
//!
//! A [`Frame`](crate::Frame) that names a target has the block in the middle
//! of its view outlined: [`target`] casts that ray in the world, each frame,
//! for the window and for screenshots alike (ADR 0022). With the panel's
//! `physics` group on, the boxes the latest tick moved and the blocks that
//! stopped them are outlined too ([`bodies`], ADR 0026).
//!
//! The game's textures are decoded into one texture array right after `init`,
//! before any window or device ([`textures`]); [`app`] keeps it and hands it to
//! the renderer when that arrives.
//!
//! The game's sounds are decoded right after its textures and played from the
//! frame's camera ([`audio`]): each frame the app takes what the ticks asked
//! for, casts the rays for muffling and reverb and drives `hive-audio`'s mixer,
//! which fills `hive-platform`'s device. The panel's group `audio` sets it.
//!
//! With [`Config::hot_reload`] (on in debug builds) [`app`] also watches the
//! renderer's shader files and the files of the game's textures, and reloads
//! one when it is saved; a failure is listed on the panel until that shader or
//! texture loads again.
//!
//! A game that names a save ([`Config::save`]) has it opened before the window
//! and written by itself while it runs ([`saving`], ADR 0032); the panel's
//! group `save` sets how often and says how it went.
//!
//! What a game asks of the engine's settings (ADR 0038) is laid over the
//! crates' settings structs, and what the player sets on the panel over that
//! ([`tuning`]).
//!
//! Every value has a name in text ([`values`], ADR 0047): [`Config::values`]
//! and its counterparts set values by name before the first tick, and a wrong
//! one ends the run before any window; a drawing the world cannot draw is only
//! known after the first tick, and ends it then ([`drawing`]). The panel's
//! `copy state` copies what it shows as text, values included ([`state_text`]).
//!
//! [`run_module`] is the same loop for a game hosted as a module, which takes
//! new modules while it runs ([`modules`], ADR 0036): the swap, the textures
//! and sounds it brings, and the panel's group `game`.
//!
//! [`run_served`] is [`run_module`] for a page, which fetches the module and
//! follows the builds that the server announces ([`served`], ADR 0037).
//!
//! [`benchmark`](benchmark()) is the same loop with frames measured and the
//! window closed by itself ([`benchmark`](mod@benchmark), desktop only).
//! [`benchmark_served`] is its counterpart for a page: the module fetched as
//! [`run_served`] fetches it, played measured, and the report written into the
//! page.

mod app;
mod audio;
mod benchmark;
mod biome_map;
mod bodies;
mod buttons;
mod capture;
mod chunks;
mod debug;
mod devices;
mod drawing;
mod edits;
mod history;
mod jobs;
mod map;
mod modules;
mod panel;
mod readings;
mod saving;
mod scene;
mod screenshot;
mod served;
mod sky;
mod state_text;
mod stats;
mod target;
mod textures;
mod tuning;
mod values;

use std::cell::{OnceCell, RefCell};
use std::error::Error;
use std::fmt;
use std::rc::Rc;
use std::sync::mpsc::Receiver;

use hive_assets::{SoundError, TextureError};
use hive_platform::IS_WEB;
use hive_platform::storage::SaveName;
use hive_platform::window::winit::event_loop::{ControlFlow, EventLoop, EventLoopProxy};
use hive_platform::window::{block_on, run_event_loop, spawn};
use hive_render::{RenderError, Renderer};

pub use benchmark::{
    Benchmark, BenchmarkReport, GpuAverage, LongestTime, SlowFrame, TimeSpread, benchmark,
};
pub use drawing::ChunkDrawing;
pub use hive_render::{FrustumCulling, Wireframe};
pub use modules::{GameStatus, ModuleUpdate};
pub use saving::SaveStatus;
pub use screenshot::{Image, Screenshot, ScreenshotError, screenshot};
pub use served::{Served, benchmark_served, run_served};
pub use values::{Values, ValuesError};

use crate::{Game, GameFault, ModuleGame, Program, Runner, SetupError, TickRate};
use modules::{Hosting, Modules};

/// How [`run`] opens the window and ticks the game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The window title (on the web, the page keeps its own title).
    pub title: String,
    /// The simulation's ticks per second.
    pub tick_rate: TickRate,
    /// Watch the engine's shader files (`hive_render::SHADER_FILES`) and the
    /// files of the game's textures ([`TextureDef::path`](crate::TextureDef)),
    /// and swap in the new content of one when it is saved, without a restart.
    /// A shader that does not compile, or a picture that cannot be read or
    /// used (not a texture, or of another size), is refused: the last good one
    /// keeps drawing and the error shows on the debug panel and in the log.
    /// Files are found at their source path at compile time, so this works only
    /// on the machine that built the program, and only in a debug build: one
    /// without `debug_assertions` does not carry the paths of the shaders nor
    /// those of [`texture!`](crate::texture). A file that does not
    /// exist at the start is logged once and not watched. No effect on the
    /// web, which has no files. Defaults to `cfg!(debug_assertions)`: on in
    /// debug builds, off in release.
    pub hot_reload: bool,
    /// The save of the game (ADR 0032). It is opened before the first tick,
    /// then what changed is written every 5 s (the panel's `interval (s)`),
    /// when the window is minimized or hidden, and when it closes. `None`, the
    /// default, plays unsaved. A [`benchmark`](benchmark()) never opens it.
    pub save: Option<SaveName>,
    /// Values to set before the first tick, by name ([`Values`]): over the
    /// parameters a save restored and, in a [`benchmark`](benchmark()), over
    /// what the benchmark sets. A setting a game may ask for is then held as one
    /// moved by hand is. None by default. A drawing the world cannot draw
    /// (`chunks.drawing`, `chunks.remesh_every_frame`) is refused only after
    /// the first tick, which tells what kind of world it is.
    pub values: Values,
    /// What the launcher opened, in words its own command line or address takes,
    /// such as `--world terrain`: the line `start` of the text that the panel's
    /// button `copy state` copies. Empty, the default, has no such line.
    pub start: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            title: "HIVE".to_owned(),
            tick_rate: TickRate::DEFAULT,
            hot_reload: cfg!(debug_assertions),
            save: None,
            values: Values::default(),
            start: String::new(),
        }
    }
}

/// Why [`run`], [`run_served`] or [`benchmark`](benchmark()) ended with an
/// error.
#[derive(Debug)]
pub enum RunError {
    /// The game's `init` was refused ([`SetupError`]).
    Setup(SetupError),
    /// The module of a hosted game did not start ([`run_module`]).
    Module(GameFault),
    /// The game failed during a benchmark, which would measure a game that
    /// stands still: a stage of generation did, or a hosted one's module.
    Fault(GameFault),
    /// A texture the game declared cannot be used: not a PNG that can be a
    /// texture, or of another size than the others.
    Texture {
        /// The texture's name, as declared.
        name: String,
        /// What is wrong with it.
        error: TextureError,
    },
    /// A sound the game declared cannot be used: not a WAV file that can be
    /// played.
    Sound {
        /// The sound's name, as declared.
        name: String,
        /// What is wrong with it.
        error: SoundError,
    },
    /// The event loop or the window could not be created or ended abnormally.
    Window(Box<dyn Error + Send + Sync>),
    /// The GPU could not be set up, or was lost.
    Render(RenderError),
    /// What was asked for does not exist on this platform:
    /// [`benchmark`](benchmark()) on the web, or [`run_served`] or
    /// [`benchmark_served`] on desktop.
    Unsupported,
    /// The page of [`run_served`] or [`benchmark_served`] did not get its
    /// game's module.
    Fetch {
        /// The address asked for.
        url: String,
        /// Why there is no module.
        reason: String,
    },
    /// A benchmark's window did not have the size asked for when its skipped
    /// ticks ended.
    WindowSize {
        /// [`Benchmark::size`].
        wanted: (u32, u32),
        /// The window's size then, in physical pixels.
        actual: (u32, u32),
    },
    /// A benchmark's window was closed, hidden or resized before the end.
    Interrupted,
    /// The save of [`Config::save`] cannot be used, and why: another holds it,
    /// it cannot be read or is not one the game can open, so the game did not
    /// start; or its last write, as the window closed, failed.
    Save(String),
    /// A value of [`Config::values`] or [`Benchmark::values`] cannot be set,
    /// and why, naming it.
    Value(String),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setup(e) => write!(f, "the game could not start: {e}"),
            Self::Module(fault) => write!(f, "the game's module could not start: {fault}"),
            Self::Fault(fault) => write!(f, "the game failed: {fault}"),
            Self::Texture { name, error } => {
                write!(f, "the texture {name:?} cannot be used: {error}")
            }
            Self::Sound { name, error } => {
                write!(f, "the sound {name:?} cannot be used: {error}")
            }
            Self::Window(e) => write!(f, "the window failed: {e}"),
            Self::Render(e) => write!(f, "the renderer failed: {e}"),
            Self::Unsupported => write!(f, "this is not supported on this platform"),
            Self::Fetch { url, reason } => write!(f, "cannot fetch {url}: {reason}"),
            Self::WindowSize { wanted, actual } => write!(
                f,
                "the window is {}x{} pixels, not the {}x{} the benchmark needs",
                actual.0, actual.1, wanted.0, wanted.1
            ),
            Self::Interrupted => write!(
                f,
                "the benchmark was interrupted: its window was closed, hidden or resized"
            ),
            Self::Save(reason) => write!(f, "cannot use the save: {reason}"),
            Self::Value(reason) => f.write_str(reason),
        }
    }
}

impl Error for RunError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Setup(e) => Some(e),
            Self::Module(fault) | Self::Fault(fault) => Some(fault),
            Self::Texture { error, .. } => Some(error),
            Self::Sound { error, .. } => Some(error),
            Self::Window(e) => Some(e.as_ref()),
            Self::Render(e) => Some(e),
            Self::Unsupported
            | Self::Fetch { .. }
            | Self::WindowSize { .. }
            | Self::Interrupted
            | Self::Save(_)
            | Self::Value(_) => None,
        }
    }
}

impl RunError {
    /// Why a game did not start: a linked game's error, or a hosted game's,
    /// whose refused declarations are a linked game's error too.
    fn start(fault: impl Into<GameFault>) -> Self {
        match fault.into() {
            GameFault::Setup(error) => Self::Setup(error),
            fault => Self::Module(fault),
        }
    }
}

/// What the loop does besides playing.
enum Mode<P: Program> {
    Play,
    /// Measure the frames and close by itself.
    Benchmark(Rc<RefCell<benchmark::BenchmarkRun>>),
    /// Take new modules of the hosted game.
    Hosted(Hosting<P>),
}

/// What the app receives from outside the window's own events.
enum UserEvent {
    /// The renderer finished starting up (or failed to).
    Renderer(Result<Renderer, RenderError>),
}

/// How the app sends itself a [`UserEvent`]: through the window loop's proxy.
/// A function, so that a test can make an app without a loop.
type SendEvent = Rc<dyn Fn(UserEvent)>;

/// The value of `name` in the query of the page's address, the part after `?`:
/// empty for a word with no `=`, `None` if it is not there, and always `None`
/// on desktop. For a launcher that lets the address say what a page does, such
/// as [`benchmark_served`].
///
/// The value is given as the address has it: nothing is percent-decoded.
pub fn page_query(name: &str) -> Option<String> {
    hive_platform::window::page_query(name)
}

/// Tells the user that the program cannot go on: in the log and, in a page,
/// over the canvas. The `run` functions do so with their own errors; this is for
/// a launcher that refuses something before it calls one, such as a word of
/// [`page_query`], since a page shows nothing of what `main` returns.
pub fn show_fatal_error(message: &str) {
    // A launcher may call this before any `run` function has set logging up,
    // and the record would be dropped.
    hive_platform::init_logging();
    hive_platform::window::show_fatal_error(message);
}

/// Runs `game` in a window until it is closed.
///
/// Logging is set up first (`hive_platform::init_logging`). The simulation
/// ticks at `config.tick_rate`, independent of the frame rate, and each frame
/// draws the game's `present` interpolated between ticks, with the debug panel
/// over it (FPS, timings, the renderer's settings and the game's parameters;
/// the key left of `1`, `Backquote` physically, hides and shows it). While the
/// pointer is over the panel, or a text field of it has the keyboard focus,
/// the game does not receive that input. A left click outside the panel
/// captures the mouse for looking around (that click does not reach the
/// game); Escape while it is captured releases it and never reaches the
/// game. A shader or texture that fails to hot reload is listed on the panel
/// and logged, so with the panel hidden the log still has it. The sounds the
/// game asks for are heard from the camera of the frame; on the web only from
/// the first key or mouse press, and a machine with no sound output runs in
/// silence. While the
/// window is minimized or hidden the loop sleeps and the simulation pauses;
/// a long stall drops time instead of catching up (see
/// [`FixedClock`](crate::FixedClock)).
///
/// With [`Config::save`] the game starts over its save, as
/// [`Runner::open`] does, and is saved by itself. Where there is nowhere to
/// store saves it runs unsaved, and the panel and the log say why.
///
/// Native: returns when the window closes. Web: the browser owns the loop, so
/// this returns `Ok(())` as soon as the loop is started, and later failures
/// are shown in the page. With a save it returns before the save is open, so
/// every later failure, `init`'s included, is shown in the page.
///
/// # Errors
///
/// [`RunError::Setup`] if the game's `init` fails, [`RunError::Texture`] if a
/// texture it declared cannot be used, [`RunError::Sound`] if a sound cannot,
/// (these before any window opens), [`RunError::Value`] if one of
/// [`Config::values`] cannot be set: before any window opens, except a drawing
/// the world cannot draw, found after the first tick, once the window has shown
/// a frame (on the web it is reported in the page, after this has returned),
/// [`RunError::Window`] if the event loop or the window cannot be made,
/// [`RunError::Render`] if the GPU cannot be set up or is lost (native only: on
/// the web the failure is reported in the page, after this has returned),
/// [`RunError::Save`] if the save is held by another or cannot be opened
/// (before any window, and nothing is written), or if its last write failed
/// (native only, after the window closed). The
/// error is also shown with `hive_platform::window::show_fatal_error`.
pub fn run<G: Game>(game: G, config: Config) -> Result<(), RunError> {
    start(game, config, Mode::Play)
}

/// [`run`] for a game hosted as a module (ADR 0035), which takes the
/// [`ModuleUpdate`]s that `updates` carries while it runs.
///
/// Each update is followed at the start of a frame, between two ticks. A
/// [`ModuleUpdate::Ready`] module replaces the running one and keeps the world
/// ([`Runner::reload`]), its textures and sounds in the place of the old ones:
/// a texture no longer declared keeps its layer, as solid magenta if the new
/// ones have another size, and the sounds under way finish. A module that
/// cannot be used, one of its textures or sounds included, leaves the old one
/// running. A module that fails while it runs pauses the game, with the last
/// picture, until another is taken; nothing is saved meanwhile. The panel's
/// group `game` and the log say what happened, with how long a swap held the
/// frame.
///
/// # Errors
///
/// Those of [`run`], and [`RunError::Module`] if the first module does not
/// start; a module that only declares something refused is
/// [`RunError::Setup`], as a linked game is. Both, like a bad texture or
/// sound, come before any window.
pub fn run_module(
    game: ModuleGame,
    updates: Receiver<ModuleUpdate>,
    config: Config,
) -> Result<(), RunError> {
    let hosting = Hosting {
        modules: Modules::new(updates),
        hosted: |runner| runner,
    };
    start(game, config, Mode::Hosted(hosting))
}

/// [`run`], as `mode` says.
fn start<P: Program>(game: P, config: Config, mode: Mode<P>) -> Result<(), RunError> {
    hive_platform::init_logging();

    let Some(name) = config.save.clone() else {
        let runner = Runner::new(game, config.tick_rate).map_err(|e| fatal(RunError::start(e)))?;
        return launch(runner, None, config, mode);
    };
    let opening = saving::open(game, config.tick_rate, name);
    if IS_WEB {
        // The page cannot wait: the rest of the start runs once the save is
        // open, and shows its own failures.
        spawn(async move {
            let _ = opening
                .await
                .map_err(fatal)
                .and_then(|(runner, saving)| launch(runner, Some(saving), config, mode));
        });
        return Ok(());
    }
    // `block_on` returns `None` only on the web, handled above.
    let (runner, saving) = block_on(opening)
        .unwrap_or(Err(RunError::Unsupported))
        .map_err(fatal)?;
    launch(runner, Some(saving), config, mode)
}

/// The rest of [`start`], with the game ready to tick: decodes its assets and
/// runs the window.
fn launch<P: Program>(
    runner: Runner<P>,
    saving: Option<saving::Saving>,
    config: Config,
    mode: Mode<P>,
) -> Result<(), RunError> {
    let textures = textures::decode(runner.textures())
        .map_err(|(name, error)| fatal(RunError::Texture { name, error }))?;
    let sounds = audio::decode(runner.sounds())
        .map_err(|(name, error)| fatal(RunError::Sound { name, error }))?;
    let failure = Rc::new(RefCell::new(None));
    // Filled once the loop is made, which is after the app: the values are set
    // on the app, and a wrong one must end the run before there is a loop.
    let proxy = Rc::new(OnceCell::new());
    let send: SendEvent = {
        let proxy: Rc<OnceCell<EventLoopProxy<UserEvent>>> = Rc::clone(&proxy);
        Rc::new(move |event| {
            // The loop having ended is the only way this fails, and then nobody
            // is left to care.
            if let Some(proxy) = proxy.get() {
                let _ = proxy.send_event(event);
            }
        })
    };
    let mut app = app::App::new(
        runner,
        app::Assets { textures, sounds },
        config.title,
        send,
        Rc::clone(&failure),
        config.tick_rate,
        config.hot_reload,
    );
    app.opened_as(config.start);
    if let Some(saving) = saving {
        app.keep(saving);
    }
    match mode {
        Mode::Play => {}
        Mode::Benchmark(run) => app.measure(run),
        Mode::Hosted(hosting) => app.host(hosting),
    }
    // Last: over what the benchmark sets.
    app.set_values(&config.values)
        .map_err(|reason| fatal(RunError::Value(reason)))?;
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .map_err(|e| fatal(RunError::Window(Box::new(e))))?;
    // The loop only wakes for events and for the redraws it asks for, so a
    // sleeping window uses no CPU.
    event_loop.set_control_flow(ControlFlow::Wait);
    // Empty until here, so this cannot fail.
    let _ = proxy.set(event_loop.create_proxy());
    run_event_loop(event_loop, app).map_err(|e| fatal(RunError::Window(Box::new(e))))?;
    // The binding ends the borrow before `failure` is dropped.
    let result = failure.borrow_mut().take();
    result.map_or(Ok(()), Err)
}

/// Shows an error to the user and hands it back, for `map_err`.
fn fatal(error: RunError) -> RunError {
    show_fatal_error(&error.to_string());
    error
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Frame, PresentInput, Setup, SoundDef, TextureDef, TickInput, World};

    struct Quiet;

    impl Game for Quiet {
        fn init(&mut self, _: &mut Setup) -> Result<(), SetupError> {
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, _: &mut World) {}

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn run_stops_at_a_wrong_value_before_any_window() {
        // As for a texture: no display is needed to get here.
        let config = Config {
            values: "render.vsync=off,render.vsinc=off".parse().unwrap(),
            ..Config::default()
        };
        match run(Quiet, config) {
            Err(RunError::Value(reason)) => {
                assert!(reason.contains("render.vsinc"), "{reason}");
            }
            other => panic!("expected Value, got {other:?}"),
        }
    }

    #[test]
    fn a_game_has_no_save_unless_it_names_one() {
        assert_eq!(Config::default().save, None);
    }

    struct BrokenTexture;

    impl Game for BrokenTexture {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            setup.texture(&TextureDef {
                name: "test:broken".to_owned(),
                png: b"not a picture".to_vec(),
                path: None,
            })?;
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, _: &mut World) {}

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn run_stops_at_an_unusable_texture_before_any_window() {
        // No display is needed: `run` returns before it makes the event loop,
        // which would panic here, off the main thread.
        match run(BrokenTexture, Config::default()) {
            Err(RunError::Texture { name, error }) => {
                assert_eq!(name, "test:broken");
                assert!(matches!(error, TextureError::Decode(_)), "{error:?}");
            }
            other => panic!("expected Texture, got {other:?}"),
        }
    }

    #[test]
    fn run_module_stops_at_a_first_module_that_does_not_start() {
        use crate::module_game::tests::game;

        let (_send, updates) = std::sync::mpsc::channel();
        let error = run_module(game(&[("panic", "init")]), updates, Config::default());
        assert!(
            matches!(error, Err(RunError::Module(GameFault::Panic(_)))),
            "{error:?}"
        );
        // What it declares is refused as a linked game's is.
        let (_send, updates) = std::sync::mpsc::channel();
        let error = run_module(game(&[("refuse", "init")]), updates, Config::default());
        assert!(matches!(error, Err(RunError::Setup(_))), "{error:?}");
    }

    struct BrokenSound;

    impl Game for BrokenSound {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            setup.sound(&SoundDef {
                name: "test:broken".to_owned(),
                wav: b"not a sound".to_vec(),
            })?;
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, _: &mut World) {}

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn run_stops_at_an_unusable_sound_before_any_window() {
        match run(BrokenSound, Config::default()) {
            Err(error @ RunError::Sound { .. }) => {
                assert!(error.to_string().contains("test:broken"), "{error}");
                assert!(matches!(
                    error,
                    RunError::Sound {
                        error: SoundError::Decode(_),
                        ..
                    }
                ));
            }
            other => panic!("expected Sound, got {other:?}"),
        }
    }
}
