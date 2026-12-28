//! What runs the debug panel around [`panel::show`]: the egui context and its
//! frame, the loop's own metrics, and the routing of input between the panel
//! and the game.
//!
//! The window and [`screenshot`](super::screenshot) both use [`DebugPanel`] and
//! [`FrameTimer`], so they cannot measure or draw differently. Only the window
//! has input, so only it uses the routing functions.

use std::time::Duration;

use hive_diagnostics::{Instant, Metrics, Settings, Stopwatch};
use hive_platform::window::winit::keyboard::KeyCode;
use hive_render::UiFrame;
use hive_render::egui::{self, ClippedPrimitive, TexturesDelta};

use super::chunks::ChunkCache;
use super::drawing::is_large;
use super::history::FrameHistory;
use super::map::{self, ChunkMap};
use super::modules::GameStatus;
use super::panel::{
    self, FRAME, FRAME_WORK, JOBS_MESSAGES, JOBS_THREADS, PanelData, ReloadFailure, SIM_TICKS,
    SavePanel, UI, WORLDGEN, WORLDGEN_CHUNKS,
};
use crate::{ParamId, Program, Runner, TickRate};

/// The key that shows and hides the panel: the one left of `1`, by physical
/// position (so `'` on an ABNT2 keyboard). It is not a [`Button`](crate::Button),
/// so no game can bind it, and it reaches neither egui nor the game.
pub(super) const TOGGLE_KEY: KeyCode = KeyCode::Backquote;

/// Whether `code` is the key that shows and hides the panel.
pub(super) fn is_toggle_key(code: KeyCode) -> bool {
    code == TOGGLE_KEY
}

/// Whether a key event goes to egui, when the panel is shown. Tab never does:
/// egui would move its focus into the panel, taking every key from the game
/// until the user clicks away, and a game's Tab is its own. The toggle key
/// never does either.
pub(super) fn key_to_egui(code: KeyCode) -> bool {
    code != KeyCode::Tab && !is_toggle_key(code)
}

/// Whether a key event reaches the game, given whether an egui text field has
/// the focus. A release always does, so that a key pressed before the field
/// took the focus does not stay down (the collector ignores releases of keys
/// that are not held). A press does unless a text field is being typed into.
/// The toggle key never does.
pub(super) fn key_to_game(code: KeyCode, down: bool, text_field_focused: bool) -> bool {
    !is_toggle_key(code) && (!down || !text_field_focused)
}

/// Whether a mouse button event reaches the game, given whether egui consumed
/// it. A release always does, for the same reason as a key's; a press does
/// unless egui took it (the pointer is over the panel).
pub(super) fn mouse_to_game(down: bool, consumed_by_egui: bool) -> bool {
    !down || !consumed_by_egui
}

/// Sets the gauge `worldgen.chunks` for the open frame: the chunks generated
/// in it, from the world's running total before its ticks (`before`) and after
/// them (`total`). A world that never generated anything has no gauge, so the
/// panel of a game without terrain does not list it.
pub(super) fn record_chunks_generated(metrics: &mut Metrics, before: u64, total: u64) {
    if total > 0 {
        metrics.gauge(WORLDGEN_CHUNKS, total - before);
    }
}

/// Records `worldgen` for the open frame: the time the jobs took for the chunks
/// taken in it, from the world's running total before its ticks (`before`) and
/// after them (`total`). A frame that took none records nothing.
pub(super) fn record_worldgen_time(metrics: &mut Metrics, before: Duration, total: Duration) {
    let taken = total.saturating_sub(before);
    if !taken.is_zero() {
        metrics.record(WORLDGEN, taken);
    }
}

/// Sets the gauge `jobs.threads` for the open frame: the threads, or on the web
/// the workers, that take jobs now (`Jobs::threads`).
pub(super) fn record_job_threads(metrics: &mut Metrics, threads: usize) {
    metrics.gauge(JOBS_THREADS, threads as u64);
}

/// Records `jobs.messages` for the open frame: the time taken by the workers'
/// messages that arrived since the last frame. A frame after none records
/// nothing, as every frame on native.
pub(super) fn record_message_time(metrics: &mut Metrics, time: Duration) {
    if !time.is_zero() {
        metrics.record(JOBS_MESSAGES, time);
    }
}

