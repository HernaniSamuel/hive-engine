//! A game rendered to an image, with no window: [`screenshot`].
//!
//! It is the loop of [`run`](crate::run) cut down to what a picture needs: a
//! [`Runner`], an exact number of ticks, one `present`, and an offscreen
//! render read back to the CPU. Agents and the sandbox's `--screenshot` use it
//! to see what a step draws. Desktop only: reading pixels back blocks the
//! thread, which the web does not allow.
//!
//! Each tick is recorded as a frame of the loop, with its real timings, so
//! that the debug panel of a screenshot lists numbers that mean something.

use std::error::Error;
use std::fmt;
use std::io;

use hive_assets::{TextureArray, TextureError};
use hive_audio::AudioSettings;
use hive_diagnostics::{Instant, Metrics, Settings, Stopwatch};
use hive_platform::IS_WEB;
use hive_platform::window::block_on;
use hive_render::egui::{Pos2, RawInput, Rect, Vec2};
use hive_render::{
    CubeInstance, FrustumCulling, Offscreen, RenderError, RenderSettings, Scene, SceneBox,
    Wireframe,
};

use super::audio::Audio;
use super::bodies::{PhysicsSettings, outline_boxes};
use super::chunks::ChunkCache;
use super::debug::{
    DebugPanel, Failed, FrameTimer, Shown, record_chunks_generated, record_job_threads,
    record_worldgen_time,
};
use super::drawing::{self, ChunkDrawing, ChunkSettings, WorldKind};
use super::history::FrameSettings;
use super::jobs::JobSettings;
use super::modules::GameStatus;
use super::panel::{PRESENT, RENDER, SIM, SavePanel};
use super::saving::{SaveSettings, SaveStatus};
use super::scene::scene_of;
use super::sky::{CloudDrift, SkySettings};
use super::textures;
use super::tuning::Tuning;
use super::values::Values;
use crate::stages;
use crate::{Frame, GameFault, Program, Runner, SetupError, TickRate};
use hive_jobs::Jobs;

/// What [`screenshot`] renders: the picture's size and how far the game runs
/// before it is taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screenshot {
    /// Width in pixels; at least 1 and at most the device's texture limit.
    pub width: u32,
    /// Height in pixels; same limits as `width`.
    pub height: u32,
    /// The simulation's ticks per second, as in [`Config`](crate::Config).
    pub tick_rate: TickRate,
    /// How many ticks the game runs before the picture: exactly this many, at
    /// any tick rate. The picture is drawn with `alpha` 0, so `present` shows
    /// the state of the last tick.
    pub ticks: u32,
    /// Draw the debug panel over the picture, as the window shows it. The
    /// scene is then rendered four times and the last picture kept, so that
    /// the panel lists the `ui`, `render.*` and `gpu.*` timings of the earlier
    /// renders as well as the ticks', in a window egui has had time to size.
    pub debug_panel: bool,
    /// Draw the twelve edges of each chunk of the world over the picture
    /// ([`RenderSettings::chunk_borders`]). Set here, not left to the build
    /// profile, so that a picture does not depend on it.
    pub chunk_borders: bool,
    /// How the world's chunks are drawn: as instanced cubes or as the mesh of
    /// one of `hive-mesh`'s meshers (the `chunks` group of the debug panel in
    /// the window). All give the same picture, within what the
    /// rasterizer does with equal triangles. As with the borders, it is set
    /// here and not left to a default, so that a picture says how it was made.
    /// A world of more than 8 chunks, and a streamed one, draws `cubes` and
    /// `naive` as `greedy`, as in the window: those two draw every face and
    /// would not fit in memory, so such a picture has no hidden faces for
    /// `x-ray` to show.
    pub chunk_drawing: ChunkDrawing,
    /// How the edges of the triangles are drawn over the faces
    /// ([`RenderSettings::wireframe`], the `wireframe` choice of the panel's
    /// `render` group). Set here, like the borders: the build profile and
    /// `RenderSettings::default` do not decide it.
    pub wireframe: Wireframe,
    /// Whether the chunks outside the camera's view are left out
    /// ([`RenderSettings::frustum_culling`], the `frustum culling` choice of
    /// the panel's `render` group). `On` and `Off` give the same picture.
    /// [`Frozen`](FrustumCulling::Frozen) culls with the view of the first
    /// render, which is this picture's own, since a screenshot's camera does
    /// not move between renders.
    pub frustum_culling: FrustumCulling,
    /// How much of a streamed world is in the picture. With `None` all of it:
    /// the area is loaded whole and meshed after the ticks. With `Some(n)` the
    /// game gets a pool with no threads, which runs `n` jobs (of generating or
    /// meshing, oldest first) after each tick, followed by one update of the
    /// meshes as a frame of the window does; the picture is what there is after
    /// the last tick: a world partly loaded, the same on every machine. A
    /// world that does not stream is drawn whole either way.
    pub jobs_per_tick: Option<u32>,
    /// Outline the boxes [`World::move_box`](crate::World::move_box) moved in
    /// the last tick and the blocks that stopped them (the `collision boxes`
    /// setting of the panel's `physics` group in the window). With `alpha` 0,
    /// each box is where its move started.
    pub collision_boxes: bool,
    /// Show the panel's group `save`, as the window of a game with a save does,
    /// with this as its line. A screenshot opens no save, so it says what it is
    /// given; `None` leaves the group out. Without
    /// [`debug_panel`](Self::debug_panel) it shows nowhere.
    pub save_status: Option<SaveStatus>,
    /// Show the panel's group `game`, as the window of a hosted game does,
    /// with this as its line. A screenshot takes no new module, so it says
    /// what it is given; `None` leaves the group out. Without
    /// [`debug_panel`](Self::debug_panel) it shows nowhere.
    pub game_status: Option<GameStatus>,
    /// Values to set before the first tick, by name ([`Values`]): over what
    /// the fields above set. A setting a game may ask for is then held as one
    /// moved by hand is. A drawing the world cannot draw
    /// ([`chunk_drawing`](Self::chunk_drawing) is replaced by the default
    /// instead) is refused after the first tick.
    pub values: Values,
}

/// A rendered picture: `width * height` pixels, RGBA, 8 bits per channel,
/// sRGB encoded, rows from top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes, with no padding between rows.
    pub rgba: Vec<u8>,
}

impl Image {
    /// The pixel at column `x`, row `y` (row 0 is the top), as `[r, g, b, a]`.
    ///
    /// # Panics
    ///
    /// If `x` or `y` is outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(
            x < self.width && y < self.height,
            "pixel ({x}, {y}) is outside a {}x{} image",
            self.width,
            self.height
        );
        let at = (y as usize * self.width as usize + x as usize) * 4;
        [
            self.rgba[at],
            self.rgba[at + 1],
            self.rgba[at + 2],
            self.rgba[at + 3],
        ]
    }

    /// The image as the bytes of a PNG file (8-bit RGBA).
    ///
    /// # Errors
    ///
    /// The encoder's error as an [`io::Error`]; with the output in memory and
    /// a buffer that matches the size, it does not happen in practice.
    pub fn to_png(&self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&self.rgba)?;
        writer.finish()?;
        Ok(bytes)
    }
}

/// Why [`screenshot`] failed.
#[derive(Debug)]
pub enum ScreenshotError {
    /// The game's `init` was refused ([`SetupError`]).
    Setup(SetupError),
    /// The game failed: a hosted one's module, as it started or in a tick or
    /// `present`, or a stage of generation of either. There is no picture of a
    /// game that is not running.
    Fault(GameFault),
    /// A texture the game declared cannot be used: not a PNG that can be a
    /// texture, or of another size than the others.
    Texture {
        /// The texture's name, as declared.
        name: String,
        /// What is wrong with it.
        error: TextureError,
    },
    /// The GPU could not be set up, was lost, or could not be read back.
    Render(RenderError),
    /// A side of the picture is zero or over what the device can draw.
    Size {
        /// The width asked for.
        width: u32,
        /// The height asked for.
        height: u32,
        /// The largest side the device allows.
        max: u32,
    },
    /// This platform cannot take screenshots (the web): nothing was rendered.
    Unsupported,
    /// A value of [`Screenshot::values`] cannot be set, and why, naming it.
    Value(String),
}

impl fmt::Display for ScreenshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setup(e) => write!(f, "the game could not start: {e}"),
            Self::Fault(fault) => write!(f, "the game failed: {fault}"),
            Self::Texture { name, error } => {
                write!(f, "the texture {name:?} cannot be used: {error}")
            }
            Self::Render(e) => write!(f, "the renderer failed: {e}"),
            Self::Size { width, height, max } => write!(
                f,
                "a {width}x{height} screenshot is not possible: each side must be 1 to {max}"
            ),
            Self::Unsupported => write!(f, "screenshots are not supported on the web"),
            Self::Value(reason) => f.write_str(reason),
        }
    }
}

impl Error for ScreenshotError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Setup(e) => Some(e),
            Self::Fault(fault) => Some(fault),
            Self::Texture { error, .. } => Some(error),
            Self::Render(e) => Some(e),
            Self::Size { .. } | Self::Unsupported | Self::Value(_) => None,
        }
    }
}

impl From<GameFault> for ScreenshotError {
    fn from(fault: GameFault) -> Self {
        match fault {
            GameFault::Setup(error) => Self::Setup(error),
            fault => Self::Fault(fault),
        }
    }
}

