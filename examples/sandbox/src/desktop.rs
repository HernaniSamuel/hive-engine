//! The desktop's half of the launcher: the command line, the screenshot scenes,
//! the benchmark, the recording and the window, whose game is the module that
//! `rebuild.rs` builds (ADR 0035).

#[path = "rebuild.rs"]
mod rebuild;

#[cfg(test)]
#[path = "hosted_tests.rs"]
mod hosted_tests;

#[cfg(test)]
#[path = "hook_tests.rs"]
mod hook_tests;

use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hive::{
    Benchmark, ChunkDrawing, Config, FrustumCulling, GameStatus, ModuleGame, Options, SaveName,
    SaveNameError, SaveStatus, Screenshot, TickRate, Values, Wireframe,
};
use sandbox_game::{Flight, HOLD_TICKS, Opening, Recording, WorldKind, create, options};

use crate::view;

/// The sandbox's name among the games that store saves.
const GAME: &str = "sandbox";

/// The save of `world` that `--save name` asks for, or without one the world's
/// own, so that a save is never opened by the other world: `terrain`, or
/// `terrain-name`.
///
/// # Errors
///
/// A [`SaveNameError`] if `name` cannot name a save, or is too long once the
/// world's name is put before it.
fn save_name(world: WorldKind, name: Option<&str>) -> Result<SaveName, SaveNameError> {
    match name {
        None => SaveName::new(GAME, world.name()),
        Some(name) => {
            // By itself first: an empty one would pass with the world's before
            // it.
            SaveName::new(GAME, name)?;
            SaveName::new(GAME, &format!("{}-{name}", world.name()))
        }
    }
}

/// A wrong command line.
pub(crate) struct UsageError(String);

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

// `main` prints a returned error with `Debug`: show the message, not a quoted
// string.
impl fmt::Debug for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Error for UsageError {}

/// What the window starts with: the tick rate (`--tick-rate <hz>`), the world
/// (`--world <name>`) and the save (`--save <name>` or `--no-save`), or their
/// defaults. A page, which has no arguments, writes those defaults out itself
/// (`page.rs`).
pub(crate) fn parse_window(
    args: impl IntoIterator<Item = String>,
) -> Result<(TickRate, WorldKind, Option<SaveName>), UsageError> {
    let mut rate = TickRate::DEFAULT;
    let mut world = WorldKind::default();
    let mut save = None;
    let mut unsaved = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--tick-rate" => {
                rate = args
                    .next()
                    .and_then(|hz| hz.parse().ok())
                    .and_then(TickRate::new)
                    .ok_or_else(|| {
                        UsageError(format!(
                            "--tick-rate expects {} to {}",
                            TickRate::MIN_HZ,
                            TickRate::MAX_HZ
                        ))
                    })?;
            }
            "--world" => {
                let name = args.next().ok_or_else(|| {
                    UsageError(format!("--world expects a world: {}", WorldKind::names()))
                })?;
                world = WorldKind::from_name(&name).ok_or_else(|| {
                    UsageError(format!(
                        "unknown world {name:?}; the worlds are: {}",
                        WorldKind::names()
                    ))
                })?;
            }
            "--save" => {
                // `--no-save` could name a save, so a flag is never one.
                let name = args.next().filter(|name| !name.starts_with("--"));
                save = Some(name.ok_or_else(|| UsageError("--save expects a name".to_owned()))?);
            }
            "--no-save" => unsaved = true,
            _ => return Err(UsageError(format!("unknown argument {arg:?}"))),
        }
    }
    if unsaved && save.is_some() {
        return Err(UsageError(
            "--save and --no-save cannot go together".to_owned(),
        ));
    }
    let save = if unsaved {
        None
    } else {
        // After the loop: the name depends on the world, wherever it stands.
        let name =
            save_name(world, save.as_deref()).map_err(|error| UsageError(error.to_string()))?;
        Some(name)
    };
    Ok((rate, world, save))
}

/// A picture `--screenshot` can take: a fixed state of the game, so the same
/// scene is the same image on every run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scene {
    /// The shapes seen from the start view after `SCENE_TICKS` ticks, borders
    /// on, no panel.
    Chunk,
    /// The same, with the debug panel over it, in a picture of `PANEL_SIZE`.
    Panel,
    /// The same as `Chunk`, with the edges of every visible triangle drawn
    /// over the faces (`Wireframe::On`).
    Wireframe,
    /// The chunk as the naive mesh, with the edges of the hidden faces too
    /// (`Wireframe::XRay`): the faces between blocks show through.
    XRay,
    /// The terrain from its start view after `SCENE_TICKS` ticks, loaded
    /// whole, borders off.
    Terrain,
    /// The same view partly loaded (`STREAMING_JOBS_PER_TICK`), with the debug
    /// panel and the map of the chunks.
    Streaming,
    /// The shapes from close by after the game's fixed edits, with what
    /// editing adds to a frame: the outline, the crosshair and the cube.
    Editing,
    /// Tall mountains seen from over them, loaded whole, borders off.
    Mountains,
    /// The shapes with the collision boxes on, borders off: a body pushed
    /// against a step of the stairs, seen from farther than the reach.
    Collision,
    /// `Panel` in a picture of `NARROW_SIZE`, under 1000 points, where the
    /// panel is one window with the metrics and the settings as tabs.
    Narrow,
    /// `Panel` with the panel's `save` group and `SAVE_FAILURE` under it.
    Saving,
    /// `Panel` with the panel's group `game` after a build that failed with
    /// `BUILD_FAILURE`.
    Reload,
    /// The brick room of the rooms from inside, after `ROOMS_TICKS` ticks,
    /// with the panel in a picture of `PANEL_SIZE`, borders off.
    Rooms,
    /// `Terrain` after a crater and a ball of brick were ordered on its first
    /// tick, when none of the terrain had loaded.
    Blast,
    /// The sky the window has, over the terrain, loaded whole: the black hole
    /// in the upper half of the picture and the hills at its bottom, borders
    /// off.
    Sky,
    /// The world of biomes from its start view, loaded whole, borders off: a
    /// border between biomes.
    Biomes,
    /// `Biomes` with the debug panel, the map of the chunks folded and the map
    /// of the biomes under it, in a picture of `PANEL_SIZE`.
    BiomeMap,
    /// Among the trees of the world of biomes, at eye height, loaded whole,
    /// borders on, no panel.
    Forest,
    /// The world of biomes from a little above a beach, the sea on one side,
    /// loaded whole, borders off.
    Coast,
    /// The world of biomes from among its floating islands, a little below
    /// their tops, the land under them, loaded whole, borders off.
    Islands,
    /// The world of biomes from a little above a village, a road leaving it,
    /// loaded whole, borders off.
    Village,
}

/// Ticks of every scene, at `SCREENSHOT_HZ`; the first one fills the chunk of
/// the shapes; the terrain is loaded whole after them. The picture is drawn with
/// `alpha` 0, so it shows the hue of the tick before the last: 25 of a turn of
/// 300, the middle of the first sector (`sector` = 0.5 in `hue_color`), whose
/// color is orange, sRGB (0.8, 0.56, 0.32). A hue in the middle of a sector
/// keeps one ulp of float error from flipping the color into the next sector.
/// Nothing moves the camera, so it is at the start view.
const SCENE_TICKS: u32 = 26;

/// Ticks of the scene `rooms`: one second, twice what the game takes to move
/// its sound all the way to a room's material (the M12c plan).
const ROOMS_TICKS: u32 = SCREENSHOT_HZ;

/// The jobs run after each tick of the scene `streaming`. Measured with it:
/// after `SCENE_TICKS` ticks the map then has chunks waiting, generating,
/// loaded and not meshed, drawn and with nothing to draw.
const STREAMING_JOBS_PER_TICK: u32 = 40;

/// Tick rate of the scenes: the default, written out so that a scene does not
/// change if the default does.
const SCREENSHOT_HZ: u32 = 30;

/// Size of a screenshot: large enough to read a panel, small enough to open
/// quickly.
const SCREENSHOT_SIZE: (u32, u32) = (1280, 720);

/// Size of the scenes `panel`, `saving`, `reload`, `rooms` and `biome-map`: the width of
/// the others, and a height at which both of the panel's columns are whole,
/// the group `save` included.
const PANEL_SIZE: (u32, u32) = (SCREENSHOT_SIZE.0, 1360);

/// Size of the scene `narrow`: under the 1000 points at which the panel's two
/// columns become tabs, at the height the M18b plan gives it.
const NARROW_SIZE: (u32, u32) = (800, 960);

/// What the scene `saving` says of its save, as a full disk would.
const SAVE_FAILURE: &str =
    "the storage of the save failed: cannot write world.hive: no space left on device";

/// What the scene `reload` says of its build, as cargo would print it; the
/// panel shows of it what it shows of a real one.
const BUILD_FAILURE: &str = "   Compiling sandbox-game v0.1.0
error[E0308]: mismatched types
   --> examples/sandbox-game/src/lib.rs:170:26
    |
170 | const FAST_FACTOR: f32 = 4;
    |                    ---   ^ expected `f32`, found integer
    |
help: consider using a float literal
    |
170 | const FAST_FACTOR: f32 = 4.0;
    |                           ++

error: could not compile `sandbox-game` (lib) due to 1 previous error
";

/// Where screenshots go, `target/screenshots`, relative to the current
/// directory (agents run from the repository root). `target/` is not
/// committed. Built from its components, so that the path printed on Windows
/// has one kind of separator.
fn screenshot_dir() -> PathBuf {
    ["target", "screenshots"].iter().collect()
}