/// The loop's own metrics for one frame: `frame` (the gap between two
/// redraws), `frame.work` and `sim.ticks`, and the closing of the frame.
///
/// The window and the screenshot call [`begin`](Self::begin) at the start of a
/// frame and [`end`](Self::end) at its end, and record the rest (`sim`,
/// `present`, `ui`, `render`) in between.
#[derive(Debug, Default)]
pub(super) struct FrameTimer {
    /// Where the previous frame started, if the gap since then is a frame time.
    previous: Option<Instant>,
    /// Where the open frame started.
    start: Option<Instant>,
    /// Every `frame` time recorded, for the panel's graph. Here, so that the
    /// graph and the metric cannot disagree.
    history: FrameHistory,
}

impl FrameTimer {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Starts a frame at `now`: records `frame`, the time since the previous
    /// frame started, in `metrics` and the history, unless there is none to
    /// measure from (this is the first, or the first since
    /// [`forget`](Self::forget)).
    pub(super) fn begin(&mut self, metrics: &mut Metrics, now: Instant) {
        if let Some(previous) = self.previous {
            let time = now.saturating_duration_since(previous);
            metrics.record(FRAME, time);
            self.history.push(time);
        }
        self.start = Some(now);
    }

    /// Ends the frame: records `frame.work` (from `begin` to now) and the
    /// ticks it ran, and closes the metrics' frame. The next frame measures
    /// its gap from this one's start, unless `keep` is false.
    ///
    /// Without a `begin` before it, no `frame.work` is recorded.
    pub(super) fn end(&mut self, metrics: &mut Metrics, ticks: u32, keep: bool) {
        let now = Instant::now();
        let start = self.start.take();
        if let Some(start) = start {
            metrics.record(FRAME_WORK, now.saturating_duration_since(start));
        }
        metrics.gauge(SIM_TICKS, u64::from(ticks));
        metrics.end_frame(now);
        self.previous = start.filter(|_| keep);
    }

    /// The next frame's gap is not a frame time: the loop slept, or was
    /// hidden, in between.
    pub(super) fn forget(&mut self) {
        self.previous = None;
    }

    /// The last frame times.
    pub(super) fn history(&self) -> &FrameHistory {
        &self.history
    }
}

/// The shaders and textures whose last reload failed, which the panel lists
/// in red.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Failed<'a> {
    pub(super) shaders: &'a [ReloadFailure],
    pub(super) textures: &'a [ReloadFailure],
}

/// What the loop knows and the panel shows, besides the metrics and the game.
#[derive(Debug)]
pub(super) struct Shown<'a, 's> {
    /// The last frame times, for the graph.
    pub(super) history: &'a FrameHistory,
    /// The reloads listed in red.
    pub(super) failed: Failed<'a>,
    /// The geometry of the chunks, which the panel's map of a streamed world
    /// reads.
    pub(super) chunks: &'a ChunkCache,
    /// The group `game` of a hosted game; `None` for a linked one.
    pub(super) game: Option<&'a GameStatus>,
    /// The group `save`; `None` without a save.
    pub(super) save: Option<SavePanel<'a, 's>>,
}

/// What the panel drew in one frame, ready for `render` to paint.
///
/// `render` applies its texture changes on every call, drawn or skipped, so
/// dropping the frame after the call is right; the drop clears them, which
/// egui's debug check asks for.
pub(super) struct PanelFrame {
    primitives: Vec<ClippedPrimitive>,
    textures: TexturesDelta,
    pixels_per_point: f32,
    /// What egui wants of the platform (the cursor); only the window has one.
    pub(super) platform_output: egui::PlatformOutput,
}

impl PanelFrame {
    /// The frame as `render` takes it.
    pub(super) fn ui(&self) -> UiFrame<'_> {
        UiFrame {
            primitives: &self.primitives,
            textures: &self.textures,
            pixels_per_point: self.pixels_per_point,
        }
    }
}

impl Drop for PanelFrame {
    fn drop(&mut self) {
        // A render that failed leaves them unapplied, and then the loop ends:
        // egui's panic about that would hide the real error.
        self.textures.clear();
    }
}

/// The egui context of the debug panel, and the running of it.
pub(super) struct DebugPanel {
    ctx: egui::Context,
    /// Shown or hidden by the toggle key. Starts shown.
    visible: bool,
    tick_rate: TickRate,
    /// The parameters' values before and after the panel ran; kept to reuse
    /// their storage.
    before: Vec<f32>,
    after: Vec<f32>,
}

impl DebugPanel {
    pub(super) fn new(tick_rate: TickRate) -> Self {
        let ctx = egui::Context::default();
        // A debug panel opens and closes at once: no animations to wait for,
        // so a screenshot taken a few frames in shows the finished panel.
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        Self {
            ctx,
            visible: true,
            tick_rate,
            before: Vec::new(),
            after: Vec::new(),
        }
    }