impl From<RenderError> for ScreenshotError {
    fn from(error: RenderError) -> Self {
        match error {
            RenderError::Size { width, height, max } => Self::Size { width, height, max },
            other => Self::Render(other),
        }
    }
}

/// Runs `game` for `spec.ticks` ticks and renders how it then looks to an
/// image, with no window.
///
/// The ticks come from [`Runner::step`], not from a clock, so the count is
/// exact at any tick rate (a clock clamps a frame to 250 ms, which is shorter
/// than a tick below 4 Hz). The game is presented with `alpha` 0 and no pending
/// look (nothing collects mouse motion here). A world that streams is first
/// loaded whole ([`Runner::finish_loading`]) and its chunks meshed, all of
/// those the window would mesh, with no per-frame budget, unless
/// [`Screenshot::jobs_per_tick`] asks for it partly loaded. The game's clear color, camera,
/// cubes, crosshair, the outline of its target, with `spec.collision_boxes` the
/// collision boxes, and the world's chunks (drawn as `spec.chunk_drawing`,
/// their blocks with the textures the game declared) are
/// what the picture shows, drawn by
/// the same code as the window's frame. With `spec.debug_panel` the debug panel
/// is drawn over it, listing the timings of the ticks and of the first three of
/// its four renders (the last render's own are not yet recorded when the panel
/// is built), and the game's parameters at their defaults; a world that streams
/// also has the map of its chunks, at the top, left of the panel's settings (at
/// the right edge of a picture too narrow for two columns).
///
/// Native only: it blocks until the GPU is done.
///
/// # Errors
///
/// [`ScreenshotError::Unsupported`] on the web, before anything is
/// rendered; [`ScreenshotError::Setup`] if the game's `init` fails;
/// [`ScreenshotError::Texture`] if a texture it declared cannot be used;
/// [`ScreenshotError::Fault`] if a hosted game's module fails, then or while
/// it runs, or a stage of generation does ([`Runner::fault`]);
/// [`ScreenshotError::Value`] if one of [`Screenshot::values`] cannot be set,
/// before the GPU is asked for anything, or, for a drawing the world does not
/// offer, after the first tick;
/// [`ScreenshotError::Size`] for a zero side or one over the device's limit;
/// [`ScreenshotError::Render`] when there is no adapter (not even a software
/// one), the device is refused or lost, or the pixels cannot be read.
pub fn screenshot<P: Program>(game: P, spec: &Screenshot) -> Result<Image, ScreenshotError> {
    picture(game, spec).map(|(image, _)| image)
}

/// [`screenshot`], with the timer of its frames, so that a test can see which
/// metrics the picture recorded.
#[expect(
    clippy::too_many_lines,
    reason = "one linear render: a split would hand on most of its locals"
)]
fn picture<P: Program>(game: P, spec: &Screenshot) -> Result<(Image, FrameTimer), ScreenshotError> {
    if IS_WEB {
        return Err(ScreenshotError::Unsupported);
    }
    let (mut runner, textures) = start(game, spec)?;
    let Given {
        mut settings,
        mut chunk_settings,
        mut frame_settings,
        mut physics_settings,
        mut audio_settings,
        mut sky_settings,
        mut save_settings,
        mut tuning,
    } = given(spec, &mut runner)?;
    // The device comes before the ticks, so a bad size fails at once.
    let mut offscreen =
        block_on(Offscreen::new(spec.width, spec.height)).ok_or(ScreenshotError::Unsupported)??;

    // Every tick is a frame of the loop, as in the window, so the panel's
    // table has real numbers.
    let mut metrics = Metrics::new();
    let mut timer = FrameTimer::new();
    // The cache of a picture of everything meshes in the first render and not
    // in the later ones of a panel scene, so the panel's `mesh.chunks` has a
    // maximum of 1.
    let mut chunk_cache = ChunkCache::new(runner.world().inner().registry(), runner.jobs());
    run_ticks(
        &mut runner,
        spec,
        (&mut chunk_cache, chunk_settings),
        (&mut metrics, &mut timer),
    )?;
    // A streamed world asked for partly loaded stays as the last tick left it.
    // Any other picture shows the whole area asked for, not what the machine
    // had generated by then.
    let partial = spec.jobs_per_tick.is_some() && runner.world().stream_center().is_some();
    if !partial {
        runner.finish_loading();
    }

    let mut panel = spec.debug_panel.then(|| DebugPanel::new(spec.tick_rate));
    offscreen.apply_settings(&settings);
    offscreen.set_block_textures(&textures);
    let (width, height) = offscreen.size();
    let max_texture_side = offscreen.max_texture_side();
    let renders = if spec.debug_panel { PANEL_RENDERS } else { 1 };
    let mut frame = Frame::default();
    let mut instances: Vec<CubeInstance> = Vec::new();
    let mut boxes: Vec<SceneBox> = Vec::new();
    // Never started, so no output is opened and no sound decoded: it is here
    // for the panel to show the group and the metrics the window has.
    let mut audio = Audio::new(Vec::new());
    let clouds = follow_ticks(&mut tuning, &mut sky_settings, &runner);
    for render in 0..renders {
        timer.begin(&mut metrics, Instant::now());
        record_job_threads(&mut metrics, runner.jobs().threads());
        let stopwatch = Stopwatch::start();
        runner.present(&mut frame);
        metrics.record(PRESENT, stopwatch.elapsed());
        chunk_settings.offer(WorldKind::of(runner.world()));
        tuning.settle(&mut [
            &mut settings,
            &mut chunk_settings,
            &mut frame_settings,
            &mut physics_settings,
            &mut audio_settings,
            &mut sky_settings,
            &mut save_settings,
        ]);
        audio.frame(
            Instant::now(),
            &mut runner,
            &frame.camera,
            audio_settings,
            &mut metrics,
        );
        // The window runs the panel only when it is due; a picture runs it in
        // every render.
        if let Some(panel) = &mut panel {
            // A second between runs, as a clock would give egui.
            let input = raw_input(width, height, max_texture_side, f64::from(render));
            run_panel(
                panel,
                input,
                (&mut runner, &mut metrics),
                &tuning,
                [
                    &mut settings,
                    &mut chunk_settings,
                    &mut frame_settings,
                    &mut physics_settings,
                    &mut audio_settings,
                    &mut sky_settings,
                ],
                &mut save_settings,
                (spec, &mut timer, &chunk_cache),
            );
            // The later renders then have the whole map of the biomes.
            panel.finish_biome_map();
        }
        if !partial {
            chunk_cache.finish(runner.world(), chunk_settings, &mut metrics);
        }
        let chunks = chunk_cache.scene_chunks();
        outline_boxes(
            runner.world(),
            &frame,
            physics_settings,
            runner.alpha(),
            &mut boxes,
        );
        let scene = scene_of(
            &frame,
            &mut instances,
            &chunks,
            &boxes,
            (&sky_settings, &clouds),
        );
        let stopwatch = Stopwatch::start();
        render_with_panel(&mut offscreen, &scene, panel.as_mut(), &mut metrics)?;
        metrics.record(RENDER, stopwatch.elapsed());
        timer.end(&mut metrics, 0, true);
    }
    if let Some(fault) = runner.fault() {
        return Err(fault.clone().into());
    }
    Ok((read_image(&offscreen, spec)?, timer))
}

/// Takes what the last tick asked for, as the window does, and returns where
/// the wind of all the ticks, added once, has the clouds. With `alpha` 0 the
/// sky is that of the tick before the last, as positions are.
fn follow_ticks<P: Program>(
    tuning: &mut Tuning,
    sky: &mut SkySettings,
    runner: &Runner<P>,
) -> CloudDrift {
    tuning.follow(runner.world(), runner.alpha());
    tuning.settle(&mut [&mut *sky]);
    let mut clouds = CloudDrift::default();
    clouds.advance(sky, runner.time());
    clouds
}

/// The engine's settings as a screenshot starts with them, and what of them is
/// held.
struct Given {
    settings: RenderSettings,
    chunk_settings: ChunkSettings,
    frame_settings: FrameSettings,
    physics_settings: PhysicsSettings,
    audio_settings: AudioSettings,
    sky_settings: SkySettings,
    save_settings: SaveSettings,
    tuning: Tuning,
}

/// The settings `spec` states, with its [`values`](Screenshot::values) over
/// them, and those values' parameters given to `runner` for its first tick.
fn given<P: Program>(spec: &Screenshot, runner: &mut Runner<P>) -> Result<Given, ScreenshotError> {
    let mut given = Given {
        settings: render_settings(spec),
        chunk_settings: ChunkSettings::drawing(spec.chunk_drawing),
        frame_settings: FrameSettings::default(),
        physics_settings: PhysicsSettings {
            collision_boxes: spec.collision_boxes,
        },
        audio_settings: AudioSettings::default(),
        sky_settings: SkySettings::default(),
        save_settings: SaveSettings::default(),
        // Nobody holds anything but what the values give.
        tuning: Tuning::default(),
    };
    given
        .tuning
        .set(
            &spec.values,
            &mut [
                &mut given.settings,
                &mut given.chunk_settings,
                &mut given.frame_settings,
                &mut given.physics_settings,
                &mut given.audio_settings,
                &mut given.sky_settings,
                // A desktop has no workers to switch, so this does nothing.
                &mut JobSettings::default(),
                &mut given.save_settings,
            ],
            runner,
        )
        .map_err(ScreenshotError::Value)?;
    Ok(given)
}

