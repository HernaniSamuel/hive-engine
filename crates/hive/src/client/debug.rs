//! What runs the debug panel around [`panel::show`]: the egui context and its
//! frame, the loop's own metrics, and the routing of input between the panel
//! and the game.
//!
//! The window and [`screenshot`](super::screenshot) both use [`DebugPanel`] and
//! [`FrameTimer`], so they cannot measure or draw differently. Only the window
//! has input, so only it uses the routing functions.
//!
//! Laying the panel out costs far more than painting it, so [`DebugPanel`]
//! keeps what it drew and the window runs it again only when it is
//! [`due`](DebugPanel::due): touched, asked for by egui, or `REDRAW` old. The
//! screenshot runs it in every render.
//!
//! [`FrameTimer`] also gives the metrics of each frame it closes to the
//! [`Readings`] that the panel draws.

use std::time::Duration;

use hive_diagnostics::{Instant, Metrics, Settings, Stopwatch};
use hive_platform::window::winit::event::WindowEvent;
use hive_platform::window::winit::keyboard::KeyCode;
use hive_render::UiFrame;
use hive_render::egui::{self, ClippedPrimitive, TexturesDelta};

use super::biome_map::Source;
use super::chunks::ChunkCache;
use super::edits::{self, Edits, Sets};
use super::map::ChunkMap;
use super::modules::GameStatus;
use super::panel::{
    self, Action, Copied, Drawn, FRAME, FRAME_WORK, JOBS_MESSAGES, JOBS_THREADS, PanelData,
    PanelState, ReloadFailure, SIM_TICKS, SavePanel, UI, WORLDGEN, WORLDGEN_CHUNKS,
};
use super::readings::Readings;
use super::tuning::{Tuning, ValueState};
use crate::{ParamId, Program, Runner, TickRate};

/// The key that shows and hides the panel: the one left of `1`, by physical
/// position (so `'` on an ABNT2 keyboard). It is not a [`Button`](crate::Button),
/// so no game can bind it, and it reaches neither egui nor the game.
pub(super) const TOGGLE_KEY: KeyCode = KeyCode::Backquote;

/// The longest a shown panel keeps its picture before it runs again (the M18b
/// plan), so it runs at least about 10 times a second, enough for numbers that
/// change 4 times a second. A touch or a shorter `repaint_delay` of egui's
/// adds runs: this is no upper bound on them.
pub(super) const REDRAW: Duration = Duration::from_millis(100);

/// How long the button `copy state` says how a copy went (the M18c plan).
const COPIED_FOR: Duration = Duration::from_secs(2);

/// Whether `code` is the key that shows and hides the panel.
pub(super) fn is_toggle_key(code: KeyCode) -> bool {
    code == TOGGLE_KEY
}

/// Whether a key event goes to egui, when the panel is shown. Tab never does:
/// egui would move its focus into the panel, taking every key from the game
/// until the user clicks away, and a game's Tab is its own. The toggle key
/// never does either. A press goes only while a text field is being typed
/// into: egui asks for another run after one that had any event, so a held
/// key, which repeats, would lay the panel out on nearly every frame. A
/// release always goes.
pub(super) fn key_to_egui(code: KeyCode, down: bool, text_field_focused: bool) -> bool {
    code != KeyCode::Tab && !is_toggle_key(code) && (!down || text_field_focused)
}

/// Whether `event`, once egui was given it, makes the panel due at once: a
/// pointer event, a key or text while a text field is being typed into, or a
/// change of the window's size, scale or focus. Not `egui_winit`'s `repaint`,
/// which is true for a redraw request too, so for every frame.
pub(super) fn touches_panel(event: &WindowEvent, text_field_focused: bool) -> bool {
    match event {
        WindowEvent::CursorMoved { .. }
        | WindowEvent::CursorLeft { .. }
        | WindowEvent::MouseInput { .. }
        | WindowEvent::MouseWheel { .. }
        | WindowEvent::Touch(_)
        | WindowEvent::PinchGesture { .. }
        | WindowEvent::PanGesture { .. }
        | WindowEvent::RotationGesture { .. }
        | WindowEvent::Resized(_)
        | WindowEvent::ScaleFactorChanged { .. }
        | WindowEvent::Focused(_) => true,
        WindowEvent::KeyboardInput { .. } | WindowEvent::Ime(_) => text_field_focused,
        _ => false,
    }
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
/// panel of a game without terrain shows its row without a number.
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
    /// The metrics of the frames closed, as the panel shows them.
    readings: Readings,
}

