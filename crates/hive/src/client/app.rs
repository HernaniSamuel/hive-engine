//! The winit application: window events in, frames out.
//!
//! It also owns the debug panel's input: while the panel is shown every event
//! goes to egui first, and what egui takes does not reach the game (see
//! [`super::debug`] for the rules), and the mouse capture: it applies what
//! [`CursorCapture`] decides to the window and sends mouse motion to the game
//! only while the cursor is captured.
//!
//! A benchmark ([`super::benchmark`]) is the same loop with vsync off, the
//! panel shown only if it asks, and no input to the game or the panel;
//! [`BenchmarkRun`] says when it ends.
//!
//! It has [`Audio`] listen to the microphone before the ticks of each frame,
//! gives it the camera after `present`, opens its output when the renderer is
//! ready (on the web, at a key or mouse press) and pauses it while the loop is
//! asleep or hidden.
//!
//! With a save it has [`Saving`] write it after the ticks of each frame, when
//! the loop falls asleep or the window is hidden, and when the loop ends.
//!
//! With a hosted game it follows the updates of its module at the start of a
//! frame ([`Modules`](super::modules::Modules)).
//!
//! With hot reload on it watches the files of the shaders and of the game's
//! textures, and hands a saved one to the renderer before the next frame.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Once};
use std::time::Duration;

use hive_assets::{SoundClip, TextureArray};
use hive_audio::AudioSettings;
use hive_diagnostics::{Metrics, Settings, Stopwatch};
use hive_platform::IS_WEB;
use hive_platform::clipboard::Clipboard;
use hive_platform::time::Instant;
use hive_platform::watch::{FileWatcher, read_bytes, read_to_string};
use hive_platform::window::winit::application::ApplicationHandler;
use hive_platform::window::winit::dpi::{PhysicalPosition, PhysicalSize};
use hive_platform::window::winit::event::{
    DeviceEvent, DeviceId, ElementState, MouseButton, StartCause, WindowEvent,
};
use hive_platform::window::winit::event_loop::{ActiveEventLoop, ControlFlow};
use hive_platform::window::winit::keyboard::{KeyCode, PhysicalKey};
use hive_platform::window::winit::window::{CursorGrabMode, CursorIcon, Window, WindowId};
use hive_platform::window::{
    block_on, pointer_lock_lost, show_fatal_error, spawn, window_attributes,
};
use hive_render::egui::{self, ViewportId};
use hive_render::{
    CubeInstance, Presented, RenderError, RenderSettings, Renderer, SHADER_FILES, SceneBox,
};

use super::audio::Audio;
use super::benchmark::BenchmarkRun;
use super::bodies::{PhysicsSettings, outline_boxes};
use super::buttons::{button_from_key, button_from_mouse};
use super::capture::{CursorCapture, Grab, hidden_from_egui};
use super::chunks::{CHANGE_TIME_PER_FRAME, ChunkCache};
use super::debug::{
    DebugPanel, Failed, FrameTimer, Shown, is_toggle_key, key_to_egui, key_to_game, mouse_to_game,
    record_chunks_generated, record_job_threads, record_message_time, record_worldgen_time,
    touches_panel,
};
use super::drawing::{self, ChunkSettings, WorldKind};
use super::edits;
use super::history::FrameSettings;
use super::jobs::JobSettings;
use super::modules::Hosting;
use super::panel::{
    Action, Copied, Drawn, JOBS, PRESENT, RENDER, ReloadFailures, SAVE, SIM, SavePanel,
};
use super::saving::{SaveSettings, Saving};
use super::scene::scene_of;
use super::sky::{CloudDrift, SkySettings};
use super::state_text;
use super::stats::FrameStats;
use super::textures;
use super::tuning::{Tuning, ValueState};
use super::values::State;
use super::{RunError, SendEvent, UserEvent, Values};
use crate::math::Vec2;
use crate::{Frame, Program, Runner, TextureDef, TickRate};

/// How long a window that reports itself as hidden waits between frames, when
/// the platform sends no `Occluded` event (Windows, Wayland) and only the
/// surface knows. Long enough to cost nothing, short enough that the picture
/// is back within a blink of the window being shown again.
const HIDDEN_FRAME_INTERVAL: Duration = Duration::from_millis(100);

/// The time of a frame given to background jobs where there are no threads
/// (the web): about a quarter of a 60 Hz frame, set by the M7 plan.
const JOBS_BUDGET: Duration = Duration::from_millis(4);

/// What the user sees when the browser cannot give a GPU (ADR 0002).
const NO_WEBGPU: &str = "WebGPU is not available in this browser. HIVE needs a browser with \
                         WebGPU turned on, such as a current Chrome, Edge, Firefox or Safari.";

/// Whether files are watched for hot reload: when asked for, except on the web,
/// which has none (and would get a warning per file).
fn watches_files(hot_reload: bool, web: bool) -> bool {
    hot_reload && !web
}

/// Whether the file at `path` can be watched. One that does not exist (the
/// program runs on a machine without the source tree) is logged, naming the
/// `kind` and `name` of what it is the source of.
fn watchable(kind: &str, name: &str, path: &str) -> bool {
    let exists = Path::new(path).is_file();
    if !exists {
        log::warn!("{kind} {name}: {path} does not exist, so it is not reloaded when saved");
    }
    exists
}

/// Whether `event` is the user pressing a key or a mouse button.
fn is_press(event: &WindowEvent) -> bool {
    match event {
        WindowEvent::KeyboardInput {
            event,
            is_synthetic: false,
            ..
        } => event.state == ElementState::Pressed,
        WindowEvent::MouseInput { state, .. } => *state == ElementState::Pressed,
        _ => false,
    }
}

/// Whether `event` is the user's keyboard, mouse or touch, which a measured
/// run drops: a pointer over a shown panel would change what it costs.
fn is_users_input(event: &WindowEvent) -> bool {
    matches!(
        event,
        WindowEvent::KeyboardInput { .. } | WindowEvent::MouseInput { .. }
    ) || hidden_from_egui(event)
}

/// A shader whose file is watched.
#[derive(Clone, Copy)]
struct WatchedShader {
    name: &'static str,
    path: &'static str,
}

/// The shader files being watched for hot reload.
struct ShaderWatch {
    watcher: FileWatcher,
    /// The shader behind each index of `watcher`: the files of
    /// `SHADER_FILES` that existed at startup, in that order.
    files: Vec<WatchedShader>,
}

impl ShaderWatch {
    /// Watches the shader files that exist ([`watchable`]); with no file left
    /// there is nothing to watch. A build that names no file (a release one)
    /// is logged, since hot reload was asked for.
    fn new() -> Option<Self> {
        if SHADER_FILES.iter().all(|file| file.path.is_none()) {
            log::warn!("this build names no shader files, so none is reloaded when saved");
            return None;
        }
        let files: Vec<WatchedShader> = SHADER_FILES
            .iter()
            .filter_map(|file| {
                let (name, path) = (file.name, file.path?);
                watchable("shader", name, path).then_some(WatchedShader { name, path })
            })
            .collect();
        if files.is_empty() {
            return None;
        }
        Some(Self {
            watcher: FileWatcher::new(files.iter().map(|file| file.path)),
            files,
        })
    }
}

/// A texture whose file is watched.
struct TextureFile {
    /// Its layer in the array, which is its `TextureId`'s index.
    layer: usize,
    name: String,
    path: String,
}

/// The texture files being watched for hot reload.
struct TextureWatch {
    watcher: FileWatcher,
    /// The texture behind each index of `watcher`.
    files: Vec<TextureFile>,
}

impl TextureWatch {
    /// Watches the files of the textures in `defs` that have a path to a file
    /// that exists ([`watchable`]); with none there is nothing to watch.
    fn new(defs: &[TextureDef]) -> Option<Self> {
        let files: Vec<TextureFile> = defs
            .iter()
            .enumerate()
            .filter_map(|(layer, def)| {
                let path = def.path.as_ref()?;
                watchable("texture", &def.name, path).then(|| TextureFile {
                    layer,
                    name: def.name.clone(),
                    path: path.clone(),
                })
            })
            .collect();
        if files.is_empty() {
            return None;
        }
        Some(Self {
            watcher: FileWatcher::new(files.iter().map(|file| &file.path)),
            files,
        })
    }

    /// Puts in `array` the pictures of the files saved since the last call, and
    /// says whether it changed. `now` is as for [`FileWatcher::poll`].
    ///
    /// Each outcome is logged. A file that cannot be read or used leaves its
    /// layer as it was and is kept in `failures` until it loads.
    fn reload(
        &mut self,
        now: Instant,
        array: &mut TextureArray,
        failures: &mut ReloadFailures,
    ) -> bool {
        let mut changed = false;
        for index in self.watcher.poll(now) {
            let file = &self.files[index];
            let result = read_bytes(&file.path)
                .map_err(|error| format!("cannot read {}: {error}", file.path))
                .and_then(|png| {
                    textures::reload(array, file.layer, &png).map_err(|error| error.to_string())
                });
            match result {
                Ok(()) => {
                    log::info!("texture {} reloaded", file.name);
                    failures.succeed(&file.name);
                    changed = true;
                }
                Err(message) => {
                    log::error!("texture {} not reloaded: {message}", file.name);
                    failures.fail(&file.name, message);
                }
            }
        }
        changed
    }
}

/// The game's asset files, decoded before the loop starts.
pub(super) struct Assets {
    pub(super) textures: TextureArray,
    /// By the index of their [`SoundId`](crate::SoundId).
    pub(super) sounds: Vec<SoundClip>,
}

