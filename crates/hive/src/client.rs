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
//! The panel graphs the last frame times against a budget ([`history`]), and
//! scrolls when it is taller than the window. For a streamed world a second
//! window beside it maps the state of the chunks around the camera ([`map`]).
//! The key left of `1` hides and shows both.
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
//! [`benchmark`](benchmark()) is the same loop with frames measured and the
//! window closed by itself ([`benchmark`](mod@benchmark), desktop only).

mod app;
mod audio;
mod benchmark;
mod bodies;
mod buttons;
mod capture;
mod chunks;
mod debug;
mod devices;
mod drawing;
mod history;
mod map;
mod panel;
mod scene;
mod screenshot;
mod stats;
mod target;
mod textures;

use std::cell::RefCell;
use std::error::Error;
use std::fmt;
use std::rc::Rc;

use hive_assets::{SoundError, TextureError};
use hive_platform::window::winit::event_loop::{ControlFlow, EventLoop};
use hive_platform::window::{run_event_loop, show_fatal_error};
use hive_render::{RenderError, Renderer};

pub use benchmark::{Benchmark, BenchmarkReport, SlowFrame, benchmark};
pub use drawing::ChunkDrawing;
pub use hive_render::Wireframe;
pub use screenshot::{Image, Screenshot, ScreenshotError, screenshot};

use crate::{Game, Runner, SetupError, TickRate};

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
}

impl Default for Config {
    fn default() -> Self {
        Self {
            title: "HIVE".to_owned(),
            tick_rate: TickRate::DEFAULT,
            hot_reload: cfg!(debug_assertions),
        }
    }
}

/// Why [`run`] or [`benchmark`](benchmark()) ended with an error.
#[derive(Debug)]
pub enum RunError {
    /// The game's `init` was refused ([`SetupError`]).
    Setup(SetupError),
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
    /// A benchmark was asked for on the web, where there is none.
    Unsupported,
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
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setup(e) => write!(f, "the game could not start: {e}"),
            Self::Texture { name, error } => {
                write!(f, "the texture {name:?} cannot be used: {error}")
            }
            Self::Sound { name, error } => {
                write!(f, "the sound {name:?} cannot be used: {error}")
            }
            Self::Window(e) => write!(f, "the window failed: {e}"),
            Self::Render(e) => write!(f, "the renderer failed: {e}"),
            Self::Unsupported => write!(f, "benchmarks are not supported on the web"),
            Self::WindowSize { wanted, actual } => write!(
                f,
                "the window is {}x{} pixels, not the {}x{} the benchmark needs",
                actual.0, actual.1, wanted.0, wanted.1
            ),
            Self::Interrupted => write!(
                f,
                "the benchmark was interrupted: its window was closed, hidden or resized"
            ),
        }
    }
}

impl Error for RunError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Setup(e) => Some(e),
            Self::Texture { error, .. } => Some(error),
            Self::Sound { error, .. } => Some(error),
            Self::Window(e) => Some(e.as_ref()),
            Self::Render(e) => Some(e),
            Self::Unsupported | Self::WindowSize { .. } | Self::Interrupted => None,
        }
    }
}

/// What the app receives from outside the window's own events.
enum UserEvent {
    /// The renderer finished starting up (or failed to).
    Renderer(Result<Renderer, RenderError>),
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
/// Native: returns when the window closes. Web: the browser owns the loop, so
/// this returns `Ok(())` as soon as the loop is started, and later failures
/// are shown in the page.
///
/// # Errors
///
/// [`RunError::Setup`] if the game's `init` fails, [`RunError::Texture`] if a
/// texture it declared cannot be used, [`RunError::Sound`] if a sound cannot
/// (both before any window opens),
/// [`RunError::Window`] if the event loop or the window cannot be made,
/// [`RunError::Render`] if the GPU cannot be set up or is lost (native only: on
/// the web the failure is reported in the page, after this has returned). The
/// error is also shown with `hive_platform::window::show_fatal_error`.
pub fn run<G: Game>(game: G, config: Config) -> Result<(), RunError> {
    start(game, config, None)
}

/// [`run`], measured by `benchmark` when there is one.
fn start<G: Game>(
    game: G,
    config: Config,
    benchmark: Option<Rc<RefCell<benchmark::BenchmarkRun>>>,
) -> Result<(), RunError> {
    hive_platform::init_logging();

    let runner = Runner::new(game, config.tick_rate).map_err(|e| fatal(RunError::Setup(e)))?;
    let textures = textures::decode(runner.textures())
        .map_err(|(name, error)| fatal(RunError::Texture { name, error }))?;
    let sounds = audio::decode(runner.sounds())
        .map_err(|(name, error)| fatal(RunError::Sound { name, error }))?;
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .map_err(|e| fatal(RunError::Window(Box::new(e))))?;
    // The loop only wakes for events and for the redraws it asks for, so a
    // sleeping window uses no CPU.
    event_loop.set_control_flow(ControlFlow::Wait);

    let failure = Rc::new(RefCell::new(None));
    let mut app = app::App::new(
        runner,
        app::Assets { textures, sounds },
        config.title,
        event_loop.create_proxy(),
        Rc::clone(&failure),
        config.tick_rate,
        config.hot_reload,
    );
    if let Some(benchmark) = benchmark {
        app.measure(benchmark);
    }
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