    /// The context, for `egui_winit::State`, which feeds it.
    pub(super) fn context(&self) -> &egui::Context {
        &self.ctx
    }

    /// Whether the panel is shown. A hidden one is not run and gets no events.
    pub(super) fn is_visible(&self) -> bool {
        self.visible
    }

    pub(super) fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Whether an egui text field has the keyboard focus.
    pub(super) fn text_field_focused(&self) -> bool {
        self.ctx.text_edit_focused()
    }

    /// Takes the keyboard focus from whatever has it, as hiding the panel
    /// must: a field that kept it would swallow the game's keys unseen.
    pub(super) fn clear_focus(&self) {
        self.ctx.memory_mut(egui::Memory::stop_text_input);
    }

    /// Runs the panel for one frame on `input`: shows `metrics`, `settings`,
    /// the game's parameters and what is in `shown` (with the map's window, if
    /// the world streams), delivers a changed parameter to the game through
    /// `runner` (it reaches the next tick), and tessellates.
    ///
    /// Records `ui`, the time of all that, in `metrics`; the panel itself
    /// reads the frames closed before this one.
    pub(super) fn run<P: Program>(
        &mut self,
        input: egui::RawInput,
        runner: &mut Runner<P>,
        metrics: &mut Metrics,
        settings: &mut [&mut dyn Settings],
        shown: Shown<'_, '_>,
    ) -> PanelFrame {
        let stopwatch = Stopwatch::start();
        let mut output = self.show(input, runner, metrics, settings, shown);

        let primitives = self
            .ctx
            .tessellate(std::mem::take(&mut output.shapes), output.pixels_per_point);
        let frame = PanelFrame {
            primitives,
            textures: std::mem::take(&mut output.textures_delta),
            pixels_per_point: output.pixels_per_point,
            platform_output: std::mem::take(&mut output.platform_output),
        };
        metrics.record(UI, stopwatch.elapsed());
        frame
    }

    /// [`run`](Self::run) up to egui's output, whose shapes still hold the
    /// text drawn, so that a test can read what the panel said.
    fn show<P: Program>(
        &mut self,
        input: egui::RawInput,
        runner: &mut Runner<P>,
        metrics: &Metrics,
        settings: &mut [&mut dyn Settings],
        shown: Shown<'_, '_>,
    ) -> egui::FullOutput {
        let count = runner.simulation().params().len();
        self.before.clear();
        self.before
            .extend((0..count).map(|index| runner.param_value(param_id(index))));
        self.after.clone_from(&self.before);

        // Read here, inside what `ui` times.
        let map = ChunkMap::new(runner.world(), shown.chunks);
        let mut data = PanelData {
            metrics,
            history: shown.history,
            settings,
            large_world: is_large(runner.world().inner()),
            streamed: runner.world().stream_center().is_some(),
            params: runner.simulation().params(),
            values: &mut self.after,
            tick_rate: self.tick_rate,
            tick: runner.tick(),
            shader_errors: shown.failed.shaders,
            texture_errors: shown.failed.textures,
            game: shown.game,
            save: shown.save,
        };
        let output = self.ctx.run_ui(input, |ui| {
            panel::show(ui.ctx(), &mut data);
            if let Some(map) = &map {
                map::show(ui.ctx(), map);
            }
        });
        for (index, value) in changed(&self.before, &self.after) {
            runner.input_param(param_id(index), value);
        }
        output
    }
}

/// The parameter at position `index` of the game's declarations.
fn param_id(index: usize) -> ParamId {
    // A game declares at most 32 (`MAX_PARAMS`), so this fits a `u8`.
    ParamId::new(index as u8)
}