/// The state of the app loop. Created before the event loop runs; the window
/// and the renderer arrive later, from `resumed` and a user event.
pub(super) struct App<P: Program> {
    runner: Runner<P>,
    title: String,
    send: SendEvent,
    /// Where a fatal error goes for `run` to return it (native).
    failure: Rc<RefCell<Option<RunError>>>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    /// The game's textures, decoded before the loop started and handed to the
    /// renderer when it arrives.
    textures: TextureArray,
    frame: Frame,
    /// The frame's cubes as the renderer takes them, kept between frames to
    /// reuse the allocation.
    instances: Vec<CubeInstance>,
    /// The world's chunks as cubes or meshes, rebuilt when a chunk or a
    /// neighbour it reads changes.
    chunk_cache: ChunkCache,
    /// The window's size in physical pixels, as of the last event.
    size: PhysicalSize<u32>,
    /// Winit reported `Occluded(true)`.
    occluded: bool,
    /// The loop has no size to draw to or no window to show: it asks for no
    /// redraws and the simulation does not advance.
    asleep: bool,
    /// The surface reported itself as not visible; frames run slowly.
    hidden: bool,
    /// When the loop next wakes, while `hidden`.
    next_hidden_frame: Option<Instant>,
    last_frame: Instant,
    stats: FrameStats,
    /// What the loop and the renderer measured over the last second; the
    /// debug panel shows it.
    metrics: Metrics,
    /// The loop's own metrics: `frame`, `frame.work`, `sim.ticks`.
    timer: FrameTimer,
    /// The debug panel's egui context; its input state is `egui_state`.
    panel: DebugPanel,
    /// Feeds window events to `panel`'s context. Made with the window.
    egui_state: Option<egui_winit::State>,
    /// The renderer's settings, which the panel edits and the app applies.
    render_settings: RenderSettings,
    /// How the chunks are drawn, which the panel edits and the cache reads.
    chunk_settings: ChunkSettings,
    /// The values given at the start, until a tick has told what the world can
    /// draw and they were held against it.
    unchecked: Option<Values>,
    /// Whether collision boxes are drawn, which the panel edits.
    physics_settings: PhysicsSettings,
    /// Whether the web's workers take jobs, which the panel edits on the web.
    job_settings: JobSettings,
    /// The boxes outlined in the frame, kept for their allocation.
    boxes: Vec<SceneBox>,
    /// The frame budget, which the panel edits and its graph is held against.
    frame_settings: FrameSettings,
    /// The game's sounds and the output that plays them.
    audio: Audio,
    /// The settings of sound, which the panel edits and `audio` reads.
    audio_settings: AudioSettings,
    sky_settings: SkySettings,
    clouds: CloudDrift,
    /// What the game asks of those settings and of the save's, and what the
    /// player holds of them.
    tuning: Tuning,
    /// Whether the mouse is captured for mouse look (see [`super::capture`]).
    capture: CursorCapture,
    /// The shader files watched for hot reload; `None` when it is off.
    shader_watch: Option<ShaderWatch>,
    /// The shaders whose last reload failed, for the panel.
    shader_errors: ReloadFailures,
    /// The texture files watched for hot reload; `None` when it is off or the
    /// game gave no file to watch.
    texture_watch: Option<TextureWatch>,
    /// The textures whose last reload failed, for the panel.
    texture_errors: ReloadFailures,
    /// The benchmark this run is, if it is one; `benchmark` reads its report
    /// after the loop.
    benchmark: Option<Rc<RefCell<BenchmarkRun>>>,
    /// The game's save; `None` when it names none.
    saving: Option<Saving>,
    /// What the launcher says it opened ([`Config::start`](super::Config::start)),
    /// for the copied text.
    start: String,
    /// The system's clipboard, and the text it was last given until it says how
    /// that went: a failure sends it to the log.
    clipboard: Clipboard,
    copying: Option<String>,
    /// The modules of a hosted game; `None` for a linked one.
    hosting: Option<Hosting<P>>,
    /// For the log of the fault of a linked game, which never ends: it has no
    /// other module.
    fault_log: Once,
}

impl<P: Program> App<P> {
    pub(super) fn new(
        runner: Runner<P>,
        assets: Assets,
        title: String,
        send: SendEvent,
        failure: Rc<RefCell<Option<RunError>>>,
        tick_rate: TickRate,
        hot_reload: bool,
    ) -> Self {
        let now = Instant::now();
        let mut chunk_cache = ChunkCache::new(runner.world().inner().registry(), runner.jobs());
        chunk_cache.limit_change_time(CHANGE_TIME_PER_FRAME);
        let watching = watches_files(hot_reload, IS_WEB);
        let texture_watch = watching
            .then(|| TextureWatch::new(runner.textures()))
            .flatten();
        Self {
            runner,
            title,
            send,
            failure,
            window: None,
            renderer: None,
            textures: assets.textures,
            frame: Frame::default(),
            instances: Vec::new(),
            chunk_cache,
            size: PhysicalSize::new(0, 0),
            occluded: false,
            asleep: false,
            hidden: false,
            next_hidden_frame: None,
            last_frame: now,
            stats: FrameStats::new(now),
            metrics: Metrics::new(),
            timer: FrameTimer::new(),
            panel: DebugPanel::new(tick_rate),
            egui_state: None,
            render_settings: RenderSettings::default(),
            chunk_settings: ChunkSettings::default(),
            unchecked: None,
            physics_settings: PhysicsSettings::default(),
            job_settings: JobSettings::default(),
            boxes: Vec::new(),
            frame_settings: FrameSettings::default(),
            audio: Audio::new(assets.sounds),
            audio_settings: AudioSettings::default(),
            sky_settings: SkySettings::default(),
            clouds: CloudDrift::default(),
            tuning: Tuning::default(),
            capture: CursorCapture::new(),
            shader_watch: watching.then(ShaderWatch::new).flatten(),
            shader_errors: ReloadFailures::default(),
            texture_watch,
            texture_errors: ReloadFailures::default(),
            benchmark: None,
            saving: None,
            start: String::new(),
            clipboard: Clipboard::default(),
            copying: None,
            hosting: None,
            fault_log: Once::new(),
        }
    }

    /// Makes the loop take the modules of `hosting`, before the loop starts.
    pub(super) fn host(&mut self, hosting: Hosting<P>) {
        self.hosting = Some(hosting);
    }

    /// Makes this run a benchmark, before the loop starts: vsync off, the
    /// panel shown or not, the culling, drawing of chunks and web workers as
    /// the benchmark says, and no sound output.
    pub(super) fn measure(&mut self, run: Rc<RefCell<BenchmarkRun>>) {
        run.borrow().set_render_settings(&mut self.render_settings);
        self.chunk_settings = run.borrow().chunk_settings();
        self.job_settings = run.borrow().job_settings();
        self.panel.set_visible(run.borrow().panel());
        self.audio.disable();
        self.benchmark = Some(run);
    }

    /// Takes what the launcher says it opened, before the loop starts.
    pub(super) fn opened_as(&mut self, start: String) {
        self.start = start;
    }

    /// Makes the loop write `saving`, before the loop starts.
    pub(super) fn keep(&mut self, saving: Saving) {
        self.saving = Some(saving);
    }

    /// Sets `values` before the first tick, over what [`measure`](Self::measure)
    /// set and over the parameters a save restored: call it after that and
    /// [`keep`](Self::keep).
    ///
    /// # Errors
    ///
    /// What is wrong with one of them ([`Tuning::set`]). Whether the world
    /// offers the drawing given is known later
    /// ([`check_values`](Self::check_values)).
    pub(super) fn set_values(&mut self, values: &Values) -> Result<(), String> {
        self.unchecked = Some(values.clone());
        self.every_group(|tuning, groups, runner| tuning.set(values, groups, runner))
    }

    /// Calls `write` with every settings struct itself, shown on the panel or
    /// not.
    fn every_group<T>(
        &mut self,
        write: impl FnOnce(&Tuning, &mut [&mut dyn Settings], &mut Runner<P>) -> T,
    ) -> T {
        // Without a save the interval is still a name, and does nothing.
        let mut unsaved = SaveSettings::default();
        let save = self
            .saving
            .as_mut()
            .map_or(&mut unsaved, |saving| &mut saving.settings);
        write(
            &self.tuning,
            &mut [
                &mut self.render_settings,
                &mut self.chunk_settings,
                &mut self.frame_settings,
                &mut self.physics_settings,
                &mut self.audio_settings,
                &mut self.sky_settings,
                // Also on desktop, where the panel does not show it.
                &mut self.job_settings,
                save,
            ],
            &mut self.runner,
        )
    }

    /// Carries out what was pressed on the panel, which is then due again, to
    /// show what became of it. `now` is when it was pressed.
    fn act(&mut self, action: Action, now: Instant) {
        match action {
            Action::Reset(reset) => {
                let before = self.states_of_every_group();
                self.every_group(|tuning, groups, runner| tuning.reset(reset, groups, runner));
                let after = self.states_of_every_group();
                let params = self.runner.simulation().params();
                let step = edits::differences(&before, &after, params);
                self.panel.edits().reset(step);
            }
            Action::Undo => {
                for edit in self.panel.edits().undo().unwrap_or_default() {
                    self.write(&edit.name, edit.before);
                }
            }
            Action::Redo => {
                for edit in self.panel.edits().redo().unwrap_or_default() {
                    self.write(&edit.name, edit.after);
                }
            }
            Action::Switch => {
                let states = self.states_of_every_group();
                let left = edits::named(&states, self.runner.simulation().params());
                let readings = self.timer.readings();
                for (name, state) in self.panel.sets().switch(left, readings, now) {
                    self.write(&name, state);
                }
            }
            Action::Drop => self.panel.sets().drop_other(),
            Action::Copy => {
                let text = self.state_text();
                self.clipboard.copy(text.clone());
                self.copying = Some(text);
            }
        }
        self.panel.touch();
    }

    /// The state of the panel as text ([`state_text`](super::state_text)).
    fn state_text(&mut self) -> String {
        let states = self.states_of_every_group();
        let values = edits::named(&states, self.runner.simulation().params());
        // The panel has run by the time its button is pressed.
        let drawn = self.panel.shown().unwrap_or(Drawn {
            readings: self.timer.readings(),
            tick: self.runner.tick(),
            picked: None,
        });
        state_text::text(&state_text::Report {
            debug: cfg!(debug_assertions),
            web: IS_WEB,
            size: (self.size.width, self.size.height),
            scale: self.panel.context().pixels_per_point(),
            start: &self.start,
            tick: drawn.tick,
            tick_rate: self.panel.tick_rate(),
            camera: self.frame.camera,
            values: &values,
            other: self.panel.compared_sets().parked(),
            readings: drawn.readings,
            picked: drawn.picked,
        })
    }

    /// Asks the clipboard how the last copy went, and follows the answer if it
    /// has come.
    fn poll_clipboard(&mut self, now: Instant) {
        if let Some(answer) = self.clipboard.poll() {
            self.copy_answered(answer, now);
        }
    }

    /// Has the panel say how a copy went; a failed one's text goes to the log.
    fn copy_answered(&mut self, answer: Result<(), String>, now: Instant) {
        let Some(text) = self.copying.take() else {
            return;
        };
        let how = match answer {
            Ok(()) => Copied::Clipboard,
            Err(reason) => {
                log::warn!("cannot copy to the clipboard: {reason}\n{text}");
                Copied::Log
            }
        };
        self.panel.copied(how, now);
    }