/// Renders `scene` with what `panel` kept over it, if there is a panel.
fn render_with_panel(
    offscreen: &mut Offscreen,
    scene: &Scene<'_>,
    panel: Option<&mut DebugPanel>,
    metrics: &mut Metrics,
) -> Result<(), ScreenshotError> {
    let ui = panel.as_deref().and_then(DebugPanel::ui);
    offscreen.render(scene, ui, metrics)?;
    if let Some(panel) = panel {
        panel.painted();
    }
    Ok(())
}

/// What was drawn last on `offscreen`, which has the size of `spec`.
fn read_image(offscreen: &Offscreen, spec: &Screenshot) -> Result<Image, ScreenshotError> {
    let rgba = block_on(offscreen.read_rgba8()).ok_or(ScreenshotError::Unsupported)??;
    Ok(Image {
        width: spec.width,
        height: spec.height,
        rgba,
    })
}

/// One run of the panel, with the groups under `tuning` as in the window, and
/// of the group `save` when `spec` gives it a line.
fn run_panel<P: Program>(
    panel: &mut DebugPanel,
    input: RawInput,
    (runner, metrics): (&mut Runner<P>, &mut Metrics),
    tuning: &Tuning,
    groups: [&mut dyn Settings; 6],
    save: &mut SaveSettings,
    (spec, timer, chunks): (&Screenshot, &mut FrameTimer, &ChunkCache),
) {
    let mut layered = groups.map(|group| tuning.over(group));
    let mut groups = layered.each_mut().map(|group| group as &mut dyn Settings);
    let mut save = tuning.over(save);
    // A picture's frames end faster than the numbers are read again.
    timer.refresh_readings(metrics);
    let shown = Shown {
        tuning,
        readings: timer.readings(),
        // A screenshot has no hot reload, so nothing has failed to.
        failed: Failed::default(),
        chunks,
        game: spec.game_status.as_ref(),
        save: spec.save_status.as_ref().map(|status| SavePanel {
            settings: &mut save,
            status: Some(status),
            generator: None,
            paused: false,
        }),
    };
    // The picture has no window to take egui's platform output, and no input,
    // so nothing was pressed.
    let _ = panel.run(Instant::now(), input, runner, metrics, &mut groups, shown);
}

/// The runner of a picture of `game`, with its textures decoded.
fn start<P: Program>(
    game: P,
    spec: &Screenshot,
) -> Result<(Runner<P>, TextureArray), ScreenshotError> {
    let jobs = match spec.jobs_per_tick {
        Some(_) => Jobs::inline(),
        None => stages::game_jobs(),
    };
    let runner = Runner::with_jobs(game, spec.tick_rate, jobs)
        .map_err(|error| ScreenshotError::from(Into::<GameFault>::into(error)))?;
    let textures = textures::decode(runner.textures())
        .map_err(|(name, error)| ScreenshotError::Texture { name, error })?;
    Ok((runner, textures))
}

/// Runs the ticks of `spec`, each as a frame of the loop, with the jobs it
/// asks for after each and the chunks meshed then. The first tick tells what
/// the world can draw, which [`Screenshot::values`] are held against.
///
/// # Errors
///
/// [`ScreenshotError::Value`] for a drawing the world does not offer.
fn run_ticks<P: Program>(
    runner: &mut Runner<P>,
    spec: &Screenshot,
    (chunk_cache, chunk_settings): (&mut ChunkCache, ChunkSettings),
    (metrics, timer): (&mut Metrics, &mut FrameTimer),
) -> Result<(), ScreenshotError> {
    for tick in 0..spec.ticks {
        timer.begin(metrics, Instant::now());
        record_job_threads(metrics, runner.jobs().threads());
        let generated = runner.world().chunks_generated();
        let job_time = runner.world().job_time();
        let stopwatch = Stopwatch::start();
        runner.step();
        metrics.record(SIM, stopwatch.elapsed());
        if tick == 0 {
            drawing::check_given(&spec.values, WorldKind::of(runner.world()))
                .map_err(ScreenshotError::Value)?;
        }
        let total = runner.world().chunks_generated();
        record_chunks_generated(metrics, generated, total);
        record_worldgen_time(metrics, job_time, runner.world().job_time());
        if let Some(count) = spec.jobs_per_tick {
            for _ in 0..count {
                if !runner.jobs().run_one() {
                    break;
                }
            }
            chunk_cache.update(runner.world(), chunk_settings, metrics);
        }
        timer.end(metrics, 1, true);
    }
    Ok(())
}

/// The renderer's settings for a screenshot: the defaults, with the borders,
/// the wireframe and the culling the spec's, so the picture is the same in a debug and a
/// release build.
fn render_settings(spec: &Screenshot) -> RenderSettings {
    RenderSettings {
        chunk_borders: spec.chunk_borders,
        wireframe: spec.wireframe,
        frustum_culling: spec.frustum_culling,
        ..RenderSettings::default()
    }
}

/// How many times a screenshot with the panel renders, keeping the last. egui
/// sizes a new window and the columns of a table from the frame before, so
/// the first run is only a layout, which draws nothing, so the first render has
/// no egui pass; the second lists the timings of the first render (`ui`,
/// `render.*`) with columns sized for fewer rows; the third has the finished
/// panel. The fourth is for the GPU's times, which each render records for the
/// one before it (ADR 0041): the first egui pass is the second render's, so
/// `gpu.ui` is recorded by the third, after its panel was built.
const PANEL_RENDERS: u32 = 4;

/// What egui is given for a screenshot's frame: a screen of the picture's
/// size at scale 1, in focus, at `time` seconds.
fn raw_input(width: u32, height: u32, max_texture_side: u32, time: f64) -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(width as f32, height as f32),
        )),
        max_texture_side: Some(max_texture_side as usize),
        time: Some(time),
        focused: true,
        ..RawInput::default()
    }
}

#[cfg(test)]
mod tests {
    use super::super::readings;
    use super::*;
    use crate::module_game::tests::{fixture, hex, module};
    use crate::{Color, Game, TickInput};

    /// Clears to a grey that grows by 10 sRGB levels per tick, so the picture
    /// says how many ticks ran and with which alpha it was presented.
    #[derive(Debug, Default)]
    struct Ticker {
        ticks: u32,
    }

    impl Game for Ticker {
        fn init(&mut self, _setup: &mut crate::Setup) -> Result<(), SetupError> {
            Ok(())
        }

        fn tick(&mut self, _input: &TickInput, _world: &mut crate::World) {
            self.ticks += 1;
        }

        fn present(&self, input: &crate::PresentInput, frame: &mut Frame) {
            let alpha = input.alpha;
            assert!(alpha.to_bits() == 0.0_f32.to_bits(), "alpha is {alpha}");
            assert_eq!(input.look, crate::Look::ZERO, "a screenshot has no look");
            let level = f32::from(u8::try_from(self.ticks * 10).unwrap()) / 255.0;
            frame.clear_color = Color::from_srgb(level, level, 0.0);
        }
    }

    /// Clears to a known color and puts a cube straight ahead of the camera.
    struct Cubed;

    impl Game for Cubed {
        fn init(&mut self, _setup: &mut crate::Setup) -> Result<(), SetupError> {
            Ok(())
        }

        fn tick(&mut self, _input: &TickInput, _world: &mut crate::World) {}

        fn present(&self, _: &crate::PresentInput, frame: &mut Frame) {
            frame.clear_color = Color::from_srgb(0.0, 0.0, 1.0);
            frame.cubes.push(crate::Cube {
                center: crate::math::Vec3::new(0.0, 0.0, -3.0),
                size: 1.0,
                color: Color::from_srgb(1.0, 1.0, 1.0),
            });
        }
    }

    struct Failing;

    impl Game for Failing {
        fn init(&mut self, setup: &mut crate::Setup) -> Result<(), SetupError> {
            setup.action("test:a", crate::Button::Space)?;
            setup.action("test:a", crate::Button::Enter)?;
            Ok(())
        }

        fn tick(&mut self, _input: &TickInput, _world: &mut crate::World) {}

        fn present(&self, _: &crate::PresentInput, _: &mut Frame) {}
    }