impl Scene {
    const ALL: [Self; 21] = [
        Self::Chunk,
        Self::Panel,
        Self::Wireframe,
        Self::XRay,
        Self::Terrain,
        Self::Streaming,
        Self::Editing,
        Self::Mountains,
        Self::Collision,
        Self::Narrow,
        Self::Saving,
        Self::Reload,
        Self::Rooms,
        Self::Blast,
        Self::Sky,
        Self::Biomes,
        Self::BiomeMap,
        Self::Forest,
        Self::Coast,
        Self::Islands,
        Self::Village,
    ];

    /// The name on the command line and in the file name.
    fn name(self) -> &'static str {
        match self {
            Self::Chunk => "chunk",
            Self::Panel => "panel",
            Self::Wireframe => "wireframe",
            Self::XRay => "xray",
            Self::Terrain => "terrain",
            Self::Streaming => "streaming",
            Self::Editing => "editing",
            Self::Mountains => "mountains",
            Self::Collision => "collision",
            Self::Narrow => "narrow",
            Self::Saving => "saving",
            Self::Reload => "reload",
            Self::Rooms => "rooms",
            Self::Blast => "blast",
            Self::Sky => "sky",
            Self::Biomes => "biomes",
            Self::BiomeMap => "biome-map",
            Self::Forest => "forest",
            Self::Coast => "coast",
            Self::Islands => "islands",
            Self::Village => "village",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|scene| scene.name() == name)
    }

    /// The names of every scene, for messages.
    fn names() -> String {
        Self::ALL.map(Self::name).join(", ")
    }

    /// The world the scene shows.
    fn world(self) -> WorldKind {
        match self {
            Self::Terrain | Self::Streaming | Self::Mountains | Self::Blast | Self::Sky => {
                WorldKind::Terrain
            }
            Self::Chunk
            | Self::Panel
            | Self::Wireframe
            | Self::XRay
            | Self::Editing
            | Self::Collision
            | Self::Narrow
            | Self::Saving
            | Self::Reload => WorldKind::Shapes,
            Self::Rooms => WorldKind::Rooms,
            Self::Biomes
            | Self::BiomeMap
            | Self::Forest
            | Self::Coast
            | Self::Islands
            | Self::Village => WorldKind::Biomes,
        }
    }

    /// What the scene's game is made from, linked or hosted.
    fn options(self) -> Options {
        let opening = match self {
            Self::Editing => Opening::Editing,
            Self::Mountains => Opening::Mountains,
            Self::Collision => Opening::Collision,
            Self::Blast => Opening::Blast,
            Self::Sky => Opening::Sky,
            Self::Forest => Opening::Forest,
            Self::Coast => Opening::Coast,
            Self::Islands => Opening::Islands,
            Self::Village => Opening::Village,
            _ => Opening::View,
        };
        options(self.world(), opening)
    }

    /// The game the scene runs, linked into the program, with no view.
    #[cfg(test)]
    fn game(self) -> sandbox_game::Sandbox {
        create(&self.options())
    }

    fn spec(self) -> Screenshot {
        let (width, height) = match self {
            Self::Panel | Self::Saving | Self::Reload | Self::Rooms | Self::BiomeMap => PANEL_SIZE,
            Self::Narrow => NARROW_SIZE,
            _ => SCREENSHOT_SIZE,
        };
        // A constant out of range is a bug to see, not to replace quietly with
        // the default (the scene tests run this).
        let tick_rate = TickRate::new(SCREENSHOT_HZ).expect("SCREENSHOT_HZ is a valid tick rate");
        Screenshot {
            width,
            height,
            tick_rate,
            ticks: match self {
                Self::Rooms => ROOMS_TICKS,
                _ => SCENE_TICKS,
            },
            debug_panel: matches!(
                self,
                Self::Panel
                    | Self::Streaming
                    | Self::Narrow
                    | Self::Saving
                    | Self::Reload
                    | Self::Rooms
                    | Self::BiomeMap
            ),
            // Stated in every scene, so that a picture does not depend on the
            // build (`RenderSettings::chunk_borders` is on in debug only). The
            // terrain's thousand chunks would bury it in edges. `forest` has it
            // on, to show that no tree is cut at one.
            chunk_borders: self == Self::Forest
                || self.world() == WorldKind::Shapes
                    && !matches!(self, Self::Editing | Self::Collision),
            // What the window starts with, stated so that a change of the
            // default does not change the scenes. `xray` is the naive mesh,
            // whose faces between blocks the x-ray shows.
            chunk_drawing: match self {
                Self::XRay => ChunkDrawing::NaiveMesh,
                _ => ChunkDrawing::GreedyMesh,
            },
            // Off unless the scene is about the edges, stated like the two
            // above.
            wireframe: match self {
                Self::Wireframe => Wireframe::On,
                Self::XRay => Wireframe::XRay,
                _ => Wireframe::Off,
            },
            // Every scene culls, stated like the above: it does not change
            // the picture (a test of `terrain` compares the two).
            frustum_culling: FrustumCulling::On,
            jobs_per_tick: (self == Self::Streaming).then_some(STREAMING_JOBS_PER_TICK),
            collision_boxes: self == Self::Collision,
            save_status: (self == Self::Saving)
                .then(|| SaveStatus::Failed(SAVE_FAILURE.to_owned())),
            game_status: (self == Self::Reload)
                .then(|| GameStatus::Failed(rebuild::trimmed(BUILD_FAILURE))),
            values: Values::default(),
        }
    }
}

/// The window of `--benchmark`, in physical pixels, and the longest a frame may
/// take, a frame at 60 Hz: both from the M7 plan's "Done when".
const BENCHMARK_SIZE: (u32, u32) = (1920, 1080);
const BENCHMARK_BUDGET: Duration = Duration::from_micros(16_700);

/// What `--benchmark` flies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// The recorded flight.
    Recorded,
    /// The flight computed in code, down through the ground and up.
    Vertical,
    /// The recorded flight, with the game's large edits (`blasts`).
    Blasts,
}

impl Route {
    /// Its flight, and the name its report starts with, so that saved reports
    /// are told apart.
    fn flight(self) -> (&'static str, Flight) {
        match self {
            Self::Recorded => ("recorded", Flight::embedded()),
            Self::Vertical => ("vertical", Flight::vertical()),
            Self::Blasts => ("blasts", Flight::embedded()),
        }
    }

    /// What its game is made from, flying over `world`.
    fn options(self, world: WorldKind) -> Options {
        let options = options(world, Opening::View);
        match self {
            Self::Recorded | Self::Vertical => options,
            Self::Blasts => options.with("blasts", "on"),
        }
    }
}

/// What `--benchmark` runs: its flight once, at its own tick rate, after the
/// ticks the game holds its start, with `culling` (`Off` with `--no-culling`),
/// the chunks drawn as `drawing` (`CullingMesh` with `--mesher culling`) and
/// the debug panel shown if `panel` (`--panel`).
pub(crate) fn benchmark_of(
    flight: &Flight,
    culling: FrustumCulling,
    drawing: ChunkDrawing,
    panel: bool,
) -> Benchmark {
    Benchmark {
        title: "HIVE sandbox benchmark".to_owned(),
        tick_rate: flight.rate(),
        size: BENCHMARK_SIZE,
        skip_ticks: HOLD_TICKS,
        // A flight is at most 90 s of at most 240 ticks.
        ticks: flight.ticks() as u32,
        budget: BENCHMARK_BUDGET,
        frustum_culling: culling,
        chunk_drawing: drawing,
        workers: true,
        panel,
        values: Values::default(),
    }
}

/// The first line of a benchmark's report: which flight, the world if it was
/// not the terrain, that culling was off if it was, that the mesher was the
/// culling one if it was, that the panel was shown if it was and the values
/// set, if any, so that saved reports are told apart.
fn report_heading(
    flight: &str,
    world: WorldKind,
    culling: FrustumCulling,
    drawing: ChunkDrawing,
    panel: bool,
    values: &Values,
) -> String {
    let off = if culling == FrustumCulling::Off {
        ", culling off"
    } else {
        ""
    };
    let mesher = if drawing == ChunkDrawing::CullingMesh {
        ", mesher culling"
    } else {
        ""
    };
    let panel = if panel { ", panel on" } else { "" };
    // Never empty when given: `--set` refuses the empty text.
    let set = if *values == Values::default() {
        String::new()
    } else {
        format!(", set {values}")
    };
    // Nothing for the terrain, so that its reports read as they always have.
    let world = match world {
        WorldKind::Terrain => String::new(),
        other => format!(", world {}", other.name()),
    };
    format!("flight: {flight}{world}{off}{mesher}{panel}{set}")
}

/// `options` with the game's option `view`, if one was given.
fn viewed(options: Options, view: Option<&str>) -> Options {
    match view {
        Some(view) => options.with("view", view),
        None => options,
    }
}

/// The name of the picture of `scene`: `-hosted` for the game as a module, and
/// `-changed` with values or a view, so that it is never taken for the plain
/// scene.
fn screenshot_file(scene: Scene, hosted: bool, changed: bool) -> String {
    let hosted = if hosted { "-hosted" } else { "" };
    let changed = if changed { "-changed" } else { "" };
    format!("{}{hosted}{changed}.png", scene.name())
}

/// Takes `flag` and the text after it out of `args`, from wherever they stand,
/// and returns the text; `None` without the flag.
///
/// # Errors
///
/// A [`UsageError`] if no text follows the flag, one that starts with `--` being
/// the next option, or if the flag is given twice.
fn take_option(
    args: &mut Vec<String>,
    flag: &str,
    expects: &str,
) -> Result<Option<String>, UsageError> {
    let Some(at) = args.iter().position(|arg| arg == flag) else {
        return Ok(None);
    };
    if args.get(at + 1).is_none_or(|text| text.starts_with("--")) {
        return Err(UsageError(format!("{flag} expects {expects}")));
    }
    let text = args.remove(at + 1);
    args.remove(at);
    if args.iter().any(|arg| arg == flag) {
        return Err(UsageError(format!("{flag} is given twice")));
    }
    Ok(Some(text))
}