    /// The state of every value, of the structs the panel does not show too.
    fn states_of_every_group(&mut self) -> Vec<ValueState> {
        let mut states = Vec::new();
        self.every_group(|tuning, groups, runner| {
            tuning.read_structs(groups, runner, &mut states);
        });
        states
    }

    /// Writes `state` into the value called `name`.
    fn write(&mut self, name: &str, state: State) {
        self.every_group(|tuning, groups, runner| tuning.write(name, state, groups, runner));
    }

    /// Holds the values given at the start against what the world can draw, in
    /// the first frame that ran a tick, `ticks` being how many this one did.
    ///
    /// # Errors
    ///
    /// What [`drawing::check_given`] says.
    fn check_values(&mut self, ticks: u32) -> Result<(), String> {
        if ticks == 0 {
            return Ok(());
        }
        self.unchecked.take().map_or(Ok(()), |values| {
            drawing::check_given(&values, WorldKind::of(self.runner.world()))
        })
    }

    /// Tells the sound and the save whether the game is in sight, after the
    /// loop fell asleep, woke, or found its window hidden or shown.
    fn follow_sight(&mut self) {
        self.audio.set_awake(!self.asleep && !self.hidden);
        if let Some(saving) = &mut self.saving {
            saving.activity(self.asleep, self.hidden, Instant::now(), &mut self.runner);
        }
    }

    /// Tells a benchmark, if this is one, the window's state after a change,
    /// and ends the loop if that spoils it.
    fn check_benchmark_window(&mut self, event_loop: &ActiveEventLoop) {
        let Some(run) = &self.benchmark else {
            return;
        };
        let hidden = self.occluded || self.hidden;
        let size = (self.size.width, self.size.height);
        let result = run.borrow().window_changed(size, hidden);
        if let Err(error) = result {
            let message = error.to_string();
            self.fail(event_loop, error, &message);
        }
    }

    /// Reloads the shaders whose files were saved since the last frame, if
    /// hot reload is on and the renderer exists.
    ///
    /// Each outcome is logged, and a failure is kept for the panel until that
    /// shader loads again. The reload runs to the end here
    /// (`hive_platform::window::block_on`): wgpu's error scopes belong to the
    /// thread that pushes them, and this keeps the push and the pop on this one.
    fn reload_shaders(&mut self) {
        let (Some(watch), Some(renderer)) = (&mut self.shader_watch, &mut self.renderer) else {
            return;
        };
        for index in watch.watcher.poll(Instant::now()) {
            let file = watch.files[index];
            let source = match read_to_string(file.path) {
                Ok(source) => source,
                Err(error) => {
                    let message = format!("cannot read {}: {error}", file.path);
                    log::error!("shader {}: {message}", file.name);
                    self.shader_errors.fail(file.name, message);
                    continue;
                }
            };
            let Some(result) = block_on(renderer.reload_shader(file.name, &source)) else {
                continue;
            };
            match result {
                Ok(()) => {
                    log::info!("shader {} reloaded", file.name);
                    self.shader_errors.succeed(file.name);
                }
                Err(error) => {
                    log::error!("shader {} not reloaded: {error}", file.name);
                    self.shader_errors.fail(file.name, error.to_string());
                }
            }
        }
    }

    /// Uploads the textures again if a file of one was saved since the last
    /// frame and could be used, if hot reload is on and the renderer exists.
    fn reload_textures(&mut self) {
        let (Some(watch), Some(renderer)) = (&mut self.texture_watch, &mut self.renderer) else {
            return;
        };
        if watch.reload(Instant::now(), &mut self.textures, &mut self.texture_errors) {
            renderer.set_block_textures(&self.textures);
        }
    }

    /// Follows what arrived about a hosted game's module, between two ticks,
    /// as a swap must be, and says whether it swapped one.
    fn take_modules(&mut self, now: Instant) -> bool {
        self.hosting.as_mut().is_some_and(|hosting| {
            hosting.modules.take(
                now,
                (hosting.hosted)(&mut self.runner),
                &mut self.textures,
                &mut self.audio,
                self.renderer.as_mut(),
            )
        })
    }