/// The parameters whose value differs between `before` and `after`, as
/// `(position, new value)`. Compared bit for bit: the panel writes a value
/// back only when the user edits it.
fn changed<'a>(before: &'a [f32], after: &'a [f32]) -> impl Iterator<Item = (usize, f32)> + 'a {
    before
        .iter()
        .zip(after)
        .enumerate()
        .filter(|(_, (old, new))| old.to_bits() != new.to_bits())
        .map(|(index, (_, &new))| (index, new))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use hive_jobs::Jobs;

    use super::super::chunks::ChunkCache;
    use super::super::drawing::ChunkSettings;
    use super::*;
    use crate::Game;
    use crate::{
        BlockDef, BlockId, Frame, PresentInput, Setup, SetupError, StreamArea, TerrainDef,
        TickInput, World, WorldGenDef, WorldPos,
    };

    #[test]
    fn the_toggle_key_reaches_neither_egui_nor_the_game() {
        assert!(is_toggle_key(KeyCode::Backquote));
        assert!(!key_to_egui(KeyCode::Backquote));
        for (down, focused) in [(true, false), (true, true), (false, false), (false, true)] {
            assert!(!key_to_game(KeyCode::Backquote, down, focused));
        }
    }

    #[test]
    fn tab_never_reaches_egui_and_other_keys_do() {
        assert!(!key_to_egui(KeyCode::Tab));
        for code in [
            KeyCode::Space,
            KeyCode::KeyA,
            KeyCode::Enter,
            KeyCode::Escape,
        ] {
            assert!(key_to_egui(code), "{code:?}");
        }
    }

    #[test]
    fn a_key_reaches_the_game_unless_a_text_field_has_the_focus() {
        assert!(key_to_game(KeyCode::Space, true, false));
        assert!(!key_to_game(KeyCode::Space, true, true));
        // Tab is the game's own.
        assert!(key_to_game(KeyCode::Tab, true, false));
    }

    #[test]
    fn a_key_release_always_reaches_the_game() {
        assert!(key_to_game(KeyCode::Space, false, false));
        assert!(key_to_game(KeyCode::Space, false, true));
    }

    #[test]
    fn a_consumed_mouse_press_is_dropped_and_a_release_always_passes() {
        assert!(mouse_to_game(true, false));
        assert!(!mouse_to_game(true, true));
        assert!(mouse_to_game(false, false));
        assert!(mouse_to_game(false, true));
    }

    #[test]
    fn only_a_changed_parameter_is_delivered() {
        let before = [0.5, 0.25, f32::NAN, 1.0];
        let after = [0.5, 0.75, f32::NAN, 0.0];
        // A NaN that did not change is not a change; bit-equal values aren't.
        assert_eq!(
            changed(&before, &after).collect::<Vec<_>>(),
            [(1, 0.75), (3, 0.0)]
        );
        assert_eq!(changed(&before, &before).count(), 0);
    }

    #[test]
    fn the_timer_records_the_gap_between_frames_but_not_before_the_first() {
        let mut metrics = Metrics::new();
        let mut timer = FrameTimer::new();
        let start = Instant::now();
        timer.begin(&mut metrics, start);
        timer.end(&mut metrics, 2, true);
        assert!(metrics.timing(FRAME).is_none(), "no predecessor yet");
        assert_eq!(metrics.frames(), 1);

        timer.begin(&mut metrics, start + Duration::from_millis(16));
        timer.end(&mut metrics, 0, true);
        let frame = metrics.timing(FRAME).expect("the second frame has a gap");
        assert_eq!((frame.mean, frame.frames), (Duration::from_millis(16), 1));
        // `frame.work` and `sim.ticks` are recorded in every frame.
        assert_eq!(metrics.timing(FRAME_WORK).expect("work").frames, 2);
        let ticks = metrics.gauges().find(|&(metric, _)| metric == SIM_TICKS);
        let ticks = ticks.expect("sim.ticks").1;
        assert_eq!((ticks.last, ticks.max), (0, 2));
    }

    /// Streams one layer of terrain around the origin.
    struct Terrain;

    impl Game for Terrain {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            setup.block(&BlockDef::new("test:stone"))?;
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, world: &mut World) {
            // The one block declared has the id after air's.
            let stone = BlockId::new(1);
            let def = WorldGenDef {
                seed: 1,
                terrain: TerrainDef {
                    base_height: 0.0,
                    amplitude: 8.0,
                    wavelength: 64.0,
                    octaves: 1,
                    roughness: 0.5,
                    soil_depth: 1,
                    surface: stone,
                    soil: stone,
                    rock: stone,
                },
            };
            let area = StreamArea {
                center: WorldPos::new(0, 0, 0),
                radius: 3,
            };
            world.stream(&def, &area).expect("valid");
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn the_chunks_gauge_counts_every_tick_of_the_frame() {
        // Inline, so that the test decides when the jobs run.
        let mut runner = Runner::with_jobs(Terrain, TickRate::DEFAULT, Jobs::inline()).unwrap();
        let mut metrics = Metrics::new();
        let gauge = |metrics: &Metrics| {
            metrics
                .gauges()
                .find(|&(metric, _)| metric == WORLDGEN_CHUNKS)
                .map(|(_, stats)| (stats.last, stats.max))
        };
        let mut frame = |metrics: &mut Metrics, millis| {
            let before = runner.world().chunks_generated();
            let ticks = runner.frame(Duration::from_millis(millis));
            record_chunks_generated(metrics, before, runner.world().chunks_generated());
            runner.run_jobs(Duration::MAX);
            metrics.end_frame(Instant::now());
            ticks
        };

        // No tick yet, so nothing was ever generated: no gauge.
        assert_eq!(frame(&mut metrics, 0), 0);
        assert_eq!(gauge(&metrics), None);
        // Three ticks of 33 ms in one frame: the jobs run after them.
        assert_eq!(frame(&mut metrics, 101), 3);
        assert_eq!(gauge(&metrics), None);
        // 256 chunks were being generated; the ticks of one frame take them
        // all, 64 mixed ones at most each.
        assert_eq!(frame(&mut metrics, 101), 3);
        assert_eq!(gauge(&metrics), Some((256, 256)));
        // The last of the 257 chunks within 4 of the centre's, and then none.
        assert_eq!(frame(&mut metrics, 101), 3);
        assert_eq!(gauge(&metrics), Some((1, 256)));
        assert_eq!(frame(&mut metrics, 101), 3);
        assert_eq!(gauge(&metrics), Some((0, 256)));
    }

    /// Whether some text of `shape` contains `wanted`.
    fn says(shape: &egui::Shape, wanted: &str) -> bool {
        match shape {
            egui::Shape::Text(text) => text.galley.text().contains(wanted),
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| says(shape, wanted)),
            _ => false,
        }
    }

    /// Writes a block into nine chunks of a world that does not stream.
    struct Large;

    impl Game for Large {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            setup.block(&BlockDef::new("test:stone"))?;
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, world: &mut World) {
            let stone = BlockId::new(1);
            let edits: Vec<_> = (0..9)
                .map(|i| (WorldPos::new(i * 32, 0, 0), stone))
                .collect();
            world.set_blocks(&edits).expect("loaded everywhere");
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    /// Whether the panel of `runner`'s game says `wanted`.
    fn panel_says<P: Program>(
        panel: &mut DebugPanel,
        runner: &mut Runner<P>,
        wanted: &str,
    ) -> bool {
        let mut chunks = ChunkSettings::default();
        let cache = ChunkCache::new(runner.world().inner().registry(), runner.jobs());
        // egui only lays a new window out in its first frame.
        let [_, mut output] = [(); 2].map(|()| {
            let mut output = panel.show(
                egui::RawInput::default(),
                runner,
                &Metrics::new(),
                &mut [&mut chunks],
                Shown {
                    game: None,
                    history: &FrameHistory::default(),
                    failed: Failed::default(),
                    chunks: &cache,
                    save: None,
                },
            );
            // Nothing paints it; clearing is what egui's debug check asks.
            output.textures_delta.clear();
            output
        });
        std::mem::take(&mut output.shapes)
            .iter()
            .any(|clipped| says(&clipped.shape, wanted))
    }

    #[test]
    fn the_panel_is_told_from_the_world_that_it_is_large() {
        let mut runner = Runner::with_jobs(Large, TickRate::DEFAULT, Jobs::inline()).unwrap();
        let mut panel = DebugPanel::new(TickRate::DEFAULT);
        let line = "over 8 chunks";
        assert!(!panel_says(&mut panel, &mut runner, line), "no chunks yet");
        runner.step();
        assert!(panel_says(&mut panel, &mut runner, line), "nine chunks");
    }

    #[test]
    fn the_panel_is_told_from_the_world_that_it_streams() {
        let mut runner = Runner::with_jobs(Terrain, TickRate::DEFAULT, Jobs::inline()).unwrap();
        let mut panel = DebugPanel::new(TickRate::DEFAULT);
        let lines = [
            "streamed world: cubes, naive drawn as greedy",
            "streamed world: no remesh every frame",
        ];
        for line in lines {
            assert!(!panel_says(&mut panel, &mut runner, line), "no request yet");
        }
        // Said as soon as the game asks, before any chunk arrives.
        runner.step();
        for line in lines {
            assert!(panel_says(&mut panel, &mut runner, line), "{line}");
        }
        assert!(!panel_says(&mut panel, &mut runner, "over 8 chunks"));
    }

    #[test]
    fn the_map_is_drawn_beside_the_panel_only_for_a_streamed_world() {
        let mut runner = Runner::with_jobs(Large, TickRate::DEFAULT, Jobs::inline()).unwrap();
        let mut panel = DebugPanel::new(TickRate::DEFAULT);
        runner.step();
        for text in ["waiting", "generating"] {
            assert!(!panel_says(&mut panel, &mut runner, text), "no stream");
        }
        let mut runner = Runner::with_jobs(Terrain, TickRate::DEFAULT, Jobs::inline()).unwrap();
        let mut panel = DebugPanel::new(TickRate::DEFAULT);
        runner.step();
        for text in [
            "waiting",
            "generating",
            "not meshed",
            "drawn",
            "nothing to draw",
            "edited",
        ] {
            assert!(panel_says(&mut panel, &mut runner, text), "{text}");
        }
    }

    #[test]
    fn worldgen_is_timed_only_in_a_frame_that_took_chunks() {
        let mut metrics = Metrics::new();
        record_worldgen_time(
            &mut metrics,
            Duration::from_millis(3),
            Duration::from_millis(3),
        );
        metrics.end_frame(Instant::now());
        assert!(metrics.timing(WORLDGEN).is_none());
        record_worldgen_time(
            &mut metrics,
            Duration::from_millis(3),
            Duration::from_millis(5),
        );
        metrics.end_frame(Instant::now());
        let timing = metrics.timing(WORLDGEN).expect("recorded");
        assert_eq!((timing.frames, timing.max), (1, Duration::from_millis(2)));
    }

    #[test]
    fn messages_are_timed_only_in_a_frame_after_some() {
        let mut metrics = Metrics::new();
        record_message_time(&mut metrics, Duration::ZERO);
        metrics.end_frame(Instant::now());
        assert!(metrics.timing(JOBS_MESSAGES).is_none());
        record_message_time(&mut metrics, Duration::from_millis(2));
        metrics.end_frame(Instant::now());
        let timing = metrics.timing(JOBS_MESSAGES).expect("recorded");
        assert_eq!((timing.frames, timing.max), (1, Duration::from_millis(2)));
    }

    #[test]
    fn the_threads_are_a_gauge_of_every_frame_zero_included() {
        let mut metrics = Metrics::new();
        for threads in [4, 0] {
            record_job_threads(&mut metrics, threads);
            metrics.end_frame(Instant::now());
            let gauge = metrics
                .last_frame_gauges()
                .find(|&(metric, _)| metric == JOBS_THREADS);
            assert_eq!(gauge.map(|(_, value)| value), Some(threads as u64));
        }
    }

    #[test]
    fn a_frame_after_a_forgotten_one_has_no_gap() {
        let mut metrics = Metrics::new();
        let mut timer = FrameTimer::new();
        let start = Instant::now();
        timer.begin(&mut metrics, start);
        // Hidden: the next gap would be the wait between hidden frames.
        timer.end(&mut metrics, 0, false);
        timer.begin(&mut metrics, start + Duration::from_millis(100));
        timer.end(&mut metrics, 0, true);
        assert!(metrics.timing(FRAME).is_none());

        // The one after a visible frame measures again.
        timer.begin(&mut metrics, start + Duration::from_millis(116));
        timer.end(&mut metrics, 0, true);
        assert_eq!(metrics.timing(FRAME).expect("gap").frames, 1);

        // `forget` is what the loop calls when it sleeps.
        timer.forget();
        timer.begin(&mut metrics, start + Duration::from_mins(1));
        timer.end(&mut metrics, 0, true);
        assert_eq!(metrics.timing(FRAME).expect("gap").frames, 1);
    }

    #[test]
    fn the_history_holds_the_frame_times_the_metric_records() {
        let mut metrics = Metrics::new();
        let mut timer = FrameTimer::new();
        let start = Instant::now();
        let ms = Duration::from_millis;
        for (at, keep) in [(0, true), (16, true), (46, false), (900, true), (920, true)] {
            timer.begin(&mut metrics, start + ms(at));
            timer.end(&mut metrics, 0, keep);
        }
        // Not the first frame, nor the one after the forgotten gap.
        let recorded: Vec<_> = timer.history().times().collect();
        assert_eq!(recorded, [ms(16), ms(30), ms(20)]);
    }

    #[test]
    fn ending_a_frame_never_begun_records_no_work() {
        let mut metrics = Metrics::new();
        let mut timer = FrameTimer::new();
        timer.end(&mut metrics, 1, true);
        assert!(metrics.timing(FRAME_WORK).is_none());
        assert_eq!(metrics.frames(), 1);
    }
}