/// What the command line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Command {
    /// Open the window at this tick rate, on this world, with this save.
    Run(TickRate, WorldKind, Option<SaveName>),
    /// Render a scene to a file and exit; `hosted`, of the game as a module.
    Screenshot { scene: Scene, hosted: bool },
    /// Fly a flight over `world`, the terrain or the biomes, with this culling
    /// and drawing of chunks, the debug panel shown if `panel`, and print how
    /// long the frames took.
    Benchmark {
        route: Route,
        world: WorldKind,
        culling: FrustumCulling,
        drawing: ChunkDrawing,
        panel: bool,
    },
    /// Open the window on the terrain, with R recording to this file.
    Record(PathBuf),
}

/// Reads the command line: the command ([`parse_without_options`]), the values
/// of `--set <values>`, none without it, and the text of `--view <view>`. The
/// window, `--screenshot` and `--benchmark` take `--set`; the window and
/// `--screenshot`, but not of `editing`, take `--view`. Each goes in any place
/// and at most once.
fn parse_command(
    args: impl IntoIterator<Item = String>,
) -> Result<(Command, Values, Option<String>), UsageError> {
    let mut args: Vec<String> = args.into_iter().collect();
    // Before the rest, whose words then stand where they always did.
    let values = take_option(&mut args, "--set", "values, as `name=value,...`")?
        .map(|text| {
            text.parse::<Values>()
                .map_err(|error| UsageError(format!("--set: {error}")))
        })
        .transpose()?;
    let view = take_option(&mut args, "--view", "a view, as `x,y,z,yaw,pitch`")?;
    if let Some(view) = &view {
        view::check(view).map_err(|message| UsageError(format!("--view: {message}")))?;
    }
    let command = parse_without_options(args)?;
    if values.is_some() && matches!(command, Command::Record(_)) {
        return Err(UsageError("--record takes no `--set`".to_owned()));
    }
    if view.is_some() {
        let refused = match command {
            Command::Record(_) => Some("--record takes no `--view`"),
            Command::Benchmark { .. } => {
                Some("--benchmark takes no `--view`: its flight moves the camera")
            }
            Command::Screenshot {
                scene: Scene::Editing,
                ..
            } => Some("the scene `editing` takes no `--view`: its script moves the camera"),
            Command::Run(..) | Command::Screenshot { .. } => None,
        };
        if let Some(refused) = refused {
            return Err(UsageError(refused.to_owned()));
        }
    }
    Ok((command, values.unwrap_or_default(), view))
}

/// Reads what is left without `--set` and `--view`: `--tick-rate <hz>`, `--world <name>` and
/// `--save <name>` or `--no-save` for the window, or one of
/// `--screenshot <scene> [--hosted]`,
/// `--benchmark [vertical | blasts] [--world <name>] [--no-culling]
/// [--mesher culling] [--panel]` and `--record <file>` alone.
fn parse_without_options(mut args: Vec<String>) -> Result<Command, UsageError> {
    if !args.iter().any(|arg| arg == "--screenshot") {
        if args.iter().any(|arg| arg == "--benchmark") {
            // Out of the way, so that the other words keep their places.
            let world = take_option(&mut args, "--world", "a world: terrain or biomes")?
                .map_or(Ok(WorldKind::Terrain), |name| flown_world(&name))?;
            let words: Vec<&str> = args.iter().map(String::as_str).collect();
            return parse_benchmark(&words, world);
        }
        if args.iter().any(|arg| arg == "--record") {
            return match args.as_slice() {
                [flag, file] if flag == "--record" && !file.starts_with("--") => {
                    Ok(Command::Record(PathBuf::from(file)))
                }
                [flag] if flag == "--record" => {
                    Err(UsageError("--record expects a file".to_owned()))
                }
                _ => Err(UsageError(
                    "--record takes only a file and no other argument".to_owned(),
                )),
            };
        }
        return parse_window(args).map(|(rate, world, save)| Command::Run(rate, world, save));
    }
    let screenshot = |name: &str, hosted| {
        Scene::from_name(name)
            .map(|scene| Command::Screenshot { scene, hosted })
            .ok_or_else(|| {
                UsageError(format!(
                    "unknown scene {name:?}; the scenes are: {}",
                    Scene::names()
                ))
            })
    };
    match args.as_slice() {
        [flag, name] if flag == "--screenshot" => screenshot(name, false),
        [flag, name, hosted] if flag == "--screenshot" && hosted == "--hosted" => {
            screenshot(name, true)
        }
        [flag] if flag == "--screenshot" => Err(UsageError(format!(
            "--screenshot expects a scene: {}",
            Scene::names()
        ))),
        _ => Err(UsageError(
            "--screenshot takes only a scene, `--hosted` after it, `--set <values>`, \
             `--view <view>` and no other argument"
                .to_owned(),
        )),
    }
}

/// The world `--benchmark` flies over that `--world` names: one the engine
/// generates.
fn flown_world(name: &str) -> Result<WorldKind, UsageError> {
    WorldKind::from_name(name)
        .filter(|world| matches!(world, WorldKind::Terrain | WorldKind::Biomes))
        .ok_or_else(|| {
            UsageError(format!(
                "--benchmark flies only the worlds terrain and biomes, not {name:?}"
            ))
        })
}

/// Reads `--benchmark [vertical | blasts] [--no-culling] [--mesher culling]
/// [--panel]`, the words in that order, over `world`.
fn parse_benchmark(words: &[&str], world: WorldKind) -> Result<Command, UsageError> {
    /// Takes `option` off the front of `rest`, and says whether it was there.
    fn take<'a>(rest: &mut &'a [&'a str], option: &[&'a str]) -> bool {
        match rest.strip_prefix(option) {
            Some(after) => {
                *rest = after;
                true
            }
            None => false,
        }
    }

    let mut rest = words;
    let benchmark = take(&mut rest, &["--benchmark"]);
    let route = if take(&mut rest, &["vertical"]) {
        Route::Vertical
    } else if take(&mut rest, &["blasts"]) {
        Route::Blasts
    } else {
        Route::Recorded
    };
    let culling = if take(&mut rest, &["--no-culling"]) {
        FrustumCulling::Off
    } else {
        FrustumCulling::On
    };
    let drawing = if take(&mut rest, &["--mesher", "culling"]) {
        ChunkDrawing::CullingMesh
    } else {
        ChunkDrawing::GreedyMesh
    };
    let panel = take(&mut rest, &["--panel"]);
    if !benchmark || !rest.is_empty() {
        return Err(UsageError(
            "--benchmark takes only `vertical` or `blasts`, `--no-culling`, \
             `--mesher culling` and `--panel`, in that order, `--world <world>` and \
             `--set <values>` in any place and no other argument"
                .to_owned(),
        ));
    }
    Ok(Command::Benchmark {
        route,
        world,
        culling,
        drawing,
        panel,
    })
}

/// Renders `scene` with `values` set, from `view` if given, and writes it to
/// `<screenshot_dir()>/<screenshot_file()>`: `<scene>.png`, with `hosted`
/// `<scene>-hosted.png`, so that the two can be compared, and with values or a
/// view `-changed` after either, returning the path.
fn take_screenshot(
    scene: Scene,
    hosted: bool,
    values: Values,
    view: Option<&str>,
) -> Result<PathBuf, Box<dyn Error>> {
    let changed = values != Values::default() || view.is_some();
    let options = viewed(scene.options(), view);
    let spec = Screenshot {
        values,
        ..scene.spec()
    };
    let image = if hosted {
        let game = ModuleGame::new(&rebuild::module()?, options)?;
        hive::screenshot(game, &spec)?
    } else {
        hive::screenshot(create(&options), &spec)?
    };
    let png = image.to_png()?;
    let dir = screenshot_dir();
    fs::create_dir_all(&dir)?;
    let path = dir.join(screenshot_file(scene, hosted, changed));
    fs::write(&path, png)?;
    Ok(path)
}

/// The window of the sandbox at `tick_rate` on `world`, over `save` if there
/// is one.
pub(crate) fn window(tick_rate: TickRate, world: WorldKind, save: Option<SaveName>) -> Config {
    Config {
        title: "HIVE sandbox".to_owned(),
        tick_rate,
        save,
        start: format!("--world {}", world.name()),
        ..Config::default()
    }
}

/// Runs the window on the game `options` ask for, a module that is built again
/// as its sources change.
fn play(options: &Options, config: Config) -> Result<(), Box<dyn Error>> {
    let (module, updates) = rebuild::window()?;
    let game = ModuleGame::new(&module, options.clone())?;
    hive::run_module(game, updates, config)?;
    Ok(())
}

/// Writes `recording`, made at `rate`, to `path` and returns the number of
/// poses written, or `None` and no file when nothing was recorded.
///
/// # Errors
///
/// Those of writing the file.
fn write_recording(
    recording: &Recording,
    rate: TickRate,
    path: &Path,
) -> std::io::Result<Option<usize>> {
    let Some((poses, bytes)) = recording.file(rate) else {
        return Ok(None);
    };
    fs::write(path, bytes)?;
    Ok(Some(poses))
}