    /// Held for the whole of a screenshot in a test, device creation included.
    /// Many wgpu devices created at once intermittently deadlock in the
    /// graphics stack on some machines (found in `hive-render`'s tests, cause
    /// unknown), so these tests take turns: an empirical guard, as there.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn shoot<P: Program>(game: P, spec: &Screenshot) -> Result<Image, ScreenshotError> {
        let _turn = ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        screenshot(game, spec)
    }

    fn spec(ticks: u32, hz: u32) -> Screenshot {
        Screenshot {
            width: 5,
            height: 3,
            tick_rate: TickRate::new(hz).unwrap(),
            ticks,
            debug_panel: false,
            chunk_borders: false,
            chunk_drawing: ChunkDrawing::default(),
            wireframe: Wireframe::Off,
            frustum_culling: FrustumCulling::On,
            jobs_per_tick: None,
            collision_boxes: false,
            save_status: None,
            game_status: None,
            values: Values::default(),
        }
    }

    #[test]
    fn a_screenshots_render_settings_carry_its_culling() {
        for culling in [
            FrustumCulling::On,
            FrustumCulling::Off,
            FrustumCulling::Frozen,
        ] {
            let settings = render_settings(&Screenshot {
                frustum_culling: culling,
                ..spec(1, 30)
            });
            assert_eq!(settings.frustum_culling, culling);
        }
    }

    /// Streams one biome of cyan around the origin.
    struct Mapped;

    impl Game for Mapped {
        fn init(&mut self, setup: &mut crate::Setup) -> Result<(), SetupError> {
            setup.block(&crate::BlockDef::new("test:stone"))?;
            let stone = crate::BlockId::new(1);
            setup.biome(crate::BiomeDef {
                name: "test:cyan".to_owned(),
                color: Color::from_srgb(0.0, 1.0, 1.0),
                climate: crate::Climate {
                    temperature: 0.5,
                    humidity: 0.5,
                },
                land: crate::TerrainDef {
                    base_height: 8.0,
                    amplitude: 0.0,
                    wavelength: 64.0,
                    octaves: 1,
                    roughness: 0.5,
                    soil_depth: 1,
                    surface: stone,
                    soil: stone,
                    rock: stone,
                },
                high: None,
            })?;
            Ok(())
        }

        fn tick(&mut self, _input: &TickInput, world: &mut crate::World) {
            let def = crate::WorldGenDef {
                seed: 1,
                land: crate::Land::Biomes(crate::BiomeLayout {
                    size: 1024.0,
                    blend: 0.1,
                    trees: 1.0,
                    sea: None,
                }),
                stages: Vec::new(),
            };
            let area = crate::StreamArea {
                center: crate::WorldPos::new(0, 0, 0),
                radius: 2,
            };
            world.stream(&def, &area).expect("valid");
        }

        fn present(&self, _: &crate::PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn a_screenshot_with_the_panel_has_the_whole_map_of_the_biomes() {
        let image = shoot(
            Mapped,
            &Screenshot {
                width: 1280,
                height: 720,
                debug_panel: true,
                ..spec(2, 30)
            },
        )
        .unwrap();
        let cyan = image
            .rgba
            .chunks_exact(4)
            .filter(|p| p[0] < 3 && p[1] > 252 && p[2] > 252)
            .count();
        // 128 samples of 2 points a side, less the mark, the circle and what
        // the legend's square adds.
        assert!(cyan > 60_000, "{cyan} pixels of the biome");
    }

    /// Streams hills around the origin, seen from above them.
    struct Streaming;

    impl Game for Streaming {
        fn init(&mut self, setup: &mut crate::Setup) -> Result<(), SetupError> {
            setup.block(&crate::BlockDef::new("test:stone"))?;
            Ok(())
        }

        fn tick(&mut self, _input: &TickInput, world: &mut crate::World) {
            // The one block declared has the id after air's.
            let stone = crate::BlockId::new(1);
            let def = crate::WorldGenDef {
                seed: 1,
                land: crate::Land::Hills(crate::TerrainDef {
                    base_height: 16.0,
                    amplitude: 12.0,
                    wavelength: 64.0,
                    octaves: 2,
                    roughness: 0.5,
                    soil_depth: 1,
                    surface: stone,
                    soil: stone,
                    rock: stone,
                }),
                stages: Vec::new(),
            };
            let area = crate::StreamArea {
                center: crate::WorldPos::new(0, 0, 0),
                radius: 4,
            };
            world.stream(&def, &area).expect("valid");
        }

        fn present(&self, _: &crate::PresentInput, frame: &mut Frame) {
            frame.camera.position = crate::math::Vec3::new(0.0, 100.0, 120.0);
            frame.camera.rotation = crate::math::Quat::from_rotation_x(-0.6);
        }
    }

    #[test]
    fn a_few_jobs_a_tick_give_the_same_partly_loaded_picture_every_time() {
        let partly = |jobs_per_tick| Screenshot {
            width: 128,
            height: 128,
            jobs_per_tick,
            ..spec(12, 30)
        };
        let whole = shoot(Streaming, &partly(None)).unwrap();
        // Meshing jobs queue behind the chunks being generated, up to 256.
        let some = shoot(Streaming, &partly(Some(30))).unwrap();
        assert_eq!(some, shoot(Streaming, &partly(Some(30))).unwrap());
        let (drawn, all) = (drawn_pixels(&some), drawn_pixels(&whole));
        assert!(drawn > 0 && drawn < all, "{drawn} of {all} pixels");
        // With no job run, nothing arrives.
        let none = shoot(Streaming, &partly(Some(0))).unwrap();
        assert_eq!(drawn_pixels(&none), 0);
        // Enough jobs give the whole picture.
        assert_eq!(whole, shoot(Streaming, &partly(Some(1000))).unwrap());
    }

    #[test]
    fn a_streamed_world_is_loaded_whole_however_few_ticks_ran() {
        let after = |ticks| Screenshot {
            width: 128,
            height: 128,
            ..spec(ticks, 30)
        };
        // The only tick asks for the terrain, and what is generated enters the
        // world at the start of a later one: on any machine, all that is drawn
        // was waited for.
        let first = shoot(Streaming, &after(1)).unwrap();
        assert!(drawn_pixels(&first) > 0);
        assert_eq!(first, shoot(Streaming, &after(12)).unwrap());
    }

    #[test]
    fn the_color_is_the_one_after_exactly_the_ticks_asked_at_any_rate() {
        // 1 Hz is the case a clock-driven loop gets wrong: a tick is longer
        // than the 250 ms a frame is clamped to.
        for hz in [1, 30, 240] {
            let image = shoot(Ticker::default(), &spec(7, hz)).unwrap();
            assert_eq!((image.width, image.height), (5, 3));
            assert_eq!(image.rgba.len(), 5 * 3 * 4);
            for (x, y) in [(0, 0), (4, 2), (2, 1)] {
                let [r, g, b, a] = image.pixel(x, y);
                assert!(
                    r.abs_diff(70) <= 1 && g.abs_diff(70) <= 1,
                    "{hz} Hz: {r} {g}"
                );
                assert_eq!((b, a), (0, 255), "{hz} Hz");
            }
        }
    }

    #[test]
    fn a_cube_the_game_presents_is_drawn_in_front_of_the_clear_color() {
        let image = shoot(
            Cubed,
            &Screenshot {
                width: 32,
                height: 32,
                ..spec(1, 30)
            },
        )
        .unwrap();
        // The corner is the clear color, the middle is the lit white cube:
        // the frame's camera and cubes reach the renderer.
        assert_eq!(image.pixel(0, 0), [0, 0, 255, 255]);
        let [r, g, b, _] = image.pixel(16, 16);
        assert!(r > 100 && g > 100 && b > 100, "{r} {g} {b}");
    }

    /// Clears to the red that its parameter `test:red` says.
    #[derive(Default)]
    struct Tinted {
        id: Option<crate::ParamId>,
        red: f32,
    }

    impl Game for Tinted {
        fn init(&mut self, setup: &mut crate::Setup) -> Result<(), SetupError> {
            self.id = Some(setup.param("test:red", 0.0..=1.0, 0.0)?);
            Ok(())
        }

        fn tick(&mut self, input: &TickInput, _: &mut crate::World) {
            let id = self.id.expect("init ran");
            self.red = input.param(id).unwrap_or(self.red);
        }

        fn present(&self, _: &crate::PresentInput, frame: &mut Frame) {
            frame.clear_color = Color {
                r: self.red,
                g: 0.0,
                b: 0.0,
            };
        }
    }

    #[test]
    fn a_value_given_is_in_the_picture_of_the_first_tick() {
        for (values, red) in [("", 0), ("test:red=1", 255)] {
            let spec = Screenshot {
                values: values.parse().unwrap_or_default(),
                ..spec(1, 30)
            };
            let image = shoot(Tinted::default(), &spec).unwrap();
            assert_eq!(image.pixel(0, 0), [red, 0, 0, 255], "{values:?}");
        }
    }

    #[test]
    fn a_wrong_value_ends_a_screenshot_with_its_name_before_the_gpu() {
        // A size no device draws: the value is refused first.
        let spec = Screenshot {
            values: "test:red=2".parse().unwrap(),
            width: 0,
            ..spec(1, 30)
        };
        match shoot(Tinted::default(), &spec) {
            Err(error @ ScreenshotError::Value(_)) => {
                assert!(error.to_string().contains("test:red=2"), "{error}");
            }
            other => panic!("expected Value, got {other:?}"),
        }
    }

    #[test]
    fn a_drawing_the_world_does_not_offer_ends_a_picture_of_the_terrain_only() {
        let spec = Screenshot {
            values: "chunks.drawing=naive".parse().unwrap(),
            jobs_per_tick: Some(1),
            ..spec(1, 30)
        };
        match shoot(Streaming, &spec) {
            Err(error @ ScreenshotError::Value(_)) => {
                let error = error.to_string();
                assert!(error.contains("chunks.drawing=naive"), "{error}");
                assert!(error.contains("culling or greedy"), "{error}");
            }
            other => panic!("expected Value, got {other:?}"),
        }
        shoot(Shapes::default(), &spec).expect("a small world draws naive");
    }

    #[test]
    fn a_value_given_is_in_the_settings_over_what_the_screenshot_states() {
        let stated = Screenshot {
            chunk_borders: false,
            collision_boxes: false,
            chunk_drawing: ChunkDrawing::GreedyMesh,
            ..spec(1, 30)
        };
        let spec = Screenshot {
            values: "render.chunk_borders=on,render.textures=off,chunks.drawing=naive,\
                     frame.frame_budget=5,physics.collision_boxes=on,audio.echo_level=0.5,\
                     save.interval=9"
                .parse()
                .unwrap(),
            ..stated.clone()
        };
        let mut runner = Runner::new(Ticker::default(), spec.tick_rate).unwrap();
        let plain = given(&stated, &mut runner).unwrap();
        let mut given = given(&spec, &mut runner).unwrap();
        assert!(given.settings.chunk_borders);
        assert!(!given.settings.textures);
        assert_eq!(given.chunk_settings.drawing, ChunkDrawing::NaiveMesh);
        assert_ne!(given.frame_settings, plain.frame_settings);
        assert!(given.physics_settings.collision_boxes);
        assert_eq!(given.audio_settings.echo_level.to_bits(), 0.5_f32.to_bits());
        assert_eq!(given.save_settings.interval.to_bits(), 9.0_f32.to_bits());
        // A setting a game may ask for is held, so a render does not undo it.
        given
            .tuning
            .settle(&mut [&mut given.audio_settings, &mut given.save_settings]);
        assert_eq!(given.audio_settings.echo_level.to_bits(), 0.5_f32.to_bits());
        assert_eq!(given.save_settings.interval.to_bits(), 9.0_f32.to_bits());
    }

    /// A screenshot of an 800x500 picture, with or without the panel: big
    /// enough to leave room around it (it is about 300x400 points).
    fn panel_spec(debug_panel: bool) -> Screenshot {
        Screenshot {
            width: 800,
            height: 500,
            debug_panel,
            ..spec(7, 30)
        }
    }

    #[test]
    fn the_debug_panel_is_drawn_over_the_picture_in_its_top_left_corner() {
        let plain = shoot(Ticker::default(), &panel_spec(false)).unwrap();
        let panel = shoot(Ticker::default(), &panel_spec(true)).unwrap();
        assert_eq!((panel.width, panel.height), (800, 500));
        assert_ne!(plain, panel);

        let differing = plain
            .rgba
            .chunks_exact(4)
            .zip(panel.rgba.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        assert!(differing > 800 * 500 / 20, "only {differing} pixels differ");
        // The panel is a window in the corner, not the whole picture.
        assert_eq!(panel.pixel(799, 499), plain.pixel(799, 499));
        assert_ne!(panel.pixel(30, 15), plain.pixel(30, 15), "the title bar");
    }

    #[test]
    fn every_metric_that_a_picture_records_has_a_row_from_the_start() {
        let _turn = ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A streamed world, meshed by jobs, under the panel with a save; and
        // a world meshed here.
        let streamed = Screenshot {
            jobs_per_tick: Some(30),
            save_status: Some(SaveStatus::Failed("disk full".to_owned())),
            ..panel_spec(true)
        };
        let known = |metric, kind| readings::KNOWN.contains(&(metric, kind));
        for (_, timer) in [
            picture(Streaming, &streamed).unwrap(),
            picture(Ticker::default(), &panel_spec(true)).unwrap(),
        ] {
            let rows = timer.readings().rows();
            for row in rows {
                assert!(known(row.metric, row.kind), "{}", row.metric.name());
            }
            // Read after a render, so that a render's metric missing from the
            // table would have a row above.
            let render = rows.iter().find(|row| row.metric.name() == "render");
            assert!(render.is_some_and(|row| row.shown.is_some()));
        }
    }

    #[test]
    fn a_pictures_run_of_the_panel_reads_the_numbers_at_once() {
        let spec = panel_spec(true);
        let (mut runner, _) = start(Ticker::default(), &spec).unwrap();
        let cache = ChunkCache::new(runner.world().inner().registry(), runner.jobs());
        let mut metrics = Metrics::new();
        let mut timer = FrameTimer::new();
        // The first frame is read as it closes; the second ends too soon
        // after it to be.
        for time in [2, 8] {
            metrics.record(SIM, std::time::Duration::from_millis(time));
            timer.end(&mut metrics, 1, true);
        }
        let max = |timer: &FrameTimer| {
            let row = timer.readings().row(SIM, readings::Kind::Timing);
            match row.and_then(|row| row.shown) {
                Some(readings::Numbers::Timing { max, .. }) => max.as_millis(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(max(&timer), 2);
        let mut groups: [ChunkSettings; 6] = Default::default();
        run_panel(
            &mut DebugPanel::new(spec.tick_rate),
            raw_input(spec.width, spec.height, 2048, 0.0),
            (&mut runner, &mut metrics),
            &Tuning::default(),
            groups.each_mut().map(|group| group as &mut dyn Settings),
            &mut SaveSettings::default(),
            (&spec, &mut timer, &cache),
        );
        assert_eq!(max(&timer), 8);
    }

    #[test]
    fn the_picture_without_the_panel_is_what_it_was() {
        // The metrics frames of the loop must not touch the picture.
        let image = shoot(Ticker::default(), &spec(7, 30)).unwrap();
        assert_eq!(image.pixel(0, 0)[3], 255);
        assert!(image.pixel(0, 0)[0].abs_diff(70) <= 1);
    }

    /// Declares a red block and places it, in its first tick, at (16, 16, 16),
    /// the middle of chunk (0, 0, 0), seen from in front of the chunk at the
    /// height of the block's centre.
    #[derive(Default)]
    struct Block {
        red: Option<crate::BlockId>,
    }

    impl Game for Block {
        fn init(&mut self, setup: &mut crate::Setup) -> Result<(), SetupError> {
            let mut red = crate::BlockDef::new("test:red");
            red.color = Color {
                r: 1.0,
                g: 0.0,
                b: 0.0,
            };
            self.red = Some(setup.block(&red)?);
            Ok(())
        }

        fn tick(&mut self, _input: &TickInput, world: &mut crate::World) {
            let pos = crate::WorldPos::new(16, 16, 16);
            world.set_block(pos, self.red.unwrap()).unwrap();
        }

        fn present(&self, _: &crate::PresentInput, frame: &mut Frame) {
            frame.clear_color = Color::from_srgb(0.0, 0.0, 1.0);
            // Straight in front of the block, 23.5 m from its centre and
            // inside the chunk's box, whose far edges (z = 0) are then 40 m
            // away and well inside the picture.
            frame.camera.position = crate::math::Vec3::new(16.5, 16.5, 40.0);
        }
    }

    /// How many pixels of `image` are the border color (linear (1, 0.85, 0.1)
    /// in `lines.wgsl`, here as sRGB 8-bit, a few levels either way).
    fn border_pixels(image: &Image) -> usize {
        image
            .rgba
            .chunks_exact(4)
            .filter(|p| p[0] >= 250 && p[1].abs_diff(238) <= 6 && p[2].abs_diff(89) <= 8)
            .count()
    }

    #[test]
    fn a_block_of_the_world_is_drawn_in_its_color_with_the_borders_as_asked() {
        let spec = |chunk_borders| Screenshot {
            width: 128,
            height: 128,
            chunk_borders,
            ..spec(1, 30)
        };
        let off = shoot(Block::default(), &spec(false)).unwrap();
        let on = shoot(Block::default(), &spec(true)).unwrap();
        // The block is the one thing in the middle, lit red: no green, no blue.
        for image in [&off, &on] {
            let [r, g, b, a] = image.pixel(64, 64);
            assert!(r > 100 && g == 0 && b == 0 && a == 255, "{r} {g} {b}");
            // Above the chunk's far top edge (row 18), between its diagonals:
            // the clear color.
            assert_eq!(image.pixel(64, 2), [0, 0, 255, 255]);
        }
        assert_eq!(border_pixels(&off), 0, "borders off draw none");
        assert!(border_pixels(&on) > 100, "{} pixels", border_pixels(&on));
        assert_ne!(off, on);
    }

    /// A picture of `side` x `side` texels, `texel` giving each by column and
    /// row (row 0 the top), as the definition a game would declare.
    fn texture_def(
        name: &str,
        side: u32,
        texel: impl Fn(u32, u32) -> [u8; 3],
    ) -> crate::TextureDef {
        let rgba = (0..side * side)
            .flat_map(|i| {
                let [r, g, b] = texel(i % side, i / side);
                [r, g, b, 255]
            })
            .collect();
        let image = Image {
            width: side,
            height: side,
            rgba,
        };
        crate::TextureDef {
            name: name.to_owned(),
            png: image.to_png().unwrap(),
            path: None,
        }
    }

    /// The colors of the quadrants of [`Quadrants`]'s texture: top left, top
    /// right, bottom left, bottom right.
    const QUADRANTS: [[u8; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]];

    /// One block whose faces show a 2x2 texture of the [`QUADRANTS`], its +Z
    /// face seen straight on from 2 m, where that face fills the middle of the
    /// picture.
    #[derive(Default)]
    struct Quadrants {
        block: Option<crate::BlockId>,
    }

    impl Game for Quadrants {
        fn init(&mut self, setup: &mut crate::Setup) -> Result<(), SetupError> {
            let texture = setup.texture(&texture_def("test:quadrants", 2, |x, y| {
                QUADRANTS[(y * 2 + x) as usize]
            }))?;
            let mut block = crate::BlockDef::new("test:quadrants");
            block.textures = Some(crate::BlockTextures::all(texture));
            self.block = Some(setup.block(&block)?);
            Ok(())
        }

        fn tick(&mut self, _input: &TickInput, world: &mut crate::World) {
            let pos = crate::WorldPos::new(16, 16, 16);
            world.set_block(pos, self.block.unwrap()).unwrap();
        }

        fn present(&self, _: &crate::PresentInput, frame: &mut Frame) {
            frame.camera.position = crate::math::Vec3::new(16.5, 16.5, 19.0);
        }
    }

    #[test]
    fn a_textured_block_shows_its_texels_upright_in_every_mode() {
        for chunk_drawing in [
            ChunkDrawing::Cubes,
            ChunkDrawing::NaiveMesh,
            ChunkDrawing::CullingMesh,
            ChunkDrawing::GreedyMesh,
        ] {
            let image = shoot(
                Quadrants::default(),
                &Screenshot {
                    width: 128,
                    height: 128,
                    chunk_drawing,
                    ..spec(1, 30)
                },
            )
            .unwrap();
            // 12 px from the middle each way is well inside each quadrant of
            // the face, which is over 40 px wide.
            for ((x, y), texel) in [(52, 52), (76, 52), (52, 76), (76, 76)]
                .into_iter()
                .zip(QUADRANTS)
            {
                // The face is lit, so a channel is compared with zero and not
                // with the texel's value.
                let [r, g, b, _] = image.pixel(x, y);
                assert_eq!(
                    [r, g, b].map(|c| c > 60),
                    texel.map(|c| c > 0),
                    "{chunk_drawing:?} at ({x}, {y}): {r} {g} {b}"
                );
            }
        }
    }

    /// [`Block`]'s red block seen from 2 m in front of its +Z face, with a
    /// green outline and a blue crosshair when `aim` is set.
    struct Aiming {
        block: Block,
        aim: bool,
    }

    impl Game for Aiming {
        fn init(&mut self, setup: &mut crate::Setup) -> Result<(), SetupError> {
            self.block.init(setup)
        }

        fn tick(&mut self, input: &TickInput, world: &mut crate::World) {
            self.block.tick(input, world);
        }

        fn present(&self, _: &crate::PresentInput, frame: &mut Frame) {
            frame.camera.position = crate::math::Vec3::new(16.5, 16.5, 19.0);
            if self.aim {
                frame.target = Some(crate::Target {
                    reach: 8.0,
                    color: Color::from_srgb(0.0, 1.0, 0.0),
                });
                frame.crosshair = Some(Color::from_srgb(0.0, 0.0, 1.0));
            }
        }
    }

    #[test]
    fn a_screenshot_shows_the_outline_of_the_target_and_the_crosshair() {
        const OUTLINE: [u8; 4] = [0, 255, 0, 255];
        const CROSS: [u8; 4] = [0, 0, 255, 255];
        let shot = |aim| {
            let game = Aiming {
                block: Block::default(),
                aim,
            };
            let spec = Screenshot {
                width: 128,
                height: 128,
                ..spec(1, 30)
            };
            shoot(game, &spec).unwrap()
        };
        let count = |image: &Image, color: [u8; 4]| {
            image.rgba.chunks_exact(4).filter(|p| *p == color).count()
        };
        let plain = shot(false);
        let aimed = shot(true);
        assert_eq!((count(&plain, OUTLINE), count(&plain, CROSS)), (0, 0));
        // The four edges of the front face, each over 40 px long.
        assert!(count(&aimed, OUTLINE) > 150, "{}", count(&aimed, OUTLINE));
        assert_eq!(aimed.pixel(64, 64), CROSS);
    }

    /// A game whose second texture is `png`, with no block that uses either.
    struct Declaring {
        png: Vec<u8>,
    }

    impl Game for Declaring {
        fn init(&mut self, setup: &mut crate::Setup) -> Result<(), SetupError> {
            setup.texture(&texture_def("test:good", 2, |_, _| [9, 9, 9]))?;
            setup.texture(&crate::TextureDef {
                name: "test:broken".to_owned(),
                png: self.png.clone(),
                path: None,
            })?;
            Ok(())
        }

        fn tick(&mut self, _input: &TickInput, _world: &mut crate::World) {}

        fn present(&self, _: &crate::PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn a_bad_png_is_a_texture_error_with_its_name_and_the_game_runs_headless() {
        let broken = || Declaring {
            png: b"not a picture".to_vec(),
        };
        match shoot(broken(), &spec(1, 30)) {
            Err(ScreenshotError::Texture { name, error }) => {
                assert_eq!(name, "test:broken");
                assert!(matches!(error, TextureError::Decode(_)), "{error:?}");
            }
            other => panic!("expected Texture, got {other:?}"),
        }
        let mut runner = Runner::new(broken(), TickRate::DEFAULT).unwrap();
        runner.step();
        assert_eq!(runner.textures()[1].png, b"not a picture");
    }

    /// A few chunks' worth of blocks of three kinds that cross a chunk border
    /// (x = 32), with holes in them, so that the drawing modes differ in
    /// what they build: the culling mesh leaves out the faces between blocks
    /// and across the border, the naive one keeps them, the cubes are whole.
    /// The kinds differ by color, or, when `textured`, by their textures.
    ///
    /// Its blocks alternate, so that no two faces of a plane merge; with
    /// `large_areas` it is instead a box of two halves, each of one block, with
    /// the two holes, for the greedy mesh to merge.
    #[derive(Default)]
    struct Shapes {
        textured: bool,
        large_areas: bool,
        blocks: Vec<crate::BlockId>,
    }

    /// The textures of the textured [`Shapes`]: one 8x8 picture for each of
    /// the top, the sides and the bottom of each block, of its own color, with
    /// a dark column on the left and a less dark row at the top, so that a face
    /// with another texture, turned or mirrored is another picture.
    fn shape_textures(
        setup: &mut crate::Setup,
        kind: usize,
    ) -> Result<crate::BlockTextures, SetupError> {
        let mut face = |part: usize| {
            let mut color = [60; 3];
            color[kind] = 255;
            color[(kind + 1) % 3] = 60 + 90 * part as u8;
            let name = format!("test:t{kind}_{part}");
            setup.texture(&texture_def(&name, 8, |x, y| {
                // Two shades, or swapping u and v would give the same picture.
                let shade = if x < 2 {
                    3
                } else if y < 2 {
                    2
                } else {
                    1
                };
                color.map(|c| c / shade)
            }))
        };
        Ok(crate::BlockTextures::column(face(0)?, face(1)?, face(2)?))
    }

    impl Game for Shapes {
        fn init(&mut self, setup: &mut crate::Setup) -> Result<(), SetupError> {
            for (name, (r, g, b)) in [
                ("test:red", (1.0, 0.1, 0.1)),
                ("test:green", (0.1, 1.0, 0.1)),
                ("test:blue", (0.2, 0.3, 1.0)),
            ] {
                let mut block = crate::BlockDef::new(name);
                block.color = Color { r, g, b };
                if self.textured {
                    block.textures = Some(shape_textures(setup, self.blocks.len())?);
                }
                self.blocks.push(setup.block(&block)?);
            }
            Ok(())
        }

        fn tick(&mut self, _input: &TickInput, world: &mut crate::World) {
            let mut edits = Vec::new();
            for x in 27..37 {
                for y in 0..4 {
                    for z in 0..6 {
                        let hole = (x, y, z) == (31, 1, 2) || (x, y, z) == (32, 1, 2);
                        let hole = hole || (!self.large_areas && y == 3 && (x + z) % 3 == 0);
                        if !hole {
                            let kind = if self.large_areas {
                                i64::from(z >= 3)
                            } else {
                                (x + y + z) % 3
                            };
                            let block = self.blocks[kind as usize];
                            edits.push((crate::WorldPos::new(x, y, z), block));
                        }
                    }
                }
            }
            // A block alone in the next chunk up, which touches nothing.
            edits.push((crate::WorldPos::new(30, 40, 3), self.blocks[0]));
            world.set_blocks(&edits).unwrap();
        }

        fn present(&self, _: &crate::PresentInput, frame: &mut Frame) {
            frame.clear_color = Color::from_srgb(0.1, 0.1, 0.3);
            // Seen from above and from the side, so that the top and two sides
            // of the shapes show, from 12 m away.
            let rotation =
                crate::math::Quat::from_rotation_y(0.5) * crate::math::Quat::from_rotation_x(-0.45);
            let target = crate::math::Vec3::new(32.0, 2.0, 3.0);
            frame.camera.rotation = rotation;
            frame.camera.position = target - rotation * crate::math::Vec3::Z * -12.0;
        }
    }

    /// The largest difference in any channel of any pixel, and how many pixels
    /// differ by more than `tolerance` in some channel.
    fn compare(a: &Image, b: &Image, tolerance: u8) -> (u8, usize) {
        assert_eq!((a.width, a.height), (b.width, b.height));
        let mut largest = 0;
        let mut differing = 0;
        for (p, q) in a.rgba.chunks_exact(4).zip(b.rgba.chunks_exact(4)) {
            let diff = p.iter().zip(q).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
            largest = largest.max(diff);
            differing += usize::from(diff > tolerance);
        }
        (largest, differing)
    }

    /// The `Shapes` world as a 320x180 picture, drawn as `chunk_drawing` with
    /// `wireframe`.
    fn shoot_shapes(chunk_drawing: ChunkDrawing, wireframe: Wireframe) -> Image {
        shoot_world(Shapes::default(), chunk_drawing, wireframe)
    }

    /// As [`shoot_shapes`], with the world given.
    fn shoot_world(world: Shapes, chunk_drawing: ChunkDrawing, wireframe: Wireframe) -> Image {
        let spec = Screenshot {
            width: 320,
            height: 180,
            chunk_drawing,
            wireframe,
            ..spec(1, 30)
        };
        shoot(world, &spec).unwrap()
    }

    /// The pictures of `Shapes` in the three drawing modes that merge no faces,
    /// in the order cubes, naive mesh, culling mesh.
    fn shapes_in_the_unmerged_modes(wireframe: Wireframe) -> [Image; 3] {
        [
            ChunkDrawing::Cubes,
            ChunkDrawing::NaiveMesh,
            ChunkDrawing::CullingMesh,
        ]
        .map(|drawing| shoot_shapes(drawing, wireframe))
    }

    /// Equal triangles through equal vertices rasterize alike, and the hidden
    /// faces the naive mesh and the cubes keep lie inside the shapes, behind
    /// faces that are drawn. Measured on the software adapter (WARP): no pixel
    /// differs at all, in either comparison. The slack is for another driver
    /// rasterizing the cube shader's and the mesh shader's identical vertices a
    /// hair apart: up to 2 levels in a channel is the same picture, and at most
    /// 0.5% of the pixels (288 of 57 600) may be more than that off, which
    /// covers a few pixels on silhouettes.
    fn assert_same_picture(name: &str, a: &Image, b: &Image) {
        let budget = 320 * 180 / 200;
        let (largest, differing) = compare(a, b, 2);
        assert!(
            differing <= budget,
            "{name}: {differing} pixels differ by more than 2 levels (largest difference {largest})"
        );
    }

    /// How many pixels of `image` are not the clear color of its corner.
    fn drawn_pixels(image: &Image) -> usize {
        let clear = image.pixel(0, 0);
        image
            .rgba
            .chunks_exact(4)
            .filter(|p| p[..3] != clear[..3])
            .count()
    }

    #[test]
    fn the_unmerged_drawing_modes_give_the_same_picture() {
        let [cubes, naive, culling] = shapes_in_the_unmerged_modes(Wireframe::Off);

        // The picture shows something: not the clear color alone.
        let drawn = drawn_pixels(&cubes);
        assert!(drawn > 320 * 180 / 10, "only {drawn} pixels are drawn");

        assert_same_picture("cubes and naive", &cubes, &naive);
        assert_same_picture("cubes and culling", &cubes, &culling);
    }

    #[test]
    fn with_textures_the_unmerged_drawing_modes_give_the_same_picture() {
        let textured = || Shapes {
            textured: true,
            ..Shapes::default()
        };
        for wireframe in [Wireframe::Off, Wireframe::On] {
            let [cubes, naive, culling] = [
                ChunkDrawing::Cubes,
                ChunkDrawing::NaiveMesh,
                ChunkDrawing::CullingMesh,
            ]
            .map(|drawing| shoot_world(textured(), drawing, wireframe));
            // Far from the picture of the colors, so the textures are on it.
            let colored = shoot_shapes(ChunkDrawing::Cubes, wireframe);
            let (_, differing) = compare(&cubes, &colored, 2);
            assert!(
                differing > 320 * 180 / 20,
                "{wireframe:?}: only {differing} pixels differ from the untextured world"
            );
            assert_same_picture("cubes and naive", &cubes, &naive);
            assert_same_picture("cubes and culling", &cubes, &culling);
        }
    }

    /// The sRGB 8-bit value of the x-ray grey, linear 0.35 (`XRAY_COLOR` in the
    /// shaders): 1.055 * 0.35^(1/2.4) - 0.055 = 0.6263, times 255.
    const XRAY_GREY: u8 = 160;

    /// How many pixels of `image` are the x-ray grey, each channel within 3
    /// levels of it: an edge at full coverage, with nothing of the face under
    /// it showing. The test world's block colors are saturated, so no lit face
    /// is that grey (asserted on the picture with the wireframe off).
    fn grey_pixels(image: &Image) -> usize {
        image
            .rgba
            .chunks_exact(4)
            .filter(|p| p[..3].iter().all(|c| c.abs_diff(XRAY_GREY) <= 3))
            .count()
    }

    #[test]
    fn the_greedy_mesh_gives_the_picture_of_the_culling_mesh() {
        for textured in [false, true] {
            let world = || Shapes {
                textured,
                large_areas: true,
                ..Shapes::default()
            };
            let shot = |drawing, wireframe| shoot_world(world(), drawing, wireframe);
            let culling = shot(ChunkDrawing::CullingMesh, Wireframe::Off);
            let greedy = shot(ChunkDrawing::GreedyMesh, Wireframe::Off);
            let drawn = drawn_pixels(&culling);
            assert!(drawn > 320 * 180 / 10, "only {drawn} pixels are drawn");
            assert_same_picture("culling and greedy", &culling, &greedy);

            // The merged faces have fewer edges, so the pictures differ with
            // the wireframe on: the greedy mesher did draw.
            let culling = shot(ChunkDrawing::CullingMesh, Wireframe::On);
            let greedy = shot(ChunkDrawing::GreedyMesh, Wireframe::On);
            let (_, differing) = compare(&culling, &greedy, 2);
            assert!(
                differing > 320 * 180 / 200,
                "textured {textured}: only {differing} pixels of wireframe differ"
            );
        }
    }

    #[test]
    fn with_the_wireframe_on_the_unmerged_drawing_modes_give_the_same_picture() {
        let [cubes, naive, culling] = shapes_in_the_unmerged_modes(Wireframe::On);

        // The edges are drawn (how many pixels they darken is the next
        // test's): this is not the plain picture, so the three below are not
        // equal for having no edges at all.
        let [plain, ..] = shapes_in_the_unmerged_modes(Wireframe::Off);
        assert_ne!(cubes, plain, "the wireframe is on and draws nothing");

        // The visible triangles are the same in these modes, so their
        // edges are.
        assert_same_picture("cubes and naive", &cubes, &naive);
        assert_same_picture("cubes and culling", &cubes, &culling);
    }

    #[test]
    fn with_the_wireframe_on_the_picture_differs_from_off_only_where_it_is_darker() {
        for drawing in [ChunkDrawing::Cubes, ChunkDrawing::CullingMesh] {
            let off = shoot_shapes(drawing, Wireframe::Off);
            let on = shoot_shapes(drawing, Wireframe::On);
            let mut darker = 0;
            for (i, (p, q)) in off
                .rgba
                .chunks_exact(4)
                .zip(on.rgba.chunks_exact(4))
                .enumerate()
            {
                // An edge mixes black into the lit color: no channel gets
                // lighter, and alpha stays opaque.
                assert!(
                    p.iter().zip(q).all(|(off, on)| on <= off),
                    "{drawing:?}: pixel {i} is lighter with the wireframe on: {p:?} -> {q:?}"
                );
                darker += usize::from(p != q);
            }
            // 1 to 2 px lines on a few hundred quads: 6 603 pixels measured
            // in both modes; the floor is far under that and far over a stray
            // pixel.
            assert!(darker > 500, "{drawing:?}: only {darker} pixels darker");
        }
    }

    #[test]
    fn the_x_ray_grey_is_not_in_the_picture_without_it() {
        let [cubes, naive, culling] = shapes_in_the_unmerged_modes(Wireframe::Off);
        for (name, image) in [("cubes", &cubes), ("naive", &naive), ("culling", &culling)] {
            assert_eq!(grey_pixels(image), 0, "{name} with the wireframe off");
        }
        let on = shoot_shapes(ChunkDrawing::NaiveMesh, Wireframe::On);
        assert_eq!(grey_pixels(&on), 0, "the visible edges are black, not grey");
    }

    #[test]
    fn with_the_x_ray_cubes_and_the_naive_mesh_give_the_same_picture_and_the_culling_mesh_less_grey()
     {
        let [cubes, naive, culling] = shapes_in_the_unmerged_modes(Wireframe::XRay);

        // Cubes and the naive mesh draw every face of every block, so their
        // hidden edges are the same.
        assert_same_picture("cubes and naive", &cubes, &naive);

        // The culling mesh leaves out the faces between blocks and across the
        // chunk border: those edges are not drawn.
        let (cubes_grey, naive_grey, culling_grey) = (
            grey_pixels(&cubes),
            grey_pixels(&naive),
            grey_pixels(&culling),
        );
        // Measured on the default adapter: 6 356 grey pixels for the cubes and the
        // naive mesh, 4 799 for the culling mesh. The bounds leave room for
        // another adapter's rounding of the soft edge.
        assert!(
            naive_grey > 200,
            "the naive mesh shows only {naive_grey} grey pixels"
        );
        assert!(
            culling_grey < naive_grey && culling_grey * 10 < naive_grey * 9,
            "{culling_grey} grey pixels of the culling mesh, {naive_grey} of the naive one"
        );
        assert!(
            cubes_grey.abs_diff(naive_grey) * 20 <= naive_grey,
            "{cubes_grey} grey pixels of the cubes, {naive_grey} of the naive mesh"
        );
    }

    #[test]
    fn a_world_with_no_chunks_has_no_borders_even_when_asked() {
        let image = shoot(
            Ticker::default(),
            &Screenshot {
                chunk_borders: true,
                ..spec(0, 30)
            },
        )
        .unwrap();
        assert_eq!(image.pixel(2, 1), [0, 0, 0, 255]);
    }

    #[test]
    fn zero_ticks_show_the_game_as_it_starts() {
        let image = shoot(Ticker::default(), &spec(0, 30)).unwrap();
        assert_eq!(image.pixel(0, 0), [0, 0, 0, 255]);
    }

    #[test]
    fn a_zero_side_is_a_size_error() {
        for (width, height) in [(0, 3), (5, 0), (0, 0)] {
            let spec = Screenshot {
                width,
                height,
                ..spec(1, 30)
            };
            match shoot(Ticker::default(), &spec) {
                Err(ScreenshotError::Size {
                    width: w,
                    height: h,
                    max,
                }) => {
                    assert_eq!((w, h), (width, height));
                    assert!(max > 0);
                }
                other => panic!("{width}x{height}: expected Size, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_side_over_the_device_limit_is_a_size_error() {
        let spec = Screenshot {
            width: u32::MAX,
            ..spec(1, 30)
        };
        assert!(matches!(
            shoot(Ticker::default(), &spec),
            Err(ScreenshotError::Size { .. })
        ));
    }

    #[test]
    fn a_refused_init_is_a_setup_error() {
        assert!(matches!(
            shoot(Failing, &spec(1, 30)),
            Err(ScreenshotError::Setup(SetupError::DuplicateName(_)))
        ));
    }

    /// The options of a game of the hosting fixture with a textured block, seen
    /// from in front of the row its ticks write. No terrain: what a tick can
    /// write in a streamed world depends on when its chunks arrive.
    fn hosted_options(extra: &[(&str, &str)]) -> crate::Options {
        let texture = texture_def("fixture:x", 4, |x, _| {
            if x < 2 { [200, 40, 40] } else { [40, 200, 40] }
        });
        let textures = format!("fixture:x={}", hex(&texture.png));
        let pairs = [
            ("blocks", "fixture:a@fixture:x"),
            ("textures", textures.as_str()),
            ("camera", "4,1.5,5"),
        ];
        pairs
            .iter()
            .chain(extra)
            .fold(crate::Options::new(), |options, (name, text)| {
                options.with(name, text)
            })
    }

    #[test]
    fn a_hosted_screenshot_is_the_linked_one() {
        let picture = Screenshot {
            width: 96,
            height: 64,
            ..spec(8, 30)
        };
        let linked = shoot(fixture::create(&hosted_options(&[])), &picture).unwrap();
        let game = crate::ModuleGame::new(module(), hosted_options(&[])).unwrap();
        let hosted = shoot(game, &picture).unwrap();
        assert_eq!(hosted, linked);
        // The blocks, not the clear color alone.
        assert!(drawn_pixels(&hosted) > 300);
    }

    #[test]
    fn a_screenshot_of_a_game_that_asks_for_a_sky_shows_it_linked_and_hosted() {
        let picture = Screenshot {
            width: 96,
            height: 64,
            ..spec(8, 30)
        };
        let shot = |extra: &[(&str, &str)]| {
            let options = hosted_options(extra);
            let linked = shoot(fixture::create(&options), &picture).unwrap();
            let game = crate::ModuleGame::new(module(), options).unwrap();
            assert_eq!(shoot(game, &picture).unwrap(), linked, "{extra:?}");
            linked
        };
        let without = shot(&[]);
        let with = shot(&[("sky", "1")]);
        // Most of the picture is around the row of blocks.
        assert!(compare(&without, &with, 8).1 > 96 * 64 / 2);
    }

    #[test]
    fn a_screenshot_drifts_the_clouds_with_the_wind_of_its_ticks() {
        let shot = |wind: &str| {
            let values = format!(
                "sky.amount=1,sky.cloud_cover=0.5,sky.cloud_height=100,sky.cloud_size=50,\
                 sky.wind_x={wind}"
            );
            let picture = Screenshot {
                width: 96,
                height: 64,
                values: values.parse().unwrap(),
                ..spec(8, 30)
            };
            shoot(Cubed, &picture).unwrap()
        };
        // 100 m/s over 8 ticks is more than half a cell.
        assert!(compare(&shot("0"), &shot("100"), 8).1 > 100);
    }

    #[test]
    fn a_screenshot_of_a_module_that_fails_is_an_error() {
        for entry in ["init", "tick", "present"] {
            let options = hosted_options(&[("panic", entry)]);
            let game = crate::ModuleGame::new(module(), options).unwrap();
            let error = shoot(game, &spec(2, 30)).expect_err(entry);
            assert!(
                matches!(error, ScreenshotError::Fault(GameFault::Panic(_))),
                "{entry}: {error:?}"
            );
        }
    }

    #[test]
    fn a_screenshot_of_a_stage_that_fails_is_an_error_linked_and_hosted() {
        // The world is loaded whole for the picture, which must still end.
        let options = || {
            hosted_options(&[
                ("terrain", "1"),
                ("view", "0:7:0:4"),
                ("ball", "1"),
                ("ball_block", "unknown"),
            ])
        };
        let hosted = crate::ModuleGame::new(module(), options()).unwrap();
        for result in [
            shoot(hosted, &spec(2, 30)),
            shoot(fixture::create(&options()), &spec(2, 30)),
        ] {
            let error = result.expect_err("the stage fails");
            let said = error.to_string();
            assert!(
                matches!(&error, ScreenshotError::Fault(GameFault::Stage { stage, .. })
                    if stage == "fixture:ball"),
                "{said}"
            );
            // A linked game has no module to blame.
            assert!(said.starts_with("the game failed: the stage"), "{said}");
        }
    }

    #[test]
    fn the_game_status_is_drawn_on_the_panel_alone() {
        let failed = Screenshot {
            game_status: Some(GameStatus::Failed("error[E0308]".to_owned())),
            ..panel_spec(true)
        };
        let shown = shoot(Cubed, &failed).unwrap();
        assert_ne!(shown, shoot(Cubed, &panel_spec(true)).unwrap());
        let hidden = Screenshot {
            debug_panel: false,
            ..failed
        };
        assert_eq!(
            shoot(Cubed, &hidden).unwrap(),
            shoot(Cubed, &panel_spec(false)).unwrap()
        );
    }

    #[test]
    fn pixel_reads_row_major_from_the_top() {
        let image = Image {
            width: 2,
            height: 2,
            rgba: (0..16).collect(),
        };
        assert_eq!(image.pixel(0, 0), [0, 1, 2, 3]);
        assert_eq!(image.pixel(1, 0), [4, 5, 6, 7]);
        assert_eq!(image.pixel(0, 1), [8, 9, 10, 11]);
        assert_eq!(image.pixel(1, 1), [12, 13, 14, 15]);
    }

    #[test]
    #[should_panic(expected = "outside a 2x2 image")]
    fn pixel_outside_the_image_panics() {
        let image = Image {
            width: 2,
            height: 2,
            rgba: vec![0; 16],
        };
        let _ = image.pixel(2, 0);
    }

    #[test]
    fn to_png_decodes_back_to_the_same_size_and_pixels() {
        // Distinct values in every byte, so a swapped channel or row shows.
        let (width, height) = (7_u32, 5_u32);
        let rgba: Vec<u8> = (0..width * height * 4)
            .map(|i| (i * 7 % 251) as u8)
            .collect();
        let image = Image {
            width,
            height,
            rgba,
        };
        let bytes = image.to_png().unwrap();

        let mut reader = png::Decoder::new(io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut decoded).unwrap();
        assert_eq!((info.width, info.height), (width, height));
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert_eq!(info.bit_depth, png::BitDepth::Eight);
        assert_eq!(&decoded[..info.buffer_size()], &image.rgba[..]);
    }

    /// Lays a floor of a color that is neither of the debug view's and, with
    /// `moving`, drops a box onto it every tick from the same place.
    struct Dropper {
        moving: bool,
    }

    impl Game for Dropper {
        fn init(&mut self, setup: &mut crate::Setup) -> Result<(), SetupError> {
            let mut block = crate::BlockDef::new("test:floor");
            block.color = Color::from_srgb(0.0, 0.0, 1.0);
            setup.block(&block)?;
            Ok(())
        }

        fn tick(&mut self, _input: &TickInput, world: &mut crate::World) {
            // The one block declared has the id after air's.
            let floor = crate::BlockId::new(1);
            let edits: Vec<_> = (0..5)
                .flat_map(|x| (0..5).map(move |z| (crate::WorldPos::new(x, 0, z), floor)))
                .collect();
            world.set_blocks(&edits).expect("loaded everywhere");
            if self.moving {
                world.move_box(&crate::BoxMove {
                    position: crate::math::Vec3::new(2.5, 1.5, 2.5),
                    size: crate::math::Vec3::new(0.6, 1.8, 0.6),
                    motion: crate::math::Vec3::new(0.0, -1.0, 0.0),
                });
            }
        }

        fn present(&self, _: &crate::PresentInput, frame: &mut Frame) {
            frame.camera = crate::Camera::look_at(
                crate::math::Vec3::new(2.5, 4.0, 7.0),
                crate::math::Vec3::new(2.5, 1.5, 2.5),
            );
        }
    }

    #[test]
    fn the_collision_boxes_are_in_the_picture_only_when_asked_for() {
        let spec = |collision_boxes| Screenshot {
            width: 128,
            height: 128,
            collision_boxes,
            ..spec(2, 30)
        };
        // Lines are one pixel of the exact color, with no blending: yellow is
        // linear (1, 0.8, 0), sRGB (255, 231, 0).
        let count = |image: &Image, color: [u8; 3]| {
            image
                .rgba
                .chunks_exact(4)
                .filter(|p| p[..3].iter().zip(color).all(|(a, b)| a.abs_diff(b) <= 2))
                .count()
        };
        let (yellow, red) = ([255, 231, 0], [255, 0, 0]);

        let on = shoot(Dropper { moving: true }, &spec(true)).unwrap();
        let off = shoot(Dropper { moving: true }, &spec(false)).unwrap();
        let without = shoot(Dropper { moving: false }, &spec(false)).unwrap();
        assert!(count(&on, yellow) > 20, "{} yellow", count(&on, yellow));
        assert!(count(&on, red) > 10, "{} red", count(&on, red));
        assert_eq!(count(&off, yellow) + count(&off, red), 0);
        assert_eq!(off, without);
    }
}