impl FrameTimer {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Starts a frame at `now`: records `frame`, the time since the previous
    /// frame started, in `metrics`, unless there is none to measure from (this
    /// is the first, or the first since [`forget`](Self::forget)).
    pub(super) fn begin(&mut self, metrics: &mut Metrics, now: Instant) {
        if let Some(previous) = self.previous {
            metrics.record(FRAME, now.saturating_duration_since(previous));
        }
        self.start = Some(now);
    }

    /// Ends the frame: records `frame.work` (from `begin` to now) and the
    /// ticks it ran, closes the metrics' frame and gives it to the readings
    /// ([`Readings::take`]). The next frame measures its gap from this one's
    /// start, unless `keep` is false.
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
        self.readings.take(now, metrics);
        self.previous = start.filter(|_| keep);
    }

    /// The next frame's gap is not a frame time: the loop slept, or was
    /// hidden, in between.
    pub(super) fn forget(&mut self) {
        self.previous = None;
    }

    /// The rows of the metrics, for the panel.
    pub(super) fn readings(&self) -> &Readings {
        &self.readings
    }

    /// Reads the numbers of `metrics` now, not when they are next due: for the
    /// screenshot, whose frames end faster than the readings refresh.
    pub(super) fn refresh_readings(&mut self, metrics: &Metrics) {
        self.readings.refresh(metrics);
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
    /// What knows the state of each value.
    pub(super) tuning: &'a Tuning,
    /// The rows of the metrics.
    pub(super) readings: &'a Readings,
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

/// What the panel drew in its last run, ready for `render` to paint, more
/// than once if the panel is not due.
///
/// `render` applies its texture changes on every call, drawn or skipped, and
/// egui sends each change once: [`DebugPanel::painted`] clears them after the
/// first. The drop clears what is left, which egui's debug check asks for.
struct PanelFrame {
    primitives: Vec<ClippedPrimitive>,
    textures: TexturesDelta,
    pixels_per_point: f32,
    /// A `render` took it: the next may keep what it uploaded
    /// ([`UiFrame::unchanged`]).
    painted: bool,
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
    /// What the panel remembers from one run to the next.
    state: PanelState,
    /// What the last run drew, painted until the next one.
    kept: Option<PanelFrame>,
    /// From when the panel is due again; `None` at once (never run, or
    /// touched since).
    next: Option<Instant>,
    /// The parameters' values before and after the panel ran; kept to reuse
    /// their storage.
    before: Vec<f32>,
    after: Vec<f32>,
    /// The state of every value before the panel ran and after it; kept to
    /// reuse their storage.
    states: Vec<ValueState>,
    states_after: Vec<ValueState>,
    /// The two sets of values, with the steps of undo and redo of each.
    sets: Sets,
    /// When the button `copy state` began to say how a copy went.
    copied_at: Option<Instant>,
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
            state: PanelState::default(),
            kept: None,
            next: None,
            before: Vec::new(),
            after: Vec::new(),
            states: Vec::new(),
            states_after: Vec::new(),
            sets: Sets::default(),
            copied_at: None,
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

    /// Shows or hides the panel. Either way what was drawn is dropped and the
    /// panel is due: it is stale by the time it is shown again.
    pub(super) fn set_visible(&mut self, visible: bool) {
        // What a hand did before the panel went is a step of its own.
        self.sets.edits.close();
        self.visible = visible;
        self.kept = None;
        self.touch();
    }

    /// The steps of undo and redo of the set in force, which whoever carries
    /// out an [`Action`] takes from and adds to.
    pub(super) fn edits(&mut self) -> &mut Edits {
        &mut self.sets.edits
    }

    /// The sets of values, which whoever carries out an [`Action`] changes.
    pub(super) fn sets(&mut self) -> &mut Sets {
        &mut self.sets
    }

    /// The simulation's rate, which the panel shows.
    pub(super) fn tick_rate(&self) -> TickRate {
        self.tick_rate
    }

    /// What the last run showed ([`PanelState::shown`]).
    pub(super) fn shown(&self) -> Option<Drawn<'_>> {
        self.state.shown()
    }

    /// The sets of values, to read.
    pub(super) fn compared_sets(&self) -> &Sets {
        &self.sets
    }

    /// Has the button `copy state` say how the copy made at `now` went, for
    /// `COPIED_FOR`.
    pub(super) fn copied(&mut self, how: Copied, now: Instant) {
        self.state.copied = Some(how);
        self.copied_at = Some(now);
        self.touch();
    }

    /// Whether the panel should [`run`](Self::run) at `now`, instead of
    /// painting what it kept: it never ran, it was touched, or the time egui
    /// asked for has passed, or `REDRAW` has.
    pub(super) fn due(&self, now: Instant) -> bool {
        self.next.is_none_or(|next| now >= next)
    }

    /// Makes the panel due at once: something egui will answer to happened.
    pub(super) fn touch(&mut self) {
        self.next = None;
    }

    /// Sets when the panel is due again after a run at `now` in which egui
    /// asked for another in `repaint_delay` (`Duration::MAX` for never).
    fn ran(&mut self, now: Instant, repaint_delay: Duration) {
        self.next = Some(now + repaint_delay.min(REDRAW));
    }

    /// Waits for the map of the biomes that the last run asked for, so that
    /// the next one shows it whole: for a screenshot.
    pub(super) fn finish_biome_map(&mut self) {
        self.state.biomes.finish();
    }

    /// What the last run drew, for `render`; `None` if there is none.
    pub(super) fn ui(&self) -> Option<UiFrame<'_>> {
        self.kept.as_ref().map(|kept| UiFrame {
            primitives: &kept.primitives,
            textures: &kept.textures,
            pixels_per_point: kept.pixels_per_point,
            unchanged: kept.painted,
        })
    }

    /// A `render` took what [`ui`](Self::ui) gave it: its texture changes must
    /// not be applied again, and its meshes need no upload again.
    pub(super) fn painted(&mut self) {
        if let Some(kept) = &mut self.kept {
            kept.textures.clear();
            kept.painted = true;
        }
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

    /// Runs the panel for the frame at `now` on `input`: shows
    /// `settings`, the game's parameters and what is in `shown` (with the
    /// map's window, if the world streams), delivers a changed parameter to
    /// the game through `runner` (it reaches the next tick), and tessellates.
    /// Keeps what it drew for [`ui`](Self::ui), and returns what egui wants of
    /// the platform (the cursor), which only the window has, and what was
    /// pressed that the caller is to carry out.
    ///
    /// The texture changes of a run must reach a `render` before the next one,
    /// which replaces them.
    ///
    /// Records `ui`, the time of all that, in `metrics`; the panel itself
    /// shows what `shown.readings` read of the frames before this one. A frame
    /// that does not run the panel records none.
    pub(super) fn run<P: Program>(
        &mut self,
        now: Instant,
        input: egui::RawInput,
        runner: &mut Runner<P>,
        metrics: &mut Metrics,
        settings: &mut [&mut dyn Settings],
        shown: Shown<'_, '_>,
    ) -> (egui::PlatformOutput, Option<Action>) {
        let stopwatch = Stopwatch::start();
        // The panel reads no clock: what it says of a copy ends here.
        if self
            .copied_at
            .is_some_and(|at| now.saturating_duration_since(at) >= COPIED_FOR)
        {
            self.state.copied = None;
            self.copied_at = None;
        }
        let (mut output, action) = self.show(input, runner, settings, shown);

        let primitives = self
            .ctx
            .tessellate(std::mem::take(&mut output.shapes), output.pixels_per_point);
        self.kept = Some(PanelFrame {
            primitives,
            textures: std::mem::take(&mut output.textures_delta),
            pixels_per_point: output.pixels_per_point,
            painted: false,
        });
        let repaint_delay = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::MAX, |viewport| viewport.repaint_delay);
        self.ran(now, repaint_delay);
        metrics.record(UI, stopwatch.elapsed());
        (std::mem::take(&mut output.platform_output), action)
    }

    /// [`run`](Self::run) up to egui's output, whose shapes still hold the
    /// text drawn, so that a test can read what the panel said.
    pub(super) fn show<P: Program>(
        &mut self,
        input: egui::RawInput,
        runner: &mut Runner<P>,
        settings: &mut [&mut dyn Settings],
        mut shown: Shown<'_, '_>,
    ) -> (egui::FullOutput, Option<Action>) {
        let count = runner.simulation().params().len();
        self.before.clear();
        self.before
            .extend((0..count).map(|index| runner.param_value(param_id(index))));
        self.after.clone_from(&self.before);

        // Both read here, inside what `ui` times.
        let save: Option<&mut dyn Settings> = match &mut shown.save {
            Some(save) => Some(&mut *save.settings),
            None => None,
        };
        let params = (runner.simulation().params(), self.before.as_slice());
        shown.tuning.read(settings, params, save, &mut self.states);
        let map = ChunkMap::new(runner.world(), shown.chunks);
        self.state
            .biomes
            .set_source(Source::of(runner.world()), runner.jobs());
        let mut data = PanelData {
            readings: shown.readings,
            map: map.as_ref(),
            settings,
            params: runner.simulation().params(),
            values: &mut self.after,
            states: &self.states,
            history: (self.sets.edits.can_undo(), self.sets.edits.can_redo()),
            compared: self.sets.compared(),
            tick_rate: self.tick_rate,
            tick: runner.tick(),
            shader_errors: shown.failed.shaders,
            texture_errors: shown.failed.textures,
            game: shown.game,
            save: shown.save,
        };
        let mut action = None;
        let output = self.ctx.run_ui(input, |ui| {
            action = action.or(panel::show(ui.ctx(), &mut self.state, &mut data));
        });
        // It holds the generator, and with it the module whose stages run in it:
        // with the panel hidden, one that a reload replaces would stay.
        self.state.biomes.set_source(None, runner.jobs());
        // What a hand changed is what differs from the states read before.
        let save: Option<&mut dyn Settings> = match &mut data.save {
            Some(save) => Some(&mut *save.settings),
            None => None,
        };
        let params = (runner.simulation().params(), &*data.values);
        shown
            .tuning
            .read(data.settings, params, save, &mut self.states_after);
        let params = runner.simulation().params();
        for edit in edits::differences(&self.states, &self.states_after, params) {
            self.sets.edits.edit(edit);
        }
        let down = self.ctx.input(|input| input.pointer.primary_down());
        self.sets
            .edits
            .end_run(down, panel::value_field_focus(&self.ctx));
        for (index, value) in changed(&self.before, &self.after) {
            runner.input_param(param_id(index), value);
        }
        (output, action)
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
    use super::super::drawing::WorldKind;
    use std::sync::Arc;
    use std::time::Duration;

    use hive_jobs::Jobs;
    use hive_platform::window::winit::dpi::{PhysicalPosition, PhysicalSize};
    use hive_platform::window::winit::event::{
        DeviceId, ElementState, Ime, MouseButton, MouseScrollDelta, Touch, TouchPhase,
    };

    use super::super::chunks::ChunkCache;
    use super::super::drawing::ChunkSettings;
    use super::super::readings::Kind;
    use super::super::values::Value;
    use super::*;
    use crate::Game;
    use crate::{
        BlockDef, BlockId, Frame, Land, PresentInput, Setup, SetupError, StreamArea, TerrainDef,
        TickInput, World, WorldGenDef, WorldPos,
    };

    #[test]
    fn the_toggle_key_reaches_neither_egui_nor_the_game() {
        assert!(is_toggle_key(KeyCode::Backquote));
        for (down, focused) in [(true, false), (true, true), (false, false), (false, true)] {
            assert!(!key_to_egui(KeyCode::Backquote, down, focused));
            assert!(!key_to_game(KeyCode::Backquote, down, focused));
        }
    }

    #[test]
    fn tab_never_reaches_egui_and_other_keys_do_as_a_field_needs() {
        for (down, focused) in [(true, false), (true, true), (false, false), (false, true)] {
            assert!(!key_to_egui(KeyCode::Tab, down, focused));
        }
        for code in [
            KeyCode::Space,
            KeyCode::KeyA,
            KeyCode::Enter,
            KeyCode::Escape,
        ] {
            assert!(key_to_egui(code, true, true), "{code:?}");
            assert!(key_to_egui(code, false, true), "{code:?}");
            assert!(key_to_egui(code, false, false), "{code:?}");
            assert!(!key_to_egui(code, true, false), "{code:?}");
        }
    }

    /// Runs `panel` at `at` on a screen of 1280x720 with `events`, on a game
    /// with no settings and no metrics.
    fn run_at<P: Program>(
        panel: &mut DebugPanel,
        runner: &mut Runner<P>,
        at: Instant,
        events: Vec<egui::Event>,
    ) {
        let cache = ChunkCache::new(runner.world().inner().registry(), runner.jobs());
        let _ = panel.run(
            at,
            screen(events),
            runner,
            &mut Metrics::new(),
            &mut [],
            Shown {
                tuning: &Tuning::default(),
                readings: &Readings::empty(),
                failed: Failed::default(),
                chunks: &cache,
                game: None,
                save: None,
            },
        );
    }

    /// A screen of 1280x720 with `events`.
    fn screen(events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(1280.0, 720.0),
            )),
            events,
            ..egui::RawInput::default()
        }
    }

    /// Runs `panel` until egui stops asking for more runs at once, as it does
    /// for a window it only just laid out.
    fn settle<P: Program>(panel: &mut DebugPanel, runner: &mut Runner<P>, at: Instant) {
        for _ in 0..5 {
            run_at(panel, runner, at, vec![]);
            if !panel.due(at) {
                return;
            }
        }
        panic!("egui never stopped asking to run again");
    }

    #[test]
    fn the_map_of_the_biomes_keeps_no_generator_between_runs_of_the_panel() {
        use crate::module_game::tests::{fixture, options};
        let game = fixture::create(&options(&[
            ("terrain", "fixture:stone"),
            ("land", "biomes"),
            ("biomes", "fixture:low=-4,fixture:high=8"),
        ]));
        let mut runner = Runner::with_jobs(game, TickRate::DEFAULT, Jobs::inline()).unwrap();
        runner.step();
        runner.finish_loading();
        let held = |runner: &Runner<fixture::Fixture>| {
            let view = runner.world().terrain_in_view().expect("requested");
            Arc::strong_count(view.generator)
        };
        let before = held(&runner);

        let mut panel = DebugPanel::new(TickRate::DEFAULT);
        run_at(&mut panel, &mut runner, Instant::now(), vec![]);
        // The map was there to draw: its bands are on their way, each with the
        // generator.
        assert!(held(&runner) > before);
        while runner.jobs().run_one() {}
        // With the panel hidden from here on, nothing of it would hold the
        // module of a game that a reload replaces.
        assert_eq!(held(&runner), before);
    }

    #[test]
    fn a_panel_is_due_when_never_run_touched_shown_or_old() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut panel = DebugPanel::new(TickRate::DEFAULT);
        assert!(panel.due(start), "never run");
        assert_eq!(REDRAW, ms(100), "the longest wait");

        // Nothing asked for: after `REDRAW`.
        panel.ran(start, Duration::MAX);
        assert!(!panel.due(start));
        assert!(!panel.due(start + ms(99)));
        assert!(panel.due(start + REDRAW));
        // Egui asked for sooner, and for later than `REDRAW`.
        panel.ran(start, ms(30));
        assert!(!panel.due(start + ms(29)));
        assert!(panel.due(start + ms(30)));
        panel.ran(start, ms(500));
        assert!(panel.due(start + REDRAW));
        panel.ran(start, Duration::ZERO);
        assert!(panel.due(start));

        panel.ran(start, Duration::MAX);
        panel.touch();
        assert!(panel.due(start), "touched");
        for visible in [false, true] {
            panel.ran(start, Duration::MAX);
            panel.set_visible(visible);
            assert!(panel.due(start), "visible {visible}");
        }
    }

    #[test]
    fn the_pointer_the_window_and_typing_touch_the_panel_and_a_redraw_does_not() {
        let device_id = DeviceId::dummy();
        let pointer_and_window = [
            WindowEvent::CursorMoved {
                device_id,
                position: PhysicalPosition::new(1.0, 2.0),
            },
            WindowEvent::CursorLeft { device_id },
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
            WindowEvent::Touch(Touch {
                device_id,
                phase: TouchPhase::Started,
                location: PhysicalPosition::new(1.0, 2.0),
                force: None,
                id: 0,
            }),
            WindowEvent::Resized(PhysicalSize::new(800, 600)),
            WindowEvent::Focused(true),
            WindowEvent::Focused(false),
        ];
        let text = WindowEvent::Ime(Ime::Commit("a".to_owned()));
        for focused in [false, true] {
            for event in &pointer_and_window {
                assert!(touches_panel(event, focused), "{event:?}");
            }
            assert_eq!(touches_panel(&text, focused), focused);
            for event in [
                WindowEvent::RedrawRequested,
                WindowEvent::CloseRequested,
                WindowEvent::Occluded(true),
            ] {
                assert!(!touches_panel(&event, focused), "{event:?}");
            }
        }
    }

    #[test]
    fn a_held_key_with_no_field_focused_leaves_the_panel_waiting() {
        let mut runner = Runner::with_jobs(Terrain, TickRate::DEFAULT, Jobs::inline()).unwrap();
        let mut panel = DebugPanel::new(TickRate::DEFAULT);
        let start = Instant::now();
        settle(&mut panel, &mut runner, start);
        let press = egui::Event::Key {
            key: egui::Key::W,
            physical_key: None,
            pressed: true,
            repeat: true,
            modifiers: egui::Modifiers::NONE,
        };
        // What the loop gives egui of a repeat of a held W.
        let given: Vec<_> = key_to_egui(KeyCode::KeyW, true, panel.text_field_focused())
            .then(|| press.clone())
            .into_iter()
            .collect();
        for _ in 0..3 {
            run_at(&mut panel, &mut runner, start, given.clone());
            assert!(!panel.due(start + Duration::from_millis(99)));
            assert!(panel.due(start + REDRAW));
        }
        // Given to egui, it would be due at once.
        run_at(&mut panel, &mut runner, start, vec![press]);
        assert!(panel.due(start));
    }

    /// The vertices of `ui`'s meshes, and their clip rectangles.
    fn triangles(ui: &UiFrame<'_>) -> Vec<(egui::Rect, Vec<egui::Pos2>, Vec<u32>)> {
        ui.primitives
            .iter()
            .map(|clipped| {
                let egui::epaint::Primitive::Mesh(mesh) = &clipped.primitive else {
                    panic!("no callbacks");
                };
                let positions = mesh.vertices.iter().map(|vertex| vertex.pos).collect();
                (clipped.clip_rect, positions, mesh.indices.clone())
            })
            .collect()
    }

    #[test]
    fn a_kept_frame_keeps_its_triangles_and_gives_its_textures_once() {
        let mut runner = Runner::with_jobs(Terrain, TickRate::DEFAULT, Jobs::inline()).unwrap();
        let mut panel = DebugPanel::new(TickRate::DEFAULT);
        assert!(panel.ui().is_none());
        let start = Instant::now();
        run_at(&mut panel, &mut runner, start, vec![]);
        let first_run = panel.ui().expect("kept");
        assert!(!first_run.textures.set.is_empty(), "the font atlas");
        assert!(!first_run.unchanged, "nothing uploaded yet");
        panel.painted();
        assert!(panel.ui().expect("still kept").textures.set.is_empty());

        // The window draws from its second run.
        run_at(&mut panel, &mut runner, start, vec![]);
        let first = triangles(&panel.ui().expect("kept"));
        assert!(!first.is_empty());
        assert!(!panel.ui().expect("kept").unchanged, "a new run");
        panel.painted();
        let again = panel.ui().expect("kept");
        assert!(again.unchanged);
        assert_eq!(triangles(&again), first);
        assert!(again.textures.set.is_empty() && again.textures.free.is_empty());

        panel.set_visible(false);
        assert!(panel.ui().is_none(), "nothing stale when shown again");
    }

    /// Declares a parameter and records its value at each tick.
    #[derive(Default)]
    struct Dial {
        speed: Option<ParamId>,
        seen: Vec<Option<f32>>,
    }

    impl Game for Dial {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            self.speed = Some(setup.param("test:speed", 0.0..=10.0, 5.0)?);
            Ok(())
        }

        fn tick(&mut self, input: &TickInput, _: &mut World) {
            self.seen.push(self.speed.and_then(|id| input.param(id)));
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    /// Where `panel` draws the text of `wanted`, after a run that draws.
    fn text_positions<P: Program>(
        panel: &mut DebugPanel,
        runner: &mut Runner<P>,
    ) -> Vec<(String, egui::Pos2)> {
        let cache = ChunkCache::new(runner.world().inner().registry(), runner.jobs());
        let (mut output, _) = panel.show(
            screen(vec![]),
            runner,
            &mut [],
            Shown {
                tuning: &Tuning::default(),
                readings: &Readings::empty(),
                failed: Failed::default(),
                chunks: &cache,
                game: None,
                save: None,
            },
        );
        output.textures_delta.clear();
        std::mem::take(&mut output.shapes)
            .into_iter()
            .filter_map(|clipped| match clipped.shape {
                egui::Shape::Text(text) => Some((text.galley.text().to_owned(), text.pos)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn typing_in_the_search_reaches_no_action_of_the_game() {
        let mut runner =
            Runner::with_jobs(Dial::default(), TickRate::DEFAULT, Jobs::inline()).unwrap();
        let mut panel = DebugPanel::new(TickRate::DEFAULT);
        let start = Instant::now();
        settle(&mut panel, &mut runner, start);
        let texts = text_positions(&mut panel, &mut runner);
        let find = |texts: &[(String, egui::Pos2)], wanted: &str| {
            texts
                .iter()
                .find(|(text, _)| text == wanted)
                .map(|&(_, at)| at)
        };
        assert!(find(&texts, "test:speed").is_some());
        assert!(!panel.text_field_focused());

        let at = find(&texts, "search").expect("the field") + egui::Vec2::splat(4.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run_at(
            &mut panel,
            &mut runner,
            start,
            vec![egui::Event::PointerMoved(at), button(true), button(false)],
        );
        assert!(panel.text_field_focused());
        for code in [KeyCode::KeyW, KeyCode::Space, KeyCode::Digit1] {
            assert!(!key_to_game(code, true, panel.text_field_focused()));
            assert!(key_to_egui(code, true, panel.text_field_focused()));
        }
        run_at(
            &mut panel,
            &mut runner,
            start,
            vec![egui::Event::Text("zzz".to_owned())],
        );
        let texts = text_positions(&mut panel, &mut runner);
        assert!(find(&texts, "zzz").is_some(), "{texts:?}");
        assert!(find(&texts, "test:speed").is_none(), "searched for");

        // What the loop does when it grabs the cursor.
        panel.clear_focus();
        assert!(key_to_game(KeyCode::KeyW, true, panel.text_field_focused()));
    }

    #[test]
    fn a_slider_changed_in_a_run_reaches_the_game_on_the_next_tick() {
        let mut runner =
            Runner::with_jobs(Dial::default(), TickRate::DEFAULT, Jobs::inline()).unwrap();
        let speed = runner.simulation().game().speed.expect("declared");
        let mut panel = DebugPanel::new(TickRate::DEFAULT);
        let start = Instant::now();
        settle(&mut panel, &mut runner, start);
        runner.step();
        let texts = text_positions(&mut panel, &mut runner);
        let label = texts
            .iter()
            .find(|(text, _)| text == "test:speed")
            .expect("the slider's label")
            .1;
        // The value's box is between the rail and the label, on their line.
        let value = texts
            .iter()
            .filter(|(_, pos)| (pos.y - label.y).abs() < 2.0 && pos.x < label.x)
            .map(|&(_, pos)| pos)
            .next()
            .expect("the slider's value");
        // Well into the left part of the 100 point rail.
        let at = egui::Pos2::new(value.x - 90.0, value.y + 6.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let press = vec![egui::Event::PointerMoved(at), button(true)];
        run_at(&mut panel, &mut runner, start, press);
        run_at(&mut panel, &mut runner, start, vec![button(false)]);
        let chosen = runner.param_value(speed);
        assert!(chosen < 5.0, "{chosen}");
        let seen = runner.simulation().game().seen.len();
        assert_eq!(runner.simulation().game().seen[seen - 1], Some(5.0));

        runner.step();
        assert_eq!(runner.simulation().game().seen[seen], Some(chosen));
    }

    #[test]
    fn a_key_reaches_the_game_unless_a_text_field_has_the_focus() {
        assert!(key_to_game(KeyCode::Space, true, false));
        assert!(!key_to_game(KeyCode::Space, true, true));
        // Tab is the game's own.
        assert!(key_to_game(KeyCode::Tab, true, false));
    }

    #[test]
    fn hiding_the_panel_closes_the_open_step() {
        let mut panel = DebugPanel::new(TickRate::DEFAULT);
        let edit = |before, after| edits::Edit {
            name: "test:speed".to_owned(),
            before: Some(Value::Number(before)),
            after: Some(Value::Number(after)),
        };
        // Hidden in the middle of a drag, then shown and changed again.
        panel.edits().edit(edit(1.0, 2.0));
        panel.edits().end_run(true, None);
        panel.set_visible(false);
        panel.set_visible(true);
        panel.edits().edit(edit(2.0, 3.0));
        panel.edits().end_run(true, None);
        assert_eq!(panel.edits().undo(), Some(vec![edit(2.0, 3.0)]));
        assert_eq!(panel.edits().undo(), Some(vec![edit(1.0, 2.0)]));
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
                land: Land::Hills(TerrainDef {
                    base_height: 0.0,
                    amplitude: 8.0,
                    wavelength: 64.0,
                    octaves: 1,
                    roughness: 0.5,
                    soil_depth: 1,
                    surface: stone,
                    soil: stone,
                    rock: stone,
                }),
                stages: Vec::new(),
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
            let (mut output, _) = panel.show(
                egui::RawInput::default(),
                runner,
                &mut [&mut chunks],
                Shown {
                    tuning: &Tuning::default(),
                    readings: &Readings::empty(),
                    game: None,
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
    fn a_world_of_nine_chunks_is_large_once_a_tick_has_built_it() {
        let mut runner = Runner::with_jobs(Large, TickRate::DEFAULT, Jobs::inline()).unwrap();
        assert_eq!(WorldKind::of(runner.world()), WorldKind::Small);
        runner.step();
        assert_eq!(WorldKind::of(runner.world()), WorldKind::Large);
    }

    #[test]
    fn a_world_is_streamed_as_soon_as_its_game_asks() {
        let mut runner = Runner::with_jobs(Terrain, TickRate::DEFAULT, Jobs::inline()).unwrap();
        assert_eq!(WorldKind::of(runner.world()), WorldKind::Small);
        // Before any chunk arrives.
        runner.step();
        assert_eq!(WorldKind::of(runner.world()), WorldKind::Streamed);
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
    fn the_histories_hold_the_frame_times_the_metric_records() {
        let mut metrics = Metrics::new();
        let mut timer = FrameTimer::new();
        let start = Instant::now();
        let ms = Duration::from_millis;
        for (at, keep) in [(0, true), (16, true), (46, false), (900, true), (920, true)] {
            timer.begin(&mut metrics, start + ms(at));
            timer.end(&mut metrics, 0, keep);
        }
        let readings = timer.readings();
        let row = readings.row(FRAME, Kind::Timing).expect("frame");
        let recorded: Vec<_> = (0..5).map(|n| readings.value(row, n)).collect();
        // Each at the frame it measures: none for the one before the forgotten
        // gap, and the newest is not measured yet.
        assert_eq!(recorded, [Some(16.0), Some(30.0), None, Some(20.0), None]);
    }

    #[test]
    fn a_closed_frame_reaches_the_readings() {
        let mut metrics = Metrics::new();
        let mut timer = FrameTimer::new();
        timer.begin(&mut metrics, Instant::now());
        timer.end(&mut metrics, 0, true);
        let work = timer.readings().row(FRAME_WORK, Kind::Timing);
        assert!(work.expect("has a row").shown.is_some());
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