    /// Ends the loop with `error`, shown to the user, to be returned by `run`.
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: RunError, message: &str) {
        show_fatal_error(message);
        *self.failure.borrow_mut() = Some(error);
        event_loop.exit();
    }

    /// Follows a new size in physical pixels.
    fn resize(&mut self, size: PhysicalSize<u32>) {
        self.size = size;
        if let Some(renderer) = &mut self.renderer {
            renderer.resize(size.width, size.height);
        }
        self.refresh_sleep();
    }

    /// Puts the loop to sleep or wakes it, from the size and `occluded`.
    ///
    /// Waking resets the last-frame instant, so the time spent asleep is not
    /// handed to the clock, and asks for the first redraw.
    fn refresh_sleep(&mut self) {
        let asleep = self.size.width == 0 || self.size.height == 0 || self.occluded;
        let woke = self.asleep && !asleep;
        self.asleep = asleep;
        if asleep {
            self.hidden = false;
            self.next_hidden_frame = None;
            // The time asleep is not a frame time.
            self.timer.forget();
        }
        self.follow_sight();
        if woke {
            self.last_frame = Instant::now();
            self.request_redraw();
        }
    }

    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// Opens the metrics' frame that starts at `now`.
    fn begin_frame(&mut self, now: Instant) {
        self.timer.begin(&mut self.metrics, now);
        // The workers' messages arrive between frames, so their time is that
        // of the frame after them.
        record_message_time(&mut self.metrics, self.runner.jobs().take_message_time());
        record_job_threads(&mut self.metrics, self.runner.jobs().threads());
    }

    /// Runs the ticks that `elapsed` owes, measures them and returns how
    /// many there were.
    fn tick(&mut self, elapsed: Duration) -> u32 {
        let stopwatch = Stopwatch::start();
        let generated = self.runner.world().chunks_generated();
        let job_time = self.runner.world().job_time();
        let ticks = self.runner.frame(elapsed);
        // At high frame rates most frames run no tick, and a zero for each
        // would drag the mean of `sim` down to nothing.
        if ticks > 0 {
            self.metrics.record(SIM, stopwatch.elapsed());
        }
        let total = self.runner.world().chunks_generated();
        record_chunks_generated(&mut self.metrics, generated, total);
        record_worldgen_time(&mut self.metrics, job_time, self.runner.world().job_time());
        ticks
    }

    /// Writes the game's values and the player's into the settings structs, so
    /// that they are in force with the panel hidden too. Returns the
    /// renderer's settings from before, which tell whether to apply them.
    fn settle(&mut self) -> RenderSettings {
        let before = self.render_settings;
        self.tuning.follow(self.runner.world(), self.runner.alpha());
        // Before the panel and the cache read the settings.
        self.chunk_settings
            .offer(WorldKind::of(self.runner.world()));
        // Every group the panel shows, so that a setting placed later in any
        // of them needs nothing here. But `jobs`, which holds no `Setting`.
        self.tuning.settle(&mut [
            &mut self.render_settings,
            &mut self.chunk_settings,
            &mut self.frame_settings,
            &mut self.physics_settings,
            &mut self.audio_settings,
            &mut self.sky_settings,
        ]);
        if let Some(saving) = &mut self.saving {
            self.tuning.settle(&mut [&mut saving.settings]);
        }
        // Once a frame, with the wind now in force, glided or held.
        self.clouds.advance(&self.sky_settings, self.runner.time());
        before
    }

    /// Gives this frame to the benchmark, if this is one, and says whether the
    /// loop goes on: `false` once it has its last frame or has failed.
    fn benchmark_frame(&mut self, event_loop: &ActiveEventLoop, now: Instant) -> bool {
        // A frame with no renderer draws nothing, so it is not measured.
        let Some(run) = &self.benchmark else {
            return true;
        };
        if self.renderer.is_none() {
            return true;
        }
        let size = (self.size.width, self.size.height);
        let tick = self.runner.tick();
        let ran = run.borrow().game_ran(self.runner.fault());
        let result = ran.and_then(|()| run.borrow_mut().frame(now, tick, size, &self.metrics));
        match result {
            Ok(false) => true,
            Ok(true) => {
                run.borrow().publish();
                event_loop.exit();
                false
            }
            Err(error) => {
                let message = error.to_string();
                self.fail(event_loop, error, &message);
                false
            }
        }
    }

    /// One frame: ticks the simulation for the time that passed, presents,
    /// draws, and asks for the next.
    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        self.poll_pointer_lock();
        if self.asleep {
            return;
        }
        let now = Instant::now();
        // While the surface is hidden the simulation pauses: the time that
        // passes is dropped, not handed to the clock.
        let elapsed = if self.hidden {
            Duration::ZERO
        } else {
            now.saturating_duration_since(self.last_frame)
        };
        self.last_frame = now;
        self.begin_frame(now);
        // Before the panel, which says how the copy went.
        self.poll_clipboard(now);
        // Before the frame is drawn, so a saved file shows in this one. The
        // cost (reading it, then building the pipeline or decoding and
        // uploading the textures) lands in this frame's time, which can
        // briefly show over budget.
        self.reload_shaders();
        self.reload_textures();
        let swapped = self.take_modules(now);

        // Before the ticks, so that they get the voice of this frame.
        self.audio
            .listen(now, &mut self.audio_settings, &mut self.runner);
        let ticks = self.tick(elapsed);
        // Before the save and the sound, which read what the ticks asked for.
        let settings_before = self.settle();
        if let Some(saving) = &mut self.saving
            && let Some(time) = saving.frame(now, &mut self.runner)
        {
            self.metrics.record(SAVE, time);
        }
        if !self.benchmark_frame(event_loop, now) {
            return;
        }
        let stopwatch = Stopwatch::start();
        self.runner.present(&mut self.frame);
        self.metrics.record(PRESENT, stopwatch.elapsed());
        // After the ticks, the save and `present`, any of which may fail.
        if let Some(hosting) = &mut self.hosting {
            hosting.modules.observe(self.runner.fault());
        } else if let Some(fault) = self.runner.fault() {
            // The panel has a line for a hosted game alone.
            self.fault_log
                .call_once(|| log::error!("the game is paused: {fault}"));
        }
        self.audio.frame(
            now,
            &mut self.runner,
            &self.frame.camera,
            self.audio_settings,
            &mut self.metrics,
        );
        if let Some(report) = self.stats.record(now, ticks) {
            // Off by default: see `stats`.
            log::debug!(
                "{:.2} s: {} ticks, {} frames, at most {} ticks in one frame",
                report.seconds,
                report.ticks,
                report.frames,
                report.max_ticks_in_frame
            );
        }

        // No panel while the window is hidden (nobody sees it) or before the
        // renderer exists (nothing could draw it, and the first texture
        // upload, sent once, must meet a renderer). It is laid out only when
        // due; in between, what it kept is painted again.
        let panel_shown = self.panel.is_visible() && !self.hidden && self.renderer.is_some();
        if panel_shown && self.panel.due(now) {
            self.run_panel(now);
        }
        // After the panel too, for the same reason.
        self.outline_boxes();
        if !self.draw(event_loop, settings_before, panel_shown) {
            return;
        }
        // Only after the frame was presented: on Windows with Vulkan the
        // process dies, instead of returning the error, if the loop ends from a
        // redraw before the window showed anything.
        if let Err(reason) = self.check_values(ticks) {
            self.fail(event_loop, RunError::Value(reason.clone()), &reason);
            return;
        }
        self.run_jobs();
        // Closes the metrics' frame, so the window of the last second moves
        // on. The gap to the next redraw is a frame time only if this one was
        // shown: a hidden loop wakes every `HIDDEN_FRAME_INTERVAL`.
        self.timer.end(&mut self.metrics, ticks, !self.hidden);
        if swapped {
            // All the swap held up: the ticks, the meshes and the wait to
            // present included (ADR 0036, the M12a plan's 50 ms).
            let held = Instant::now().saturating_duration_since(now);
            log::info!(
                "the frame of the swap took {:.1} ms",
                held.as_secs_f64() * 1000.0
            );
        }

        if self.hidden {
            self.next_hidden_frame = Some(Instant::now() + HIDDEN_FRAME_INTERVAL);
        } else {
            self.next_hidden_frame = None;
            self.request_redraw();
        }
    }

    /// Draws the frame, with the panel over it if `panel_shown`, once the
    /// renderer exists, applying the settings first if they differ from
    /// `settings_before`. `false` if it failed, which ends the loop.
    fn draw(
        &mut self,
        event_loop: &ActiveEventLoop,
        settings_before: RenderSettings,
        panel_shown: bool,
    ) -> bool {
        if let Some(renderer) = &mut self.renderer {
            if self.render_settings != settings_before {
                renderer.apply_settings(&self.render_settings);
            }
            // The simulation is the only writer, so this finds the world as
            // the last tick left it. After the panel, so that a mode chosen
            // in this frame is drawn in it.
            self.chunk_cache
                .update(self.runner.world(), self.chunk_settings, &mut self.metrics);
            let chunks = self.chunk_cache.scene_chunks();
            let sky = (&self.sky_settings, &self.clouds);
            let scene = scene_of(&self.frame, &mut self.instances, &chunks, &self.boxes, sky);
            let stopwatch = Stopwatch::start();
            let ui = if panel_shown { self.panel.ui() } else { None };
            let result = renderer.render(&scene, ui, &mut self.metrics);
            self.metrics.record(RENDER, stopwatch.elapsed());
            self.panel.painted();
            match result {
                Ok(presented) => {
                    self.hidden = presented == Presented::Occluded;
                    self.follow_sight();
                    self.check_benchmark_window(event_loop);
                }
                Err(error) => {
                    let message = error.to_string();
                    self.fail(event_loop, RunError::Render(error), &message);
                    return false;
                }
            }
        }
        true
    }

    /// Runs what jobs the frame is left to run, and measures it.
    fn run_jobs(&mut self) {
        // After the panel, so that the switch acts in the frame it is clicked.
        self.job_settings
            .apply(|on| self.runner.jobs().set_workers(on));
        // After the drawing, so that the frame's own work comes first. Only a
        // pool without threads, the web's, does anything here: it sends jobs
        // to its workers and runs those they do not take.
        let stopwatch = Stopwatch::start();
        self.runner.run_jobs(JOBS_BUDGET);
        self.metrics.record(JOBS, stopwatch.elapsed());
    }

    /// Fills `boxes` with what the frame outlines ([`outline_boxes`]).
    fn outline_boxes(&mut self) {
        outline_boxes(
            self.runner.world(),
            &self.frame,
            self.physics_settings,
            self.runner.alpha(),
            &mut self.boxes,
        );
    }

    /// Runs the debug panel for the frame at `now`: egui's input from the
    /// window, the panel on the loop's metrics, the settings and the game's
    /// parameters, and what egui wants of the window (the cursor). Nothing
    /// without a window or an input state, which only a frame before `resumed`
    /// lacks.
    ///
    /// A parameter the user changed is already on its way to the game (it
    /// reaches the next tick); a changed setting is in `render_settings`, for
    /// the caller to apply.
    fn run_panel(&mut self, now: Instant) {
        let (Some(window), Some(state)) = (&self.window, &mut self.egui_state) else {
            return;
        };
        let input = state.take_egui_input(window);
        let (platform_output, action) =
            self.lend_to_panel(|panel, runner, metrics, settings, shown| {
                panel.run(now, input, runner, metrics, settings, shown)
            });
        if let (Some(window), Some(state)) = (&self.window, &mut self.egui_state) {
            state.handle_platform_output(window, platform_output);
        }
        if let Some(action) = action {
            self.act(action, now);
        }
    }

    /// Calls `run` with the panel and what it is given: the settings the panel
    /// shows, under what the player holds, and what else the loop knows.
    fn lend_to_panel<T>(
        &mut self,
        run: impl FnOnce(
            &mut DebugPanel,
            &mut Runner<P>,
            &mut Metrics,
            &mut [&mut dyn Settings],
            Shown<'_, '_>,
        ) -> T,
    ) -> T {
        let status = self
            .saving
            .as_ref()
            .and_then(|saving| saving.status(Instant::now()));
        let paused = self.runner.fault().is_some();
        let mut layered = [
            self.tuning.over(&mut self.render_settings),
            self.tuning.over(&mut self.chunk_settings),
            self.tuning.over(&mut self.frame_settings),
            self.tuning.over(&mut self.physics_settings),
            self.tuning.over(&mut self.audio_settings),
            self.tuning.over(&mut self.sky_settings),
        ];
        let mut settings: Vec<&mut dyn Settings> = layered
            .iter_mut()
            .map(|group| group as &mut dyn Settings)
            .collect();
        settings.extend(self.job_settings.group(IS_WEB));
        let save = self
            .saving
            .as_mut()
            .map(|saving| saving.panel(status.as_ref(), paused));
        let mut save_layer;
        let save = match save {
            Some(panel) => {
                save_layer = self.tuning.over(panel.settings);
                Some(SavePanel {
                    settings: &mut save_layer,
                    ..panel
                })
            }
            None => None,
        };
        run(
            &mut self.panel,
            &mut self.runner,
            &mut self.metrics,
            &mut settings,
            Shown {
                tuning: &self.tuning,
                readings: self.timer.readings(),
                failed: Failed {
                    shaders: self.shader_errors.as_slice(),
                    textures: self.texture_errors.as_slice(),
                },
                // As the last frame left it: this frame's update of it comes
                // after the panel.
                chunks: &self.chunk_cache,
                game: self.hosting.as_ref().map(|h| h.modules.status()),
                save,
            },
        )
    }

    /// Gives `event` to egui if the panel is shown, and says whether egui
    /// consumed it (the pointer is over the panel, or it is being dragged).
    ///
    /// Tab and the toggle key are never given, nor is a key's press while no
    /// text field has the focus (see [`key_to_egui`]), and while the cursor is
    /// captured neither are pointer events (see [`hidden_from_egui`]). What
    /// egui is given may make the panel due ([`touches_panel`]).
    fn feed_panel(&mut self, event: &WindowEvent) -> bool {
        if !self.panel.is_visible() || self.renderer.is_none() {
            return false;
        }
        if self.capture.is_captured() && hidden_from_egui(event) {
            return false;
        }
        let focused = self.panel.text_field_focused();
        if let WindowEvent::KeyboardInput { event: key, .. } = event
            && let PhysicalKey::Code(code) = key.physical_key
            && !key_to_egui(code, key.state == ElementState::Pressed, focused)
        {
            return false;
        }
        let (Some(state), Some(window)) = (&mut self.egui_state, &self.window) else {
            return false;
        };
        let consumed = state.on_window_event(window, event).consumed;
        if touches_panel(event, focused) {
            self.panel.touch();
        }
        consumed
    }

    /// Whether an egui text field is being typed into: the game then gets no
    /// key presses.
    fn text_field_focused(&self) -> bool {
        self.panel.is_visible() && self.renderer.is_some() && self.panel.text_field_focused()
    }

    /// Shows the panel if it is hidden and hides it if it is shown.
    ///
    /// Hiding takes egui's focus away (a text field that kept it would swallow
    /// the game's keys, unseen), drops what egui has not read yet, and gives
    /// the cursor back to the window, since egui is no longer there to set it.
    /// Showing tells egui whether the window has the focus, which it was not
    /// told while it received no events.
    fn toggle_panel(&mut self) {
        let visible = !self.panel.is_visible();
        self.panel.set_visible(visible);
        let Some(window) = &self.window else {
            return;
        };
        if visible {
            if let Some(state) = &mut self.egui_state {
                state.egui_input_mut().focused = window.has_focus();
            }
        } else {
            self.panel.clear_focus();
            if let Some(state) = &mut self.egui_state {
                state.egui_input_mut().events.clear();
            }
            window.set_cursor(CursorIcon::Default);
        }
    }

    /// Grabs the cursor for mouse look: locked where the platform has it,
    /// else confined to the window, and hidden. If the window refuses both the
    /// capture is cancelled (and logged, once): the click did nothing.
    ///
    /// The panel is told the pointer is gone, so that it does not keep
    /// showing what was under the cursor, and loses its focus: egui lets a
    /// text field go on a click, whose release it is not given once the cursor
    /// is captured, and the field would keep the game's keys.
    fn grab_cursor(&mut self) {
        let Some(window) = &self.window else {
            let _ = self.capture.on_grab_failed();
            return;
        };
        let grabbed = window
            .set_cursor_grab(CursorGrabMode::Locked)
            .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined));
        match grabbed {
            Ok(()) => {
                window.set_cursor_visible(false);
                self.panel.clear_focus();
                if let Some(state) = &mut self.egui_state {
                    state.egui_input_mut().events.push(egui::Event::PointerGone);
                    self.panel.touch();
                }
            }
            Err(error) => {
                if self.capture.on_grab_failed() {
                    log::warn!("the window refuses to grab the cursor, so no mouse look: {error}");
                }
            }
        }
    }

    /// Gives the cursor back: free and visible. Called after `capture` said it
    /// is no longer captured.
    fn release_cursor(&mut self) {
        self.panel.touch();
        if let Some(window) = &self.window {
            // Releasing a grab that is already gone (the browser left pointer
            // lock by itself) fails or does nothing; either way the cursor is
            // free, so the result has nothing to tell.
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            window.set_cursor_visible(true);
        }
    }

    /// Follows the platform's own end of the capture (the browser leaving or
    /// refusing pointer lock; never on desktop).
    fn poll_pointer_lock(&mut self) {
        if pointer_lock_lost() && self.capture.on_lock_lost() {
            self.release_cursor();
        }
    }

    /// The renderer finished starting up, or failed to.
    fn renderer_ready(
        &mut self,
        event_loop: &ActiveEventLoop,
        result: Result<Renderer, RenderError>,
    ) {
        match result {
            Ok(mut renderer) => {
                // The canvas may have been laid out since the renderer began
                // to start, so the size it was given can be stale.
                if let Some(window) = &self.window {
                    self.size = window.inner_size();
                }
                renderer.resize(self.size.width, self.size.height);
                renderer.apply_settings(&self.render_settings);
                renderer.set_block_textures(&self.textures);
                if let Some(state) = &mut self.egui_state {
                    state.set_max_texture_side(renderer.max_texture_side() as usize);
                    if let Some(window) = &self.window {
                        state.egui_input_mut().focused = window.has_focus();
                    }
                }
                self.renderer = Some(renderer);
                self.refresh_sleep();
                // A browser keeps sound off until a press (`window_event`).
                if !IS_WEB {
                    self.audio.start(Instant::now());
                }
            }
            Err(error) => {
                log::error!("{error}");
                let message = match &error {
                    // Without `navigator.gpu` wgpu fails at the surface, and
                    // a browser that has it but no adapter fails at the next
                    // two: to the user it is all "no WebGPU".
                    RenderError::Surface(_) | RenderError::Adapter(_) | RenderError::Device(_)
                        if IS_WEB =>
                    {
                        NO_WEBGPU.to_owned()
                    }
                    _ => error.to_string(),
                };
                self.fail(event_loop, RunError::Render(error), &message);
            }
        }
    }
}