/// Runs the window with R recording, and writes what was recorded to `path`
/// once it has closed.
fn record(path: &Path) -> Result<(), Box<dyn Error>> {
    let recording = Recording::default();
    let game =
        create(&options(WorldKind::Terrain, Opening::View)).recording_into(recording.clone());
    // A recording is not play: it opens no save.
    let ran = hive::run(game, window(TickRate::DEFAULT, WorldKind::Terrain, None));
    // Written even if the window failed: the flight is the user's work.
    let message = match write_recording(&recording, TickRate::DEFAULT, path)? {
        Some(poses) => format!("{}: {poses} ticks recorded", path.display()),
        None => "nothing was recorded, so no file was written".to_owned(),
    };
    writeln!(std::io::stdout(), "{message}")?;
    Ok(ran?)
}

/// Does what the command line asks for.
///
/// # Errors
///
/// A wrong command line, and what running the command fails with.
pub(crate) fn run() -> Result<(), Box<dyn Error>> {
    let (command, values, view) = parse_command(std::env::args().skip(1))?;
    match command {
        Command::Run(tick_rate, world, save) => {
            let config = Config {
                values,
                ..window(tick_rate, world, save)
            };
            let options = viewed(options(world, Opening::Window), view.as_deref());
            play(&options, config)?;
        }
        Command::Benchmark {
            route,
            world,
            culling,
            drawing,
            panel,
        } => {
            let (name, flight) = route.flight();
            let benchmark = Benchmark {
                values,
                ..benchmark_of(&flight, culling, drawing, panel)
            };
            let game = create(&route.options(world)).benchmarking(flight);
            let report = hive::benchmark(game, &benchmark)?;
            let heading = report_heading(name, world, culling, drawing, panel, &benchmark.values);
            writeln!(std::io::stdout(), "{heading}\n{report}")?;
        }
        Command::Record(path) => record(&path)?,
        Command::Screenshot { scene, hosted } => {
            let path = take_screenshot(scene, hosted, values, view.as_deref())?;
            // The result of the command, on stdout for whoever runs it (an
            // agent opens this file); `println!` is linted against.
            writeln!(std::io::stdout(), "{}", path.display())?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use hive::math::Vec3;
    use hive::{Button, Camera, Frame, PresentInput, Runner};

    use super::*;

    #[test]
    fn tick_rate_argument() {
        assert_eq!(parse_window(args(&[])).unwrap().0, TickRate::DEFAULT);
        assert_eq!(parse_window(args(&["--tick-rate", "2"])).unwrap().0.hz(), 2);
        for bad in [
            &["--tick-rate"][..],
            &["--tick-rate", "0"],
            &["--tick-rate", "241"],
            &["--tick-rate", "x"],
        ] {
            let message = parse_window(args(bad)).unwrap_err().to_string();
            assert_eq!(message, "--tick-rate expects 1 to 240");
        }
        assert!(parse_window(args(&["--bogus"])).is_err());
    }

    #[test]
    fn world_argument_alone_and_with_a_tick_rate() {
        let two = TickRate::new(2).unwrap();
        for (line, rate, world) in [
            (&[][..], TickRate::DEFAULT, WorldKind::Terrain),
            (&["--world", "shapes"], TickRate::DEFAULT, WorldKind::Shapes),
            (&["--world", "rooms"], TickRate::DEFAULT, WorldKind::Rooms),
            (&["--world", "biomes"], TickRate::DEFAULT, WorldKind::Biomes),
            (
                &["--world", "terrain"],
                TickRate::DEFAULT,
                WorldKind::Terrain,
            ),
            (
                &["--world", "shapes", "--tick-rate", "2"],
                two,
                WorldKind::Shapes,
            ),
            (
                &["--tick-rate", "2", "--world", "shapes"],
                two,
                WorldKind::Shapes,
            ),
        ] {
            let (got_rate, got_world, _) = parse_window(args(line)).unwrap();
            assert_eq!((got_rate, got_world), (rate, world), "{line:?}");
        }
        for (line, want) in [
            (&["--world", "nope"][..], "unknown world \"nope\""),
            (&["--world", "Shapes"], "unknown world"),
            (&["--world"], "expects a world"),
        ] {
            let message = parse_window(args(line)).unwrap_err().to_string();
            assert!(
                message.contains(want) && message.contains("terrain") && message.contains("shapes"),
                "{message}"
            );
        }
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    fn save(name: &str) -> SaveName {
        SaveName::new("sandbox", name).unwrap()
    }

    /// `--save` names a save of the world chosen, wherever it stands, and
    /// `--no-save` takes it away; without them each world has its own.
    #[test]
    fn the_save_arguments() {
        for (line, want) in [
            (&[][..], Some("terrain")),
            (&["--world", "shapes"], Some("shapes")),
            (&["--world", "rooms"], Some("rooms")),
            (&["--world", "biomes"], Some("biomes")),
            (&["--save", "castle"], Some("terrain-castle")),
            (
                &["--save", "castle", "--world", "shapes"],
                Some("shapes-castle"),
            ),
            (
                &["--world", "shapes", "--save", "castle", "--tick-rate", "2"],
                Some("shapes-castle"),
            ),
            (&["--no-save"], None),
            (&["--no-save", "--world", "shapes"], None),
        ] {
            let (.., got) = parse_window(args(line)).unwrap();
            assert_eq!(got, want.map(save), "{line:?}");
        }
        for (line, want) in [
            (&["--save"][..], "expects a name"),
            (&["--save", "--no-save"], "expects a name"),
            (&["--save", "Castle"], "cannot name a save"),
            (&["--save", ""], "cannot name a save"),
            (&["--save", "a", "--no-save"], "cannot go together"),
            (&["--no-save", "--save", "a"], "cannot go together"),
        ] {
            let message = parse_command(args(line)).unwrap_err().to_string();
            assert!(message.contains(want), "{line:?}: {message}");
        }
    }

    /// The other commands take no `--save`, and what they run has no save:
    /// the recording's window is given none, the screenshots and the benchmark
    /// have no place for one.
    #[test]
    fn only_the_window_has_a_save() {
        for line in [
            &["--screenshot", "chunk", "--save", "a"][..],
            &["--screenshot", "chunk", "--no-save"],
            &["--benchmark", "--save", "a"],
            &["--benchmark", "--no-save"],
            &["--record", "a.flight", "--save", "a"],
            &["--record", "a.flight", "--no-save"],
        ] {
            assert!(parse_command(args(line)).is_err(), "{line:?}");
        }
        let opened = |save| window(TickRate::DEFAULT, WorldKind::Terrain, save);
        assert_eq!(opened(None).save, None);
        assert_eq!(opened(Some(save("terrain"))).save, Some(save("terrain")));
        // What the copied text says was opened.
        assert_eq!(opened(None).start, "--world terrain");
        let rooms = window(TickRate::DEFAULT, WorldKind::Rooms, None);
        assert_eq!(rooms.start, "--world rooms");
    }

    fn shot(scene: Scene) -> Command {
        Command::Screenshot {
            scene,
            hosted: false,
        }
    }

    #[test]
    fn hosted_goes_after_the_scene_of_a_screenshot() {
        assert_eq!(
            parse_command(args(&["--screenshot", "editing", "--hosted"]))
                .unwrap()
                .0,
            Command::Screenshot {
                scene: Scene::Editing,
                hosted: true
            }
        );
        for line in [
            &["--hosted"][..],
            &["--hosted", "--screenshot", "chunk"],
            &["--screenshot", "--hosted"],
            &["--screenshot", "chunk", "--hosted", "--hosted"],
        ] {
            assert!(parse_command(args(line)).is_err(), "{line:?}");
        }
    }

    #[test]
    fn command_line_picks_the_window_or_a_scene() {
        assert_eq!(
            parse_command(args(&[])).unwrap().0,
            Command::Run(TickRate::DEFAULT, WorldKind::Terrain, Some(save("terrain")))
        );
        assert_eq!(
            parse_command(args(&["--tick-rate", "2"])).unwrap().0,
            Command::Run(
                TickRate::new(2).unwrap(),
                WorldKind::Terrain,
                Some(save("terrain"))
            )
        );
        assert_eq!(
            parse_command(args(&["--screenshot", "chunk"])).unwrap().0,
            shot(Scene::Chunk)
        );
        assert_eq!(
            parse_command(args(&["--screenshot", "panel"])).unwrap().0,
            shot(Scene::Panel)
        );
        assert_eq!(
            parse_command(args(&["--screenshot", "wireframe"]))
                .unwrap()
                .0,
            shot(Scene::Wireframe)
        );
        assert_eq!(
            parse_command(args(&["--screenshot", "xray"])).unwrap().0,
            shot(Scene::XRay)
        );
        assert_eq!(
            parse_command(args(&["--screenshot", "terrain"])).unwrap().0,
            shot(Scene::Terrain)
        );
        assert_eq!(
            parse_command(args(&["--screenshot", "streaming"]))
                .unwrap()
                .0,
            shot(Scene::Streaming)
        );
        assert_eq!(
            parse_command(args(&["--screenshot", "mountains"]))
                .unwrap()
                .0,
            shot(Scene::Mountains)
        );
    }

    #[test]
    fn every_scene_culls() {
        for scene in Scene::ALL {
            assert_eq!(
                scene.spec().frustum_culling,
                FrustumCulling::On,
                "{}",
                scene.name()
            );
        }
    }

    /// Culling leaves out only what would not be seen. That the choice reaches
    /// the renderer, and that some chunks are then left out, `hive`'s and
    /// `hive-render`'s tests show.
    #[test]
    fn the_terrain_scene_is_the_same_with_and_without_culling() {
        let on = shoot(Scene::Terrain);
        let off = {
            let _turn = ONE_AT_A_TIME
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let spec = Screenshot {
                frustum_culling: FrustumCulling::Off,
                ..Scene::Terrain.spec()
            };
            hive::screenshot(Scene::Terrain.game(), &spec).unwrap()
        };
        assert!(on == off, "culling changed the picture of the terrain");
    }

    /// Every scene states its world, drawing, wireframe and borders, so none
    /// depends on a default: `xray` is the naive mesh with `x-ray` and the
    /// others the greedy one, `wireframe` has `on` and the rest `off`; only
    /// `terrain`, `streaming`, `mountains`, `blast` and `sky` show the terrain,
    /// and only `biomes`, `biome-map`, `forest`, `coast`, `islands` and `village`
    /// the biomes; the shapes have borders but in `editing` and `collision`, and
    /// so does `forest`; only `streaming` is partly loaded.
    #[test]
    fn the_scenes_carry_their_drawing_and_wireframe() {
        use WorldKind::{Biomes, Rooms, Shapes, Terrain};
        for scene in Scene::ALL {
            let world = match scene {
                Scene::Terrain
                | Scene::Streaming
                | Scene::Mountains
                | Scene::Blast
                | Scene::Sky => Terrain,
                Scene::Rooms => Rooms,
                Scene::Biomes
                | Scene::BiomeMap
                | Scene::Forest
                | Scene::Coast
                | Scene::Islands
                | Scene::Village => Biomes,
                _ => Shapes,
            };
            let (drawing, wireframe) = match scene {
                Scene::Wireframe => (ChunkDrawing::GreedyMesh, Wireframe::On),
                Scene::XRay => (ChunkDrawing::NaiveMesh, Wireframe::XRay),
                _ => (ChunkDrawing::GreedyMesh, Wireframe::Off),
            };
            assert_eq!(scene.world(), world, "{}", scene.name());
            let spec = scene.spec();
            assert_eq!(spec.chunk_drawing, drawing, "{}", scene.name());
            assert_eq!(spec.wireframe, wireframe, "{}", scene.name());
            assert_eq!(
                spec.chunk_borders,
                matches!(scene, Scene::Forest)
                    || world == Shapes && !matches!(scene, Scene::Editing | Scene::Collision),
                "{}",
                scene.name()
            );
            assert_eq!(
                spec.jobs_per_tick.is_some(),
                scene == Scene::Streaming,
                "{}",
                scene.name()
            );
        }
    }

    #[test]
    fn the_panel_scene_is_the_chunk_scene_with_the_panel_in_a_taller_picture() {
        let (chunk, panel) = (Scene::Chunk.spec(), Scene::Panel.spec());
        assert_eq!((panel.width, panel.height), (1280, 1360));
        assert_eq!(
            panel,
            Screenshot {
                height: 1360,
                debug_panel: true,
                ..chunk
            }
        );
    }

    /// Merging faces changes what is meshed and not what is seen: the pictures
    /// differ only where the widened seams of the two meshes fall apart.
    #[test]
    fn the_terrain_scene_is_the_same_with_both_meshers() {
        let greedy = shoot(Scene::Terrain);
        let culling = {
            let _turn = ONE_AT_A_TIME
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let spec = Screenshot {
                chunk_drawing: ChunkDrawing::CullingMesh,
                ..Scene::Terrain.spec()
            };
            hive::screenshot(Scene::Terrain.game(), &spec).unwrap()
        };
        assert_eq!(
            (greedy.width, greedy.height),
            (culling.width, culling.height)
        );
        // The tolerance of `hive`'s comparisons of drawing modes: at most 0.5%
        // of the pixels more than 2 levels off in a channel. Measured here
        // (RTX 3060, Vulkan): 511 of 921 600, 0.06%.
        let differing = greedy
            .rgba
            .chunks_exact(4)
            .zip(culling.rgba.chunks_exact(4))
            .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 2))
            .count();
        let allowed = greedy.rgba.len() / 4 / 200;
        assert!(differing <= allowed, "{differing} pixels differ");
    }

    #[test]
    fn the_narrow_scene_is_the_panel_scene_in_a_narrower_picture() {
        let (panel, narrow) = (Scene::Panel.spec(), Scene::Narrow.spec());
        assert_eq!((narrow.width, narrow.height), (800, 960));
        assert_eq!(
            narrow,
            Screenshot {
                width: 800,
                height: 960,
                ..panel
            }
        );
    }

    #[test]
    fn the_saving_scene_is_the_panel_scene_with_a_failed_save() {
        let (panel, saving) = (Scene::Panel.spec(), Scene::Saving.spec());
        assert_eq!(panel.save_status, None);
        assert_eq!(
            saving,
            Screenshot {
                save_status: Some(SaveStatus::Failed(SAVE_FAILURE.to_owned())),
                ..panel
            }
        );
    }

    #[test]
    fn the_rooms_scene_is_the_panel_scene_of_the_rooms_after_a_second() {
        let (panel, rooms) = (Scene::Panel.spec(), Scene::Rooms.spec());
        assert_eq!(Scene::Rooms.world(), WorldKind::Rooms);
        assert_eq!(
            rooms,
            Screenshot {
                ticks: 30,
                chunk_borders: false,
                ..panel
            }
        );
    }

    #[test]
    fn the_blast_scene_is_the_terrain_scene_of_a_blasting_game() {
        assert_eq!(Scene::Blast.spec(), Scene::Terrain.spec());
        assert_eq!(
            Scene::Blast.options(),
            options(WorldKind::Terrain, Opening::Blast)
        );
    }

    #[test]
    fn the_sky_scene_is_the_terrain_scene_of_a_game_under_its_sky() {
        assert_eq!(Scene::Sky.spec(), Scene::Terrain.spec());
        assert_eq!(
            Scene::Sky.options(),
            options(WorldKind::Terrain, Opening::Sky)
        );
    }

    /// The scene `biomes` is `terrain`'s picture of the other world: a border
    /// between biomes from the start view.
    #[test]
    fn the_biomes_scene_is_the_terrain_scene_of_the_biomes() {
        assert_eq!(Scene::Biomes.spec(), Scene::Terrain.spec());
        assert_eq!(
            Scene::Biomes.options(),
            options(WorldKind::Biomes, Opening::View)
        );
    }

    #[test]
    fn the_forest_scene_is_the_biomes_scene_among_the_trees_with_borders() {
        assert_eq!(
            Scene::Forest.spec(),
            Screenshot {
                chunk_borders: true,
                ..Scene::Biomes.spec()
            }
        );
        assert_eq!(
            Scene::Forest.options(),
            options(WorldKind::Biomes, Opening::Forest)
        );
    }

    #[test]
    fn the_coast_scene_is_the_biomes_scene_over_a_beach() {
        assert_eq!(Scene::Coast.spec(), Scene::Biomes.spec());
        assert_eq!(
            Scene::Coast.options(),
            options(WorldKind::Biomes, Opening::Coast)
        );
    }

    #[test]
    fn the_islands_scene_is_the_biomes_scene_among_the_islands() {
        assert_eq!(Scene::Islands.spec(), Scene::Biomes.spec());
        assert_eq!(
            Scene::Islands.options(),
            options(WorldKind::Biomes, Opening::Islands)
        );
    }

    #[test]
    fn the_village_scene_is_the_biomes_scene_over_a_village() {
        assert_eq!(Scene::Village.spec(), Scene::Biomes.spec());
        assert_eq!(
            Scene::Village.options(),
            options(WorldKind::Biomes, Opening::Village)
        );
    }

    #[test]
    fn the_reload_scene_is_the_panel_scene_with_a_failed_build() {
        let (panel, reload) = (Scene::Panel.spec(), Scene::Reload.spec());
        assert_eq!(panel.game_status, None);
        let Some(GameStatus::Failed(why)) = reload.game_status.clone() else {
            panic!("{:?}", reload.game_status);
        };
        assert!(why.starts_with("error[E0308]"), "{why}");
        assert_eq!(
            reload,
            Screenshot {
                game_status: Some(GameStatus::Failed(why)),
                ..panel
            }
        );
    }

    #[test]
    fn an_unknown_or_missing_scene_names_the_scenes() {
        let message = |a: &[&str]| parse_command(args(a)).unwrap_err().to_string();
        let unknown = message(&["--screenshot", "nope"]);
        assert!(
            [
                "\"nope\"",
                "chunk",
                "panel",
                "wireframe",
                "xray",
                "terrain",
                "mountains"
            ]
            .iter()
            .all(|name| unknown.contains(name)),
            "{unknown}"
        );
        let missing = message(&["--screenshot"]);
        assert!(
            missing.contains("expects a scene") && missing.contains("chunk"),
            "{missing}"
        );
    }

    #[test]
    fn a_screenshot_takes_no_other_argument() {
        for mixed in [
            &["--screenshot", "chunk", "--tick-rate", "2"][..],
            &["--tick-rate", "2", "--screenshot", "chunk"],
            &["--screenshot", "chunk", "extra"],
            &["--screenshot", "--tick-rate", "2"],
        ] {
            let message = parse_command(args(mixed)).unwrap_err().to_string();
            assert!(message.contains("no other argument"), "{message}");
        }
        // Without `--screenshot`, an unknown argument is still refused.
        assert!(parse_command(args(&["chunk"])).is_err());
    }

    #[test]
    fn the_benchmark_arguments() {
        use ChunkDrawing::{CullingMesh, GreedyMesh};
        use FrustumCulling::{Off, On};
        for (line, route, culling, drawing) in [
            (&["--benchmark"][..], Route::Recorded, On, GreedyMesh),
            (
                &["--benchmark", "vertical"],
                Route::Vertical,
                On,
                GreedyMesh,
            ),
            (&["--benchmark", "blasts"], Route::Blasts, On, GreedyMesh),
            (
                &[
                    "--benchmark",
                    "blasts",
                    "--no-culling",
                    "--mesher",
                    "culling",
                ],
                Route::Blasts,
                Off,
                CullingMesh,
            ),
            (
                &["--benchmark", "--no-culling"],
                Route::Recorded,
                Off,
                GreedyMesh,
            ),
            (
                &["--benchmark", "vertical", "--no-culling"],
                Route::Vertical,
                Off,
                GreedyMesh,
            ),
            (
                &["--benchmark", "--mesher", "culling"],
                Route::Recorded,
                On,
                CullingMesh,
            ),
            (
                &["--benchmark", "vertical", "--mesher", "culling"],
                Route::Vertical,
                On,
                CullingMesh,
            ),
            (
                &["--benchmark", "--no-culling", "--mesher", "culling"],
                Route::Recorded,
                Off,
                CullingMesh,
            ),
            (
                &[
                    "--benchmark",
                    "vertical",
                    "--no-culling",
                    "--mesher",
                    "culling",
                ],
                Route::Vertical,
                Off,
                CullingMesh,
            ),
        ] {
            assert_eq!(
                parse_command(args(line)).unwrap().0,
                Command::Benchmark {
                    route,
                    world: WorldKind::Terrain,
                    culling,
                    drawing,
                    panel: false
                },
                "{line:?}"
            );
            // `--panel` goes last and changes nothing else.
            let with_panel: Vec<&str> = line.iter().copied().chain(["--panel"]).collect();
            assert_eq!(
                parse_command(args(&with_panel)).unwrap().0,
                Command::Benchmark {
                    route,
                    world: WorldKind::Terrain,
                    culling,
                    drawing,
                    panel: true
                },
                "{with_panel:?}"
            );
        }
    }

    #[test]
    fn what_the_benchmark_arguments_refuse() {
        for (line, want) in [
            (&["--record", "--benchmark"][..], "--benchmark takes only"),
            (&["--benchmark", "--tick-rate", "30"], "no other argument"),
            (&["--benchmark", "--world"], "--world expects a world"),
            (
                &["--benchmark", "--world", "shapes"],
                "only the worlds terrain and biomes",
            ),
            (
                &["--benchmark", "--world", "rooms"],
                "only the worlds terrain and biomes",
            ),
            (
                &["--benchmark", "--world", "moon"],
                "only the worlds terrain and biomes",
            ),
            (
                &["--world", "biomes", "--benchmark", "--world", "biomes"],
                "--world is given twice",
            ),
            (&["--benchmark", "--record", "a"], "no other argument"),
            (&["--benchmark", "--benchmark"], "no other argument"),
            (&["--benchmark", "sideways"], "no other argument"),
            (&["--benchmark", "vertical", "blasts"], "no other argument"),
            (&["--benchmark", "blasts", "vertical"], "no other argument"),
            (
                &["--benchmark", "vertical", "vertical"],
                "no other argument",
            ),
            (&["vertical", "--benchmark"], "no other argument"),
            (
                &["--benchmark", "--no-culling", "vertical"],
                "no other argument",
            ),
            (&["--no-culling", "--benchmark"], "no other argument"),
            (
                &["--benchmark", "--no-culling", "--no-culling"],
                "no other argument",
            ),
            (&["--benchmark", "--mesher"], "no other argument"),
            (&["--benchmark", "--mesher", "greedy"], "no other argument"),
            (&["--benchmark", "--mesher", "naive"], "no other argument"),
            (&["--benchmark", "culling"], "no other argument"),
            (
                &["--benchmark", "--mesher", "culling", "--no-culling"],
                "no other argument",
            ),
            (
                &["--benchmark", "--mesher", "culling", "vertical"],
                "no other argument",
            ),
            (&["--mesher", "culling", "--benchmark"], "no other argument"),
            (&["--mesher", "culling"], "unknown argument"),
            (&["--panel"], "unknown argument"),
            (&["--panel", "--benchmark"], "no other argument"),
            (&["--benchmark", "--panel", "vertical"], "no other argument"),
            (
                &["--benchmark", "--panel", "--no-culling"],
                "no other argument",
            ),
            (&["--benchmark", "--panel", "--panel"], "no other argument"),
            (&["--screenshot", "chunk", "--panel"], "no other argument"),
            (
                &["--screenshot", "chunk", "--mesher", "culling"],
                "no other argument",
            ),
            (&["--no-culling"], "unknown argument"),
            (
                &["--screenshot", "chunk", "--no-culling"],
                "no other argument",
            ),
            (
                &["--benchmark", "--screenshot", "chunk"],
                "no other argument",
            ),
        ] {
            let message = parse_command(args(line)).unwrap_err().to_string();
            assert!(message.contains(want), "{line:?}: {message}");
        }
    }

    /// `--world` goes in any place of a benchmark's line, each flight flies
    /// over the biomes, and the report names them.
    #[test]
    fn the_benchmark_takes_the_world_of_the_terrain_or_the_biomes() {
        for (flight, route) in [
            (&[][..], Route::Recorded),
            (&["vertical"], Route::Vertical),
            (&["blasts"], Route::Blasts),
        ] {
            for (name, world) in [
                ("terrain", WorldKind::Terrain),
                ("biomes", WorldKind::Biomes),
            ] {
                let line: Vec<&str> = [&["--benchmark"][..], flight].concat();
                for place in 0..=line.len() {
                    let mut with = line.clone();
                    with.splice(place..place, ["--world", name]);
                    assert_eq!(
                        parse_command(args(&with)).unwrap().0,
                        Command::Benchmark {
                            route,
                            world,
                            culling: FrustumCulling::On,
                            drawing: ChunkDrawing::GreedyMesh,
                            panel: false
                        },
                        "{with:?}"
                    );
                }
            }
        }
        let none = Values::default();
        assert_eq!(
            report_heading(
                "vertical",
                WorldKind::Biomes,
                FrustumCulling::Off,
                ChunkDrawing::GreedyMesh,
                true,
                &none
            ),
            "flight: vertical, world biomes, culling off, panel on"
        );
    }

    #[test]
    fn the_record_arguments() {
        assert_eq!(
            parse_command(args(&["--record", "a.flight"])).unwrap().0,
            Command::Record(PathBuf::from("a.flight"))
        );
        for (line, want) in [
            (&["--record"][..], "expects a file"),
            (&["--record", "--tick-rate"], "no other argument"),
            (&["--record", "a", "--tick-rate", "30"], "no other argument"),
            (
                &["--record", "a", "--world", "terrain"],
                "no other argument",
            ),
            (&["--world", "shapes", "--record", "a"], "no other argument"),
            (&["--record", "a", "--no-culling"], "no other argument"),
            (
                &["--record", "a", "--mesher", "culling"],
                "no other argument",
            ),
            (
                &["--record", "a", "--screenshot", "chunk"],
                "no other argument",
            ),
        ] {
            let message = parse_command(args(line)).unwrap_err().to_string();
            assert!(message.contains(want), "{line:?}: {message}");
        }
    }

    #[test]
    fn each_benchmark_flies_its_whole_flight_once_in_1080p() {
        for (route, name) in [
            (Route::Recorded, "recorded"),
            (Route::Vertical, "vertical"),
            (Route::Blasts, "blasts"),
        ] {
            let (named, flight) = route.flight();
            assert_eq!(named, name);
            let greedy = ChunkDrawing::GreedyMesh;
            let benchmark = benchmark_of(&flight, FrustumCulling::On, greedy, false);
            assert_eq!(benchmark.frustum_culling, FrustumCulling::On);
            assert_eq!(benchmark.chunk_drawing, greedy);
            assert_eq!(
                benchmark_of(&flight, FrustumCulling::Off, greedy, false),
                Benchmark {
                    frustum_culling: FrustumCulling::Off,
                    ..benchmark.clone()
                }
            );
            assert_eq!(
                benchmark_of(
                    &flight,
                    FrustumCulling::On,
                    ChunkDrawing::CullingMesh,
                    false
                ),
                Benchmark {
                    chunk_drawing: ChunkDrawing::CullingMesh,
                    ..benchmark.clone()
                }
            );
            assert_eq!(
                benchmark_of(&flight, FrustumCulling::On, greedy, true),
                Benchmark {
                    panel: true,
                    ..benchmark.clone()
                }
            );
            assert_eq!(benchmark.size, (1920, 1080));
            assert_eq!(benchmark.tick_rate, flight.rate());
            assert_eq!(benchmark.skip_ticks, 150);
            assert_eq!(benchmark.ticks as usize, flight.ticks());
            assert_eq!(benchmark.budget, Duration::from_micros(16_700));
        }
    }

    /// `blasts` is the recorded flight with the game's option, and the others
    /// make the game they made.
    #[test]
    fn only_blasts_adds_an_option_to_the_benchmarks_game() {
        let plain = options(WorldKind::Terrain, Opening::View);
        let terrain = WorldKind::Terrain;
        assert_eq!(Route::Recorded.options(terrain), plain);
        assert_eq!(Route::Vertical.options(terrain), plain);
        assert_eq!(Route::Blasts.options(terrain), plain.with("blasts", "on"));
        assert_eq!(
            Route::Blasts.options(WorldKind::Biomes),
            options(WorldKind::Biomes, Opening::View).with("blasts", "on")
        );
        assert_eq!(Route::Blasts.flight().1, Route::Recorded.flight().1);
    }

    #[test]
    fn a_report_says_when_culling_was_off_and_the_mesher_culling() {
        use ChunkDrawing::{CullingMesh, GreedyMesh};
        for (flight, culling, drawing, panel, heading) in [
            (
                "recorded",
                FrustumCulling::On,
                GreedyMesh,
                false,
                "flight: recorded",
            ),
            (
                "vertical",
                FrustumCulling::Off,
                GreedyMesh,
                false,
                "flight: vertical, culling off",
            ),
            (
                "recorded",
                FrustumCulling::On,
                CullingMesh,
                false,
                "flight: recorded, mesher culling",
            ),
            (
                "vertical",
                FrustumCulling::Off,
                CullingMesh,
                false,
                "flight: vertical, culling off, mesher culling",
            ),
            (
                "recorded",
                FrustumCulling::On,
                GreedyMesh,
                true,
                "flight: recorded, panel on",
            ),
            (
                "vertical",
                FrustumCulling::Off,
                CullingMesh,
                true,
                "flight: vertical, culling off, mesher culling, panel on",
            ),
        ] {
            let none = Values::default();
            assert_eq!(
                report_heading(flight, WorldKind::Terrain, culling, drawing, panel, &none),
                heading
            );
        }
    }

    fn values(text: &str) -> Values {
        text.parse().unwrap()
    }

    /// `--set` is taken out of any place of the window's, a screenshot's and a
    /// benchmark's line, and the rest reads as it does without it.
    #[test]
    fn set_goes_in_any_place_of_each_command_that_takes_it() {
        let given = "render.vsync=off,sandbox:gravity=20,audio.volume=25%";
        for line in [
            &["--world", "shapes", "--save", "a", "--tick-rate", "2"][..],
            &["--world", "shapes", "--no-save"],
            &[],
            &["--screenshot", "terrain"],
            &["--screenshot", "terrain", "--hosted"],
            &["--benchmark"],
            &["--benchmark", "vertical", "--mesher", "culling", "--panel"],
        ] {
            let without = parse_command(args(line)).unwrap();
            assert_eq!(without.1, Values::default(), "{line:?}");
            for place in 0..=line.len() {
                let mut with = line.to_vec();
                with.splice(place..place, ["--set", given]);
                let got = parse_command(args(&with)).unwrap();
                assert_eq!(got, (without.0.clone(), values(given), None), "{with:?}");
            }
        }
    }

    #[test]
    fn what_set_refuses() {
        for (line, want) in [
            (&["--set"][..], "--set expects values"),
            (&["--set", "--no-save"], "--set expects values"),
            (&["--screenshot", "chunk", "--set"], "--set expects values"),
            (
                &["--set", "a=1", "--benchmark", "--set", "b=2"],
                "--set is given twice",
            ),
            (&["--set", "a=1", "--set"], "--set is given twice"),
            (&["--set", ""], "--set: expected `name=value`"),
            (&["--set", "a"], "--set: expected `name=value`, got \"a\""),
            (&["--set", "a=1,a=2"], "--set: \"a\" is given twice"),
            (
                &["--record", "a.flight", "--set", "a=1"],
                "--record takes no `--set`",
            ),
            (
                &["--set", "a=1", "--record", "a.flight"],
                "--record takes no `--set`",
            ),
        ] {
            let message = parse_command(args(line)).unwrap_err().to_string();
            assert!(message.contains(want), "{line:?}: {message}");
        }
    }

    /// `--view` is taken out of any place of the window's and a screenshot's
    /// line, beside `--set` or not, and its text goes to the game's option.
    #[test]
    fn view_goes_in_any_place_of_each_command_that_takes_it() {
        let view = "12.5,40,-3,1.57,-0.3";
        for line in [
            &["--world", "shapes", "--save", "a", "--tick-rate", "2"][..],
            &[],
            &["--screenshot", "terrain"],
            &["--screenshot", "collision", "--hosted"],
        ] {
            let without = parse_command(args(line)).unwrap();
            assert_eq!(without.2, None, "{line:?}");
            for place in 0..=line.len() {
                let mut with = line.to_vec();
                with.splice(place..place, ["--view", view]);
                let got = parse_command(args(&with)).unwrap();
                let want = (without.0.clone(), Values::default(), Some(view.to_owned()));
                assert_eq!(got, want, "{with:?}");
                with.extend(["--set", "a=1"]);
                let got = parse_command(args(&with)).unwrap();
                let want = (without.0.clone(), values("a=1"), Some(view.to_owned()));
                assert_eq!(got, want, "{with:?}");
            }
        }
        // A negative first number is no flag.
        let got = parse_command(args(&["--view", "-1,2,3,0,0"])).unwrap();
        assert_eq!(got.2.as_deref(), Some("-1,2,3,0,0"));
        assert_eq!(
            viewed(Scene::Terrain.options(), Some(view)),
            Scene::Terrain.options().with("view", view)
        );
        assert_eq!(
            viewed(Scene::Terrain.options(), None),
            Scene::Terrain.options()
        );
    }

    #[test]
    fn what_view_refuses() {
        let view = "0,0,0,0,0";
        for (line, want) in [
            (&["--view"][..], "--view expects a view"),
            (&["--view", "--no-save"], "--view expects a view"),
            (&["--view", view, "--view", view], "--view is given twice"),
            (&["--view", ""], "--view: \"\" is no view"),
            (&["--view", "1,2,3"], "--view: \"1,2,3\" is no view"),
            (
                &["--screenshot", "chunk", "--view", "0,0,0,0,2"],
                "--view: \"0,0,0,0,2\" is no view",
            ),
            (
                &["--screenshot", "editing", "--view", view],
                "the scene `editing` takes no `--view`",
            ),
            (
                &["--view", view, "--screenshot", "editing", "--hosted"],
                "the scene `editing` takes no `--view`",
            ),
            (&["--benchmark", "--view", view], "--benchmark takes no"),
            (
                &["--view", view, "--benchmark", "vertical"],
                "--benchmark takes no",
            ),
            (
                &["--record", "a.flight", "--view", view],
                "--record takes no `--view`",
            ),
        ] {
            let message = parse_command(args(line)).unwrap_err().to_string();
            assert!(message.contains(want), "{line:?}: {message}");
        }
    }

    #[test]
    fn a_changed_screenshot_has_a_file_of_its_own() {
        for (hosted, changed, file) in [
            (false, false, "terrain.png"),
            (true, false, "terrain-hosted.png"),
            (false, true, "terrain-changed.png"),
            (true, true, "terrain-hosted-changed.png"),
        ] {
            assert_eq!(screenshot_file(Scene::Terrain, hosted, changed), file);
        }
    }

    #[test]
    fn a_report_says_the_values_set() {
        let set = values("render.textures=off,audio.volume=25%");
        assert_eq!(
            report_heading(
                "recorded",
                WorldKind::Terrain,
                FrustumCulling::On,
                ChunkDrawing::GreedyMesh,
                true,
                &set
            ),
            "flight: recorded, panel on, set render.textures=off,audio.volume=25%"
        );
    }

    /// The save's name goes with its world.
    #[test]
    fn a_save_is_named_after_its_world() {
        for (world, name, want) in [
            (WorldKind::Terrain, None, "terrain"),
            (WorldKind::Shapes, None, "shapes"),
            (WorldKind::Terrain, Some("castle"), "terrain-castle"),
            (WorldKind::Shapes, Some("castle"), "shapes-castle"),
        ] {
            let save = save_name(world, name).unwrap();
            assert_eq!((save.game(), save.name()), ("sandbox", want));
        }
        let long = "a".repeat(57);
        for bad in ["", "My Save", "a/b", "con", &long] {
            assert!(save_name(WorldKind::Terrain, Some(bad)).is_err(), "{bad}");
        }
        assert!(save_name(WorldKind::Terrain, Some(&long[1..])).is_ok());
    }

    /// `--record` writes a file only of what was recorded.
    #[test]
    fn a_recording_is_written_and_an_empty_one_is_not() {
        let path = std::env::temp_dir().join(format!("hive-{}.flight", std::process::id()));
        let recording = Recording::default();
        let rate = TickRate::DEFAULT;
        assert_eq!(write_recording(&recording, rate, &path).unwrap(), None);
        assert!(!path.exists());
        let game =
            create(&options(WorldKind::Shapes, Opening::View)).recording_into(recording.clone());
        let mut r = Runner::new(game, rate).unwrap();
        // R starts the recording; its tick and the next are recorded.
        r.input_button(Button::R, true, false);
        r.input_button(Button::R, false, false);
        r.step();
        r.step();
        let written = write_recording(&recording, rate, &path);
        let bytes = fs::read(&path);
        fs::remove_file(&path).unwrap();
        assert_eq!(written.unwrap(), Some(2));
        assert_eq!(Some((2, bytes.unwrap())), recording.file(rate));
        // A path that cannot be written is an error.
        assert!(write_recording(&recording, rate, &path.join("no/such")).is_err());
    }

    #[test]
    fn scene_names_round_trip() {
        for scene in Scene::ALL {
            assert_eq!(Scene::from_name(scene.name()), Some(scene));
        }
        assert_eq!(Scene::from_name("Chunk"), None);
        // The scene `clear` of M1 became `cube`, which became `chunk` in M3.
        assert_eq!(Scene::from_name("clear"), None);
        assert_eq!(Scene::from_name("cube"), None);
    }

    /// GPU tests of this binary take turns: many wgpu devices created at once
    /// intermittently deadlock on some machines (see `hive`'s screenshot
    /// tests, which guard the same way).
    pub(super) static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub(super) fn shoot(scene: Scene) -> hive::Image {
        let _turn = ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        hive::screenshot(scene.game(), &scene.spec()).unwrap()
    }

    /// The camera of `scene`'s picture: that of its game after `ticks`, as
    /// `present` gives it at `alpha` 0.
    fn camera_of(scene: Scene, ticks: u32) -> Camera {
        let spec = scene.spec();
        let mut r = Runner::new(scene.game(), spec.tick_rate).unwrap();
        for _ in 0..ticks {
            r.step();
        }
        let mut frame = Frame::default();
        r.simulation().present(&PresentInput::default(), &mut frame);
        frame.camera
    }

    /// The pixel where `point` is seen from `camera` in a picture of `width` by
    /// `height`: the pinhole projection of `Camera`, with its vertical field of
    /// view and the picture's aspect ratio.
    fn pixel_of(camera: &Camera, point: Vec3, width: u32, height: u32) -> (u32, u32) {
        let to_point = camera.rotation.inverse() * (point - camera.position);
        // Camera space looks down -Z, with +X right and +Y up.
        let half_height = (camera.fov_y / 2.0).tan();
        let ndc_x = to_point.x / -to_point.z / (half_height * width as f32 / height as f32);
        let ndc_y = to_point.y / -to_point.z / half_height;
        (
            (f32::midpoint(ndc_x, 1.0) * width as f32) as u32,
            (f32::midpoint(-ndc_y, 1.0) * height as f32) as u32,
        )
    }

    /// The corners of the `chunk` scene are the orange of the middle of the
    /// first hue sector, the background of M1's `clear`: the whole chunk is in
    /// view. The sphere's blocks show their textures: green on a top face, and
    /// on a side face green along the top and dirt below. A GPU test: it
    /// renders offscreen, so it needs an adapter (ADR 0004: a software adapter
    /// will do).
    #[test]
    fn the_chunk_scene_has_a_green_sphere_on_an_orange_background() {
        let image = shoot(Scene::Chunk);
        assert_eq!((image.width, image.height), (1280, 720));
        for (x, y) in [(0, 0), (1279, 0), (0, 719), (1279, 719)] {
            let pixel = image.pixel(x, y);
            for (got, want) in pixel.into_iter().zip([204, 143, 82, 255]) {
                assert!(got.abs_diff(want) <= 1, "pixel ({x}, {y}) is {pixel:?}");
            }
        }
        let camera = camera_of(Scene::Chunk, 0);
        // Whether the texel seen at `point` is grass rather than dirt.
        let is_green = |point: Vec3| {
            let (col, row) = pixel_of(&camera, point, 1280, 720);
            assert!(col < 1280 && row < 720, "{point} is out of the picture");
            let [red, green, _, _] = image.pixel(col, row);
            assert_ne!(red, green, "({col}, {row}) is neither grass nor dirt");
            green > red
        };
        // The top of the sphere's highest block layer (y 19).
        assert!(is_green(Vec3::new(20.5, 20.0, 20.5)));
        // The -X face of (12, 14, 20), the top block of the sphere's leftmost
        // column at z = 20: nothing covers it, so no point of it is near a
        // neighbour's face. The grass hangs 3 to 6 of the 16 rows from the
        // top, so 0.85 of the way up is grass and 0.3 is dirt.
        assert!(is_green(Vec3::new(12.0, 14.85, 20.5)));
        assert!(!is_green(Vec3::new(12.0, 14.3, 20.5)));
    }

    /// The `panel` scene is the `chunk` one with the panel over it: at the
    /// size of `panel`, at least 1% of the pixels differ (enough that the panel
    /// is visibly there, not a rounding difference).
    #[test]
    fn the_panel_scene_differs_from_chunk() {
        let panel = shoot(Scene::Panel);
        let chunk = {
            let _turn = ONE_AT_A_TIME
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let spec = Screenshot {
                height: PANEL_SIZE.1,
                ..Scene::Chunk.spec()
            };
            hive::screenshot(Scene::Chunk.game(), &spec).unwrap()
        };
        assert_eq!((panel.width, panel.height), (chunk.width, chunk.height));
        let differing = chunk
            .rgba
            .chunks_exact(4)
            .zip(panel.rgba.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        let pixels = chunk.rgba.len() / 4;
        assert!(
            differing * 100 >= pixels,
            "only {differing} of {pixels} pixels differ"
        );
        // The panel is in the top-left corner; the opposite corner is clear.
        assert_ne!(chunk.pixel(20, 20), panel.pixel(20, 20));
        let bottom = PANEL_SIZE.1 - 1;
        assert_eq!(chunk.pixel(1279, bottom), panel.pixel(1279, bottom));
    }

    /// The wireframe scenes render the textured world too, each with its edges
    /// over it. With `chunk` and `panel` above, every scene has decoded the
    /// textures and drawn.
    #[test]
    fn the_wireframe_scenes_render_with_their_edges() {
        let chunk = shoot(Scene::Chunk);
        for scene in [Scene::Wireframe, Scene::XRay] {
            let image = shoot(scene);
            assert_eq!((image.width, image.height), (chunk.width, chunk.height));
            assert_ne!(image.rgba, chunk.rgba, "{}", scene.name());
        }
    }

    /// The `terrain` scene shows the background above the horizon and ground
    /// below it. A GPU test.
    #[test]
    fn the_terrain_scene_shows_ground_and_background() {
        let image = shoot(Scene::Terrain);
        assert_eq!((image.width, image.height), (1280, 720));
        let is_background = |x, y| {
            let pixel = image.pixel(x, y);
            pixel
                .into_iter()
                .zip([204, 143, 82, 255])
                .all(|(got, want): (u8, u8)| got.abs_diff(want) <= 1)
        };
        // The view looks 22 degrees down with 35 above its middle, so the top
        // corners are sky; the middle and the bottom are the hills.
        assert!(is_background(0, 0) && is_background(1279, 0));
        for (x, y) in [(640, 360), (640, 600), (640, 719)] {
            assert!(!is_background(x, y), "({x}, {y}) is the background");
        }
    }

    /// The `mountains` scene shows the background at the top and ground at the
    /// bottom. A GPU test.
    #[test]
    fn the_mountains_scene_shows_ground_and_sky() {
        let image = shoot(Scene::Mountains);
        assert_eq!((image.width, image.height), (1280, 720));
        let is_background = |x, y| {
            let pixel = image.pixel(x, y);
            pixel
                .into_iter()
                .zip([204, 143, 82, 255])
                .all(|(got, want): (u8, u8)| got.abs_diff(want) <= 1)
        };
        for x in [0, 640, 1279] {
            assert!(is_background(x, 0), "({x}, 0) is ground");
            assert!(!is_background(x, 719), "({x}, 719) is sky");
        }
    }

    /// The `streaming` scene has chunks in every state on its map, which is at
    /// the top, left of the settings: the view from the side has the ground, so chunks
    /// drawn and loaded and not meshed, besides the air. A GPU test.
    #[test]
    fn the_streaming_scene_maps_chunks_in_every_state() {
        let image = shoot(Scene::Streaming);
        // The map's colors (`hive`'s `client/map.rs`): waiting, generating,
        // loaded and not meshed, drawn, nothing to draw. The two views end
        // above row 350 and the legend's squares are under it.
        for color in [
            [96, 96, 96],
            [232, 120, 24],
            [232, 216, 48],
            [48, 176, 72],
            [56, 104, 184],
        ] {
            let pixels = (780..950)
                .flat_map(|x| (0..350).map(move |y| (x, y)))
                .filter(|&(x, y)| image.pixel(x, y)[..3] == color)
                .count();
            // More than two squares of 4x4 pixels.
            assert!(pixels > 2 * 16, "{color:?}: {pixels} pixels");
        }
    }

    /// The `editing` scene shows the crosshair in the middle, the black outline
    /// of the grass block there and the green cube in the lower right. A GPU
    /// test.
    #[test]
    fn the_editing_scene_shows_the_outline_the_crosshair_and_the_cube() {
        let image = shoot(Scene::Editing);
        assert_eq!(image.pixel(640, 360), [255, 255, 255, 255]);
        // The cube is 1 half-height right and 0.75 down: at 16:9, 0.78 of the
        // width and 0.875 of the height.
        let [red, green, blue, _] = image.pixel(1000, 630);
        assert!(green > red && green > blue, "{red} {green} {blue}");
        // The front top edge of the targeted block, (9, 2, 10), grown by the
        // outline's margin. A line 1 px wide, so look around the pixel.
        let camera = camera_of(Scene::Editing, SCENE_TICKS);
        let (x, y) = pixel_of(&camera, Vec3::new(9.3, 3.002, 11.002), 1280, 720);
        let black =
            (x - 1..=x + 1).any(|x| (y - 1..=y + 1).any(|y| image.pixel(x, y)[..3] == [0, 0, 0]));
        assert!(black, "no outline around ({x}, {y})");
    }

    /// The `collision` scene shows the body's box in yellow and, in red, the
    /// step it is against and the block it stands on. A GPU test.
    #[test]
    fn the_collision_scene_shows_the_body_box_and_the_blocks_that_stop_it() {
        let spec = Scene::Collision.spec();
        assert!(spec.collision_boxes && !spec.chunk_borders);
        let image = shoot(Scene::Collision);
        let camera = camera_of(Scene::Collision, SCENE_TICKS);
        // The lines are 1 px wide, so look around the pixel. Each point is
        // the middle of an edge towards the camera, grown by the outline's
        // margin of 0.002.
        let shows = |point: Vec3, color: [u8; 3]| {
            let (x, y) = pixel_of(&camera, point, image.width, image.height);
            (x - 1..=x + 1).any(|x| (y - 1..=y + 1).any(|y| image.pixel(x, y)[..3] == color))
        };
        // Linear (1, 0.8, 0) and (1, 0, 0) in sRGB.
        let (yellow, red) = ([255, 231, 0], [255, 0, 0]);
        // The top of the body's box.
        assert!(shows(Vec3::new(9.7, 6.802, 7.802), yellow));
        // The top of the fifth step's block beside the body, (10, 5, 7).
        assert!(shows(Vec3::new(10.5, 6.002, 8.002), red));
        // The bottom of the block under the body, (9, 4, 7).
        assert!(shows(Vec3::new(9.5, 3.998, 8.002), red));
    }
}