impl<P: Program> ApplicationHandler<UserEvent> for App<P> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        // Only the first `resumed` makes a window; later ones (a platform
        // that suspends and resumes) keep it.
        if self.window.is_some() {
            return;
        }
        let mut attributes = window_attributes(&self.title);
        if let Some(run) = &self.benchmark {
            let (width, height) = run.borrow().size();
            // At the screen's origin and without a frame, so that a window the
            // size of the screen is all on it.
            attributes = attributes
                .with_inner_size(PhysicalSize::new(width, height))
                .with_position(PhysicalPosition::new(0, 0))
                .with_decorations(false);
        }
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                let message = format!("cannot create the window: {error}");
                self.fail(event_loop, RunError::Window(Box::new(error)), &message);
                return;
            }
        };
        self.size = window.inner_size();
        self.egui_state = Some(egui_winit::State::new(
            self.panel.context().clone(),
            ViewportId::ROOT,
            &*window,
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        ));
        self.window = Some(Arc::clone(&window));
        self.last_frame = Instant::now();
        self.refresh_sleep();
        if !self.asleep {
            self.request_redraw();
        }

        // On the web this returns at once and the renderer arrives later; on
        // desktop it blocks until the renderer is ready. Either way it comes
        // back as a user event.
        let send = Rc::clone(&self.send);
        let size = self.size;
        spawn(async move {
            let renderer = Renderer::new(window, size.width, size.height).await;
            send(UserEvent::Renderer(renderer));
        });
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let UserEvent::Renderer(result) = event;
        self.renderer_ready(event_loop, result);
    }

    fn new_events(&mut self, _event_loop: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) && self.hidden && !self.asleep {
            self.request_redraw();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.window.as_ref().map(|w| w.id()) != Some(window_id) {
            return;
        }
        self.poll_pointer_lock();
        // Nothing the user types, clicks or points at changes a benchmark.
        if self.benchmark.is_some() && is_users_input(&event) {
            return;
        }
        // Before the panel and the engine take their share: any press lets a
        // browser play sound.
        if IS_WEB && is_press(&event) {
            self.audio.press(Instant::now());
        }
        // Escape while captured is the engine's: it releases the cursor and
        // reaches neither egui nor the game.
        if let WindowEvent::KeyboardInput {
            event: key,
            is_synthetic: false,
            ..
        } = &event
            && key.state == ElementState::Pressed
            && key.physical_key == PhysicalKey::Code(KeyCode::Escape)
            && self.capture.on_escape()
        {
            self.release_cursor();
            return;
        }
        // The panel looks first at everything, so that what it takes does not
        // reach the game.
        let consumed = self.feed_panel(&event);
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                self.resize(size);
                self.check_benchmark_window(event_loop);
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(window) = &self.window {
                    let size = window.inner_size();
                    self.resize(size);
                    self.check_benchmark_window(event_loop);
                }
            }
            WindowEvent::Occluded(occluded) => {
                self.occluded = occluded;
                self.refresh_sleep();
                self.check_benchmark_window(event_loop);
            }
            WindowEvent::Focused(false) => {
                if self.capture.on_focus_lost() {
                    self.release_cursor();
                }
                self.runner.input_focus_lost();
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    let down = event.state == ElementState::Pressed;
                    if is_toggle_key(code) {
                        if down && !event.repeat {
                            self.toggle_panel();
                        }
                    } else if let Some(button) = button_from_key(code)
                        && key_to_game(code, down, self.text_field_focused())
                    {
                        self.runner.input_button(button, down, event.repeat);
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let down = state == ElementState::Pressed;
                // The click that captures is the engine's, never the game's.
                if down
                    && button == MouseButton::Left
                    && self.capture.on_left_press(consumed) == Grab::Capture
                {
                    self.grab_cursor();
                    return;
                }
                if let Some(button) = button_from_mouse(button)
                    && mouse_to_game(down, consumed)
                {
                    self.runner.input_button(button, down, false);
                }
            }
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            _ => {}
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        if let DeviceEvent::MouseMotion { delta: (x, y) } = event {
            self.poll_pointer_lock();
            if let Some(delta) = self.capture.motion(Vec2::new(x as f32, y as f32)) {
                self.runner.input_look(delta);
            }
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        let Some(saving) = &mut self.saving else {
            return;
        };
        if let Err(reason) = saving.exit(Instant::now(), &mut self.runner) {
            let error = RunError::Save(reason);
            show_fatal_error(&error.to_string());
            // An error that ended the loop is the one `run` returns.
            self.failure.borrow_mut().get_or_insert(error);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let flow = match self.next_hidden_frame {
            Some(deadline) if !self.asleep => ControlFlow::WaitUntil(deadline),
            _ => ControlFlow::Wait,
        };
        event_loop.set_control_flow(flow);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use hive_jobs::Jobs;
    use hive_platform::watch::POLL_INTERVAL;
    use hive_platform::window::winit::event::{MouseScrollDelta, TouchPhase};
    use hive_render::FrustumCulling;

    use super::super::edits::Edit;
    use super::super::values::Value;
    use super::*;
    use crate::client::benchmark::Benchmark;
    use crate::client::drawing::ChunkDrawing;
    use crate::{Game, Image, ParamId, PresentInput, Setting, Setup, SetupError, TickInput, World};

    /// A directory of its own under the system temp directory, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(test: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("hive-app-{}-{test}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create the test directory");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// An opaque grey picture of `side`, as PNG bytes. Files of different
    /// sides have different lengths, which the watcher sees even when the
    /// file system's times are coarse.
    fn png(side: u32, grey: u8) -> Vec<u8> {
        let image = Image {
            width: side,
            height: side,
            rgba: [grey, grey, grey, 255].repeat((side * side) as usize),
        };
        image.to_png().expect("encode the test picture")
    }

    fn def(name: &str, path: Option<String>) -> TextureDef {
        TextureDef {
            name: name.to_owned(),
            png: png(4, 255),
            path,
        }
    }

    /// Declares nothing and does nothing.
    struct Idle;

    impl Game for Idle {
        fn init(&mut self, _: &mut Setup) -> Result<(), SetupError> {
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, _: &mut World) {}

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    /// An app of `game` in a window that was never made.
    fn app_of<P: Program>(game: P) -> App<P> {
        let runner = Runner::with_jobs(game, TickRate::DEFAULT, Jobs::inline()).unwrap();
        let assets = Assets {
            textures: textures::decode(&[]).unwrap(),
            sounds: Vec::new(),
        };
        App::new(
            runner,
            assets,
            "test".to_owned(),
            Rc::new(|_| {}),
            Rc::default(),
            TickRate::DEFAULT,
            false,
        )
    }

    /// An app of [`Idle`] made into the benchmark `spec`.
    fn measured_app(spec: &Benchmark) -> App<Idle> {
        let mut app = app_of(Idle);
        app.measure(Rc::new(RefCell::new(BenchmarkRun::new(spec))));
        app
    }

    /// A run of one tick whose settings are not the defaults, so that a line
    /// `measure` lost would show.
    fn measured_spec() -> Benchmark {
        Benchmark {
            title: "test".to_owned(),
            tick_rate: TickRate::DEFAULT,
            size: (1920, 1080),
            skip_ticks: 0,
            ticks: 1,
            budget: Duration::from_millis(10),
            frustum_culling: FrustumCulling::Off,
            chunk_drawing: ChunkDrawing::CullingMesh,
            workers: false,
            panel: false,
            values: Values::default(),
        }
    }

    #[test]
    fn a_measured_app_draws_as_the_benchmark_says() {
        let app = measured_app(&measured_spec());

        let wanted = ChunkSettings::drawing(ChunkDrawing::CullingMesh);
        assert_eq!(app.chunk_settings, wanted);
        assert_eq!(app.render_settings.frustum_culling, FrustumCulling::Off);
        assert!(!app.render_settings.vsync);
        assert!(!app.job_settings.web_workers);
    }

    #[test]
    fn a_value_given_is_set_over_what_the_benchmark_sets() {
        let mut app = measured_app(&measured_spec());
        let values = "render.frustum_culling=on,chunks.drawing=greedy,jobs.web_workers=on,\
                      save.interval=9,audio.echo_level=0.5"
            .parse()
            .unwrap();
        app.set_values(&values).unwrap();
        // As the first frame does, after its ticks.
        app.settle();
        assert_eq!(app.render_settings.frustum_culling, FrustumCulling::On);
        assert_eq!(app.chunk_settings, ChunkSettings::default());
        assert!(app.job_settings.web_workers);
        assert_eq!(app.audio_settings.echo_level.to_bits(), 0.5_f32.to_bits());
        // What was not given is the benchmark's.
        assert!(!app.render_settings.vsync);
    }

    /// Writes a block into nine chunks from its third tick on.
    struct Growing {
        ticks: u32,
    }

    impl Game for Growing {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            setup.block(&crate::BlockDef::new("test:stone"))?;
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, world: &mut World) {
            self.ticks += 1;
            if self.ticks < 3 {
                return;
            }
            let stone = crate::BlockId::new(1);
            let edits: Vec<_> = (0..9)
                .map(|i| (crate::WorldPos::new(i * 32, 0, 0), stone))
                .collect();
            world.set_blocks(&edits).expect("loaded everywhere");
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn a_pick_is_replaced_when_the_world_grows_large_and_no_run_ends() {
        let mut app = app_of(Growing { ticks: 0 });
        app.set_values(&"chunks.drawing=naive".parse().unwrap())
            .unwrap();
        app.runner.step();
        assert_eq!(
            app.check_values(1),
            Ok(()),
            "the first tick's world is small"
        );
        app.settle();
        assert_eq!(app.chunk_settings.drawing, ChunkDrawing::NaiveMesh);
        app.runner.step();
        app.runner.step();
        // Large only after the values were checked.
        assert_eq!(app.check_values(2), Ok(()));
        app.settle();
        assert_eq!(app.chunk_settings.drawing, ChunkDrawing::GreedyMesh);
    }

    #[test]
    fn a_value_is_held_against_the_world_in_the_first_frame_with_a_tick() {
        let mut app = app_of(Growing { ticks: 2 });
        app.set_values(&"chunks.drawing=naive".parse().unwrap())
            .unwrap();
        // A frame with no tick knows nothing of the world yet.
        assert_eq!(app.check_values(0), Ok(()));
        app.runner.step();
        let error = app.check_values(1).unwrap_err();
        assert!(error.contains("chunks.drawing=naive"), "{error}");
        // Once only: the run ends with it.
        assert_eq!(app.check_values(1), Ok(()));
    }

    /// Declares two parameters and asks for an echo level of its own.
    struct Asking;

    impl Game for Asking {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            setup.param("test:speed", 0.0..=10.0, 5.0)?;
            setup.param("test:size", 1.0..=4.0, 2.0)?;
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, world: &mut World) {
            world.set_setting(Setting::EchoLevel, ASKED).unwrap();
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    const ASKED: f32 = 0.25;

    /// Runs the app's panel on `events` on a screen tall enough for every
    /// group and returns where the texts are and what was pressed, which is
    /// not carried out.
    fn run_panel_events<P: Program>(
        app: &mut App<P>,
        events: Vec<egui::Event>,
    ) -> (Vec<(String, egui::Pos2)>, Option<Action>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 2400.0),
            )),
            events,
            ..egui::RawInput::default()
        };
        let (mut output, action) = app.lend_to_panel(|panel, runner, _, settings, shown| {
            panel.show(input, runner, settings, shown)
        });
        output.textures_delta.clear();
        let texts = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some((text.galley.text().to_owned(), text.pos)),
                _ => None,
            })
            .collect();
        (texts, action)
    }

    /// [`run_panel_events`], with what was pressed carried out.
    fn press_panel(app: &mut App<Asking>, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
        let (texts, action) = run_panel_events(app, events);
        if let Some(action) = action {
            app.act(action, Instant::now());
        }
        texts
    }

    /// Asks for a sky whose numbers are new on every tick, and none round.
    struct Turning(u16);

    impl Game for Turning {
        fn init(&mut self, _: &mut Setup) -> Result<(), SetupError> {
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, world: &mut World) {
            self.0 += 1;
            let turn = f32::from(self.0) * 7.123_457;
            world
                .set_settings(&[
                    (Setting::SkyAmount, 1.0 / (1.0 + turn)),
                    (Setting::BodyHeading, turn),
                    (Setting::CloudHeight, turn * 3.0),
                ])
                .unwrap();
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn the_group_sky_starts_folded_and_unfolded_holds_nothing_as_it_glides() {
        let mut app = app_of(Turning(0));
        // A frame of the window: a tick and a part of the next, then the panel.
        let frame = |app: &mut App<Turning>, events: Vec<egui::Event>| {
            app.runner.frame(Duration::from_millis(40));
            app.settle();
            run_panel_events(app, events).0
        };
        let mut texts = Vec::new();
        for _ in 0..4 {
            texts = frame(&mut app, vec![]);
        }
        assert!(texts.iter().any(|(text, _)| text == "audio"));
        assert!(!texts.iter().any(|(text, _)| text == "cloud cover"));
        let at = texts
            .iter()
            .find(|(text, _)| text == "sky")
            .expect("the group's header")
            .1
            + egui::vec2(3.0, 4.0);
        frame(&mut app, vec![egui::Event::PointerMoved(at)]);
        let click = [true, false].map(|pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        frame(&mut app, click.to_vec());
        // Past the header's animation, with the sliders drawn and gliding.
        for _ in 0..12 {
            texts = frame(&mut app, vec![]);
        }
        assert!(texts.iter().any(|(text, _)| text == "cloud cover"));
        assert!(app.tuning.holds_nothing());
    }

    /// Asks for a wind of 40 m/s along x, and for clouds 100 m higher on each
    /// tick.
    struct Windy(u16);

    impl Game for Windy {
        fn init(&mut self, _: &mut Setup) -> Result<(), SetupError> {
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, world: &mut World) {
            self.0 += 1;
            world
                .set_settings(&[
                    (Setting::SkyAmount, 1.0),
                    (Setting::WindX, 40.0),
                    (Setting::CloudHeight, 100.0 * f32::from(self.0)),
                ])
                .unwrap();
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn a_frame_of_the_window_glides_the_sky_and_drifts_its_clouds() {
        let mut app = app_of(Windy(0));
        let mut frame = || {
            app.runner.frame(Duration::from_millis(40));
            app.settle();
            app.sky_settings.scene_sky(app.clouds.cells())
        };
        frame();
        frame();
        let before = frame().unwrap().clouds;
        // Four frames are 4.8 ticks at 30 Hz: between the third and the fourth.
        let after = frame().unwrap().clouds;
        assert!(
            300.0 < after.height && after.height < 400.0,
            "{}",
            after.height
        );
        // The wind has stood since the second tick: 40 m/s for 40 ms, over
        // cells of 400 m.
        let [x, z] = after.drift;
        assert!((x - before.drift[0] - 0.004).abs() < 1e-6, "{after:?}");
        assert_eq!(z.to_bits(), 0.0_f64.to_bits());
    }

    #[test]
    fn one_press_of_reset_all_gives_back_every_value() {
        let mut app = app_of(Asking);
        app.runner.step();
        // Every name there is, but the microphone's: a toggle, choices,
        // sliders with and without a setting, a budget and each parameter.
        let values = "render.vsync=off,render.chunk_borders=off,render.wireframe=x-ray,\
                      render.textures=off,render.frustum_culling=frozen,chunks.drawing=culling,\
                      chunks.remesh_every_frame=on,frame.frame_budget=8.25,\
                      physics.collision_boxes=on,audio.volume=25%,audio.game_volume=0.5,\
                      audio.reverb=off,audio.occlusion=off,audio.muffled_level=0.5,\
                      audio.muffled_cutoff=512.5,audio.echo_level=2,audio.echo_shortest=1,\
                      audio.echo_per_metre=0.1,audio.microphone_gain=200%,\
                      jobs.web_workers=off,save.interval=9,test:speed=1,test:size=3";
        app.set_values(&values.parse().unwrap()).unwrap();
        // Only its own switch turns it on.
        app.audio_settings.microphone = true;
        app.settle();
        app.runner.step();
        assert_ne!(app.render_settings, RenderSettings::default());

        let mut texts = press_panel(&mut app, vec![]);
        for _ in 0..3 {
            texts = press_panel(&mut app, vec![]);
        }
        let at = texts
            .iter()
            .find(|(text, _)| text == "reset all")
            .expect("the button")
            .1
            + egui::vec2(3.0, 4.0);
        press_panel(&mut app, vec![egui::Event::PointerMoved(at)]);
        let click = [true, false].map(|pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        press_panel(&mut app, click.to_vec());

        app.settle();
        assert_eq!(app.render_settings, RenderSettings::default());
        assert_eq!(app.chunk_settings, ChunkSettings::default());
        assert_eq!(app.frame_settings, FrameSettings::default());
        assert_eq!(app.physics_settings, PhysicsSettings::default());
        assert_eq!(app.job_settings, JobSettings::default());
        let asked = AudioSettings {
            echo_level: ASKED,
            ..AudioSettings::default()
        };
        assert_eq!(app.audio_settings, asked);
        assert!(app.tuning.holds_nothing());
        for (index, default) in [5.0_f32, 2.0].into_iter().enumerate() {
            let value = app.runner.param_value(ParamId::new(index as u8));
            assert_eq!(value.to_bits(), default.to_bits(), "{index}");
        }
    }

    /// A panel of [`Asking`] after its first tick, its windows laid out.
    fn asking() -> App<Asking> {
        let mut app = app_of(Asking);
        app.runner.step();
        app.settle();
        for _ in 0..4 {
            press_panel(&mut app, vec![]);
        }
        app
    }

    /// Where the text `wanted` is, a little into it.
    fn at(app: &mut App<Asking>, wanted: &str) -> egui::Pos2 {
        press_panel(app, vec![])
            .into_iter()
            .find(|(text, _)| text == wanted)
            .unwrap_or_else(|| panic!("no {wanted}"))
            .1
            + egui::vec2(3.0, 4.0)
    }

    /// The box of the value of the slider drawn with `label`: the text next to
    /// it on its left.
    fn value_box(app: &mut App<Asking>, label: &str) -> egui::Pos2 {
        let texts = press_panel(app, vec![]);
        let label = texts
            .iter()
            .find(|(text, _)| text == label)
            .unwrap_or_else(|| panic!("no {label}"))
            .1;
        texts
            .iter()
            .filter(|(_, pos)| (pos.y - label.y).abs() < 2.0 && pos.x < label.x)
            .map(|&(_, pos)| pos)
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .expect("the value")
            + egui::vec2(3.0, 4.0)
    }

    fn button(at: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// A press and release on `at`, in a run of its own after one that moves
    /// the pointer there.
    fn click(app: &mut App<Asking>, at: egui::Pos2) {
        press_panel(app, vec![egui::Event::PointerMoved(at)]);
        press_panel(app, vec![button(at, true), button(at, false)]);
    }

    fn click_on(app: &mut App<Asking>, text: &str) {
        let at = at(app, text);
        click(app, at);
    }

    /// From a slider's value back into the left half of its 100 point rail.
    const BACK: f32 = 60.0;

    /// Presses the rail of the slider drawn with `label`, `back` points left
    /// of its value, and drags further left over several runs.
    fn drag(app: &mut App<Asking>, label: &str, back: f32) {
        let from = value_box(app, label) - egui::vec2(back, 0.0);
        press_panel(app, vec![egui::Event::PointerMoved(from)]);
        press_panel(app, vec![button(from, true)]);
        let mut to = from;
        for _ in 0..5 {
            to.x -= 8.0;
            press_panel(app, vec![egui::Event::PointerMoved(to)]);
        }
        press_panel(app, vec![button(to, false)]);
    }

    /// Types `text` into the box of the slider drawn with `label`, a key at a
    /// time, and leaves it with Enter.
    fn type_into(app: &mut App<Asking>, label: &str, text: &str) {
        let at = value_box(app, label);
        click(app, at);
        press_panel(app, vec![]);
        assert!(app.panel.text_field_focused(), "{label}");
        for key in text.chars() {
            press_panel(app, vec![egui::Event::Text(key.to_string())]);
        }
        press_panel(
            app,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        press_panel(app, vec![]);
        assert!(!app.panel.text_field_focused(), "{label}");
    }

    fn param(app: &App<Asking>, index: u8) -> u32 {
        app.runner.param_value(ParamId::new(index)).to_bits()
    }

    #[test]
    fn a_drag_over_several_runs_is_one_step_and_two_clicks_on_a_box_are_two() {
        let mut app = asking();
        drag(&mut app, "test:speed", BACK);
        assert_ne!(param(&app, 0), 5.0_f32.to_bits());
        click_on(&mut app, "undo");
        assert_eq!(param(&app, 0), 5.0_f32.to_bits());
        assert!(!app.panel.edits().can_undo());

        click_on(&mut app, "textures");
        click_on(&mut app, "textures");
        assert_eq!(app.render_settings, RenderSettings::default());
        click_on(&mut app, "undo");
        assert_ne!(app.render_settings, RenderSettings::default());
        click_on(&mut app, "undo");
        assert_eq!(app.render_settings, RenderSettings::default());
        assert!(!app.panel.edits().can_undo());
        click_on(&mut app, "redo");
        assert_ne!(app.render_settings, RenderSettings::default());
    }

    #[test]
    fn a_drag_and_then_another_slider_dragged_or_typed_into_are_two_steps() {
        // The search field keeps the keyboard through a drag, and is no field
        // of a value.
        for searching in [false, true] {
            let mut app = asking();
            if searching {
                click_on(&mut app, "search");
                press_panel(&mut app, vec![egui::Event::Text("test:".to_owned())]);
            }
            drag(&mut app, "test:speed", BACK);
            let first = param(&app, 0);
            // The same slider again, from further right: another step.
            drag(&mut app, "test:speed", BACK - 30.0);
            let speed = param(&app, 0);
            assert_ne!(speed, first);
            assert_eq!(app.panel.text_field_focused(), searching);
            click_on(&mut app, "undo");
            assert_eq!(param(&app, 0), first, "{searching}");
            click_on(&mut app, "redo");
            drag(&mut app, "test:size", BACK);
            assert_ne!(param(&app, 1), 2.0_f32.to_bits());
            click_on(&mut app, "undo");
            assert_eq!(param(&app, 1), 2.0_f32.to_bits(), "{searching}");
            assert_eq!(param(&app, 0), speed, "{searching}");
        }

        let mut app = asking();
        drag(&mut app, "test:speed", BACK);
        let speed = param(&app, 0);
        type_into(&mut app, "test:size", "3.5");
        assert_eq!(param(&app, 1), 3.5_f32.to_bits());
        click_on(&mut app, "undo");
        // The whole of what was typed.
        assert_eq!(param(&app, 1), 2.0_f32.to_bits());
        assert_eq!(param(&app, 0), speed);
        click_on(&mut app, "undo");
        assert_eq!(param(&app, 0), 5.0_f32.to_bits());
    }

    #[test]
    fn undoing_the_first_change_of_a_value_the_game_asks_for_lets_go_of_it() {
        let mut app = asking();
        drag(&mut app, "echo level", BACK);
        let held = app.audio_settings.echo_level;
        assert_ne!(held.to_bits(), ASKED.to_bits());
        assert!(!app.tuning.holds_nothing());

        click_on(&mut app, "undo");
        assert!(app.tuning.holds_nothing());
        assert_eq!(app.audio_settings.echo_level.to_bits(), ASKED.to_bits());
        click_on(&mut app, "redo");
        assert!(!app.tuning.holds_nothing());
        assert_eq!(app.audio_settings.echo_level.to_bits(), held.to_bits());
    }

    #[test]
    fn a_reset_is_undone_whole_and_the_microphone_is_not_touched() {
        let mut app = asking();
        // `jobs` is not on the desktop's panel, and a reset reaches it.
        let values = "render.textures=off,chunks.drawing=culling,frame.frame_budget=8.25,\
                      audio.echo_level=2,jobs.web_workers=off,test:size=3";
        app.set_values(&values.parse().unwrap()).unwrap();
        app.audio_settings.microphone = true;
        app.settle();
        let render = app.render_settings;
        let chunks = app.chunk_settings;
        let frame = app.frame_settings;
        let audio = app.audio_settings;
        assert!(!app.panel.edits().can_undo(), "no hand did that");

        click_on(&mut app, "reset all");
        assert_eq!(app.render_settings, RenderSettings::default());
        click_on(&mut app, "undo");
        assert!(!app.panel.edits().can_undo(), "one step");
        assert_eq!(app.render_settings, render);
        assert_eq!(app.chunk_settings, chunks);
        assert_eq!(app.frame_settings, frame);
        assert!(!app.job_settings.web_workers);
        assert_eq!(param(&app, 1), 3.0_f32.to_bits());
        // Off by the reset, and undo does not turn it on.
        let off = AudioSettings {
            microphone: false,
            ..audio
        };
        assert_eq!(app.audio_settings, off);

        click_on(&mut app, "redo");
        assert_eq!(app.render_settings, RenderSettings::default());
        assert!(app.job_settings.web_workers);
        assert_eq!(param(&app, 1), 2.0_f32.to_bits());
        assert!(app.tuning.holds_nothing());
    }

    /// Presses the settings' button `text`: the metrics have a column named
    /// after a set too.
    fn press_setting(app: &mut App<Asking>, text: &str) {
        let at = press_panel(app, vec![])
            .into_iter()
            .find(|(drawn, at)| drawn == text && at.x > 640.0)
            .unwrap_or_else(|| panic!("no {text}"))
            .1
            + egui::vec2(3.0, 4.0);
        click(app, at);
    }

    #[test]
    fn b_starts_as_a_and_each_set_keeps_its_values_and_its_steps() {
        let mut app = asking();
        drag(&mut app, "test:speed", BACK);
        let in_a = param(&app, 0);
        press_setting(&mut app, "B");
        assert_eq!(param(&app, 0), in_a, "a copy");
        assert!(!app.panel.edits().can_undo(), "B's own");

        drag(&mut app, "test:size", BACK);
        drag(&mut app, "echo level", BACK);
        click_on(&mut app, "textures");
        let (size, render) = (param(&app, 1), app.render_settings);
        assert_ne!(size, 2.0_f32.to_bits());
        assert!(!app.tuning.holds_nothing());

        press_setting(&mut app, "A");
        assert_eq!(param(&app, 0), in_a);
        assert_eq!(param(&app, 1), 2.0_f32.to_bits());
        assert_eq!(app.render_settings, RenderSettings::default());
        assert!(app.tuning.holds_nothing(), "A follows the game");
        click_on(&mut app, "undo");
        assert_eq!(param(&app, 0), 5.0_f32.to_bits());
        assert!(!app.panel.edits().can_undo());

        press_setting(&mut app, "B");
        assert_eq!(param(&app, 0), in_a, "B has it still");
        assert_eq!(param(&app, 1), size);
        assert_eq!(app.render_settings, render);
        assert!(!app.tuning.holds_nothing());
        click_on(&mut app, "undo");
        assert_eq!(app.render_settings, RenderSettings::default());

        // Without A, a press on it copies what is in force again.
        press_setting(&mut app, "drop");
        press_setting(&mut app, "A");
        assert_eq!(param(&app, 1), size);
        assert!(!app.panel.edits().can_undo());
    }

    #[test]
    fn a_set_keeps_the_live_numbers_of_a_frozen_panel() {
        let mut app = asking();
        let take = |app: &mut App<Asking>, ms| {
            app.metrics.record(SIM, Duration::from_millis(ms));
            app.timer.end(&mut app.metrics, 1, false);
        };
        take(&mut app, 1);
        press_panel(&mut app, vec![]);
        click_on(&mut app, "freeze");
        take(&mut app, 3);
        // The numbers change while the panel shows the old ones.
        app.timer.refresh_readings(&app.metrics);
        press_setting(&mut app, "B");

        let texts = press_panel(&mut app, vec![]);
        let row = texts.iter().find(|(text, _)| text == "sim").expect("sim").1;
        let numbers: Vec<&str> = texts
            .iter()
            .filter(|(_, at)| (at.y - row.y).abs() < 0.5 && at.x > row.x && at.x < 330.0)
            .map(|(text, _)| text.trim())
            .collect();
        // Frozen: the mean of the first frame. A's: of both.
        assert_eq!(numbers, ["1.000", "2.000"]);
    }

    /// The line of `text` that starts with `head`, without it.
    fn line_after<'a>(text: &'a str, head: &str) -> &'a str {
        text.lines()
            .find_map(|line| line.strip_prefix(head))
            .unwrap_or_else(|| panic!("no line {head:?} in {text}"))
    }

    /// The M18c plan's "Done when": the `values` line, given to `--set`, gives
    /// the same `values` line.
    #[test]
    fn the_values_line_given_to_set_gives_the_same_line() {
        let mut app = asking();
        drag(&mut app, "test:speed", BACK);
        drag(&mut app, "echo level", BACK);
        click_on(&mut app, "textures");
        // What the panel does not list on desktop or without a save, a value
        // a game asks for held at what it asks for, and a budget.
        app.set_values(
            &"jobs.web_workers=off,save.interval=9,audio.echo_shortest=1,\
              frame.frame_budget=8.25,audio.volume=25%"
                .parse()
                .unwrap(),
        )
        .unwrap();
        app.settle();
        let text = app.state_text();
        let line = line_after(&text, "values: ");
        assert!(!text.contains("values B: "), "{text}");
        for name in [
            "test:speed=",
            "audio.echo_level=",
            "render.textures=off",
            "render.chunk_borders=",
            "jobs.web_workers=off",
            "save.interval=9",
            "frame.frame_budget=8.25",
        ] {
            assert!(line.contains(name), "{name}: {line}");
        }

        let mut again = app_of(Asking);
        again.set_values(&line.parse().unwrap()).unwrap();
        again.runner.step();
        again.settle();
        press_panel(&mut again, vec![]);
        assert_eq!(line_after(&again.state_text(), "values: "), line);
    }

    #[test]
    fn the_text_has_both_sets_and_the_live_values_of_a_frozen_panel() {
        let mut app = asking();
        app.opened_as("--world test".to_owned());
        let take = |app: &mut App<Asking>, ms| {
            app.metrics.record(SIM, Duration::from_millis(ms));
            app.timer.end(&mut app.metrics, 1, false);
        };
        take(&mut app, 1);
        press_panel(&mut app, vec![]);
        press_setting(&mut app, "B");
        click_on(&mut app, "textures");
        click_on(&mut app, "freeze");
        take(&mut app, 3);
        app.timer.refresh_readings(&app.metrics);
        app.runner.step();

        let text = app.state_text();
        assert_eq!(line_after(&text, "start: "), "--world test");
        assert_eq!(line_after(&text, "tick: "), "1 at 30 Hz", "as frozen");
        assert!(line_after(&text, "values: ").contains("render.textures=off"));
        assert!(!line_after(&text, "values A: ").contains("render.textures"));
        assert_eq!(line_after(&text, "metrics (ms; "), "mean or last, max, A):");
        // The live numbers would be 2 and 3; A kept those of its one frame.
        assert_eq!(line_after(&text, "sim "), "1.000 1.000 1.000");
    }

    #[test]
    fn the_text_of_a_picked_frame_gives_its_numbers() {
        let mut app = asking();
        for ms in [2, 7, 3] {
            app.metrics.record(SIM, Duration::from_millis(ms));
            app.metrics
                .record(super::super::panel::FRAME, Duration::from_millis(ms));
            app.timer.end(&mut app.metrics, 1, false);
        }
        app.timer.refresh_readings(&app.metrics);
        press_panel(&mut app, vec![]);
        // The largest of the worst frames, over the rows.
        let worst = press_panel(&mut app, vec![])
            .into_iter()
            .filter(|(text, at)| text.trim() == "7.000" && at.x < 330.0)
            .min_by(|(_, a), (_, b)| a.y.total_cmp(&b.y))
            .expect("the worst value")
            .1;
        click(&mut app, worst + egui::vec2(3.0, 4.0));

        let text = app.state_text();
        // `frame` arrives a frame late, so its 7 is of the first one.
        assert_eq!(
            line_after(&text, "metrics (ms; "),
            "the picked frame, 2 before the last):"
        );
        assert_eq!(line_after(&text, "sim "), "2.000");
        assert_eq!(line_after(&text, "frame "), "7.000");
    }

    /// The `copy state` button as `DebugPanel::run` draws it at `now`, under
    /// whichever of its texts.
    fn copy_button(app: &mut App<Asking>, now: Instant) -> String {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 2400.0),
            )),
            ..egui::RawInput::default()
        };
        app.lend_to_panel(|panel, runner, metrics, settings, shown| {
            let _ = panel.run(now, input, runner, metrics, settings, shown);
        });
        // Drawn again without a clock, so with what the run left.
        let (texts, _) = run_panel_events(app, vec![]);
        ["copy state", "copied", "in the log"]
            .into_iter()
            .find(|wanted| texts.iter().any(|(text, _)| text == wanted))
            .expect("the button")
            .to_owned()
    }

    #[test]
    fn copy_state_says_how_a_copy_went_for_two_seconds() {
        let mut app = asking();
        let now = Instant::now();
        assert_eq!(copy_button(&mut app, now), "copy state");
        for (answer, said) in [
            (Ok(()), "copied"),
            (Err("refused".to_owned()), "in the log"),
        ] {
            // As the press leaves it, without the user's clipboard.
            app.copying = Some("the text".to_owned());
            app.copy_answered(answer, now);
            assert!(app.copying.is_none());
            let soon = now + Duration::from_millis(1999);
            assert_eq!(copy_button(&mut app, soon), said);
            let late = now + Duration::from_secs(2);
            assert_eq!(copy_button(&mut app, late), "copy state");
        }
    }

    /// A press on it asks for a copy. The action is not carried out: a test
    /// must not write to the user's clipboard.
    #[test]
    fn a_press_on_copy_state_asks_for_a_copy() {
        let mut app = asking();
        let at = at(&mut app, "copy state");
        run_panel_events(&mut app, vec![egui::Event::PointerMoved(at)]);
        let press = [true, false].map(|pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        let (_, action) = run_panel_events(&mut app, press.to_vec());
        assert_eq!(action, Some(Action::Copy));
    }

    #[test]
    fn a_step_passes_over_a_parameter_gone_after_a_reload() {
        let mut app = asking();
        let edit = |name: &str| Edit {
            name: name.to_owned(),
            before: Some(Value::Number(4.0)),
            after: None,
        };
        app.panel
            .edits()
            .reset(vec![edit("test:gone"), edit("test:size")]);
        app.act(Action::Undo, Instant::now());
        assert_eq!(param(&app, 0), 5.0_f32.to_bits());
        assert_eq!(param(&app, 1), 4.0_f32.to_bits());
        app.act(Action::Redo, Instant::now());
        assert_eq!(param(&app, 1), 2.0_f32.to_bits());
    }

    #[test]
    fn letting_the_cursor_go_makes_the_panel_due() {
        let mut app = measured_app(&measured_spec());
        let now = Instant::now();
        // A run of the panel would leave it waiting.
        app.panel.set_visible(true);
        let cache = ChunkCache::new(app.runner.world().inner().registry(), app.runner.jobs());
        let timer = FrameTimer::new();
        for _ in 0..3 {
            let _ = app.panel.run(
                now,
                egui::RawInput::default(),
                &mut app.runner,
                &mut app.metrics,
                &mut [],
                Shown {
                    tuning: &app.tuning,
                    readings: timer.readings(),
                    failed: Failed::default(),
                    chunks: &cache,
                    game: None,
                    save: None,
                },
            );
            app.panel.painted();
        }
        assert!(!app.panel.due(now));
        app.release_cursor();
        assert!(app.panel.due(now));
    }

    #[test]
    fn a_measured_app_shows_the_panel_only_if_the_benchmark_asks() {
        for panel in [false, true] {
            let app = measured_app(&Benchmark {
                panel,
                ..measured_spec()
            });
            assert_eq!(app.panel.is_visible(), panel);
        }
    }

    // No keyboard case: winit's `KeyEvent` cannot be built outside winit.
    #[test]
    fn the_mouse_is_the_users_input_and_a_redraw_is_not() {
        let device_id = DeviceId::dummy();
        for event in [
            WindowEvent::CursorMoved {
                device_id,
                position: PhysicalPosition::new(1.0, 1.0),
            },
            WindowEvent::MouseInput {
                device_id,
                state: ElementState::Released,
                button: MouseButton::Left,
            },
            WindowEvent::MouseWheel {
                device_id,
                delta: MouseScrollDelta::LineDelta(0.0, 1.0),
                phase: TouchPhase::Moved,
            },
        ] {
            assert!(is_users_input(&event), "{event:?}");
        }
        for event in [
            WindowEvent::RedrawRequested,
            WindowEvent::Focused(false),
            WindowEvent::CloseRequested,
        ] {
            assert!(!is_users_input(&event), "{event:?}");
        }
    }

    #[test]
    fn files_are_watched_only_when_asked_for_and_never_on_the_web() {
        assert!(watches_files(true, false));
        assert!(!watches_files(false, false));
        assert!(!watches_files(true, true));
        assert!(!watches_files(false, true));
    }

    #[test]
    fn a_game_with_no_texture_file_has_nothing_to_watch() {
        let missing = "no/such/file.png".to_owned();
        let defs = [def("test:a", None), def("test:b", Some(missing))];
        assert!(TextureWatch::new(&defs).is_none());
    }

    #[test]
    fn a_saved_file_reaches_its_layer_and_a_failure_lasts_until_it_loads() {
        let dir = TempDir::new("textures");
        let path = dir.0.join("b.png");
        fs::write(&path, png(4, 255)).unwrap();
        let file = path.to_str().expect("a UTF-8 temp directory").to_owned();
        // The texture with no file comes first, so that the watcher's index
        // and the layer differ.
        let defs = [def("test:a", None), def("test:b", Some(file))];
        let mut array = textures::decode(&defs).unwrap();
        let before = array.clone();
        let mut failures = ReloadFailures::default();
        let mut watch = TextureWatch::new(&defs).expect("one file to watch");

        let start = Instant::now();
        let mut polls = 0;
        // A change is reported by the second check that sees it.
        let mut settle = |array: &mut TextureArray, failures: &mut ReloadFailures| {
            let mut changed = false;
            for _ in 0..2 {
                polls += 1;
                changed |= watch.reload(start + POLL_INTERVAL * polls, array, failures);
            }
            changed
        };

        fs::write(&path, b"not a picture").unwrap();
        assert!(!settle(&mut array, &mut failures));
        assert_eq!(array, before);
        let failure = &failures.as_slice()[0];
        assert_eq!(failure.name, "test:b");
        assert!(failure.message.contains("PNG"), "{}", failure.message);

        fs::write(&path, png(8, 0)).unwrap();
        assert!(!settle(&mut array, &mut failures));
        assert_eq!(array, before);
        assert_eq!(failures.as_slice().len(), 1);
        assert!(failures.as_slice()[0].message.contains("side 8"));

        fs::write(&path, png(4, 0)).unwrap();
        assert!(settle(&mut array, &mut failures));
        assert_eq!(array.level(0, 0), before.level(0, 0));
        assert_eq!(array.level(1, 0), [0, 0, 0, 255].repeat(16));
        assert!(failures.as_slice().is_empty());
    }
}
