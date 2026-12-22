//! The debug panel: what the window and the screenshot show, as a function of
//! egui and plain data.
//!
//! [`show`] takes an `egui::Context` and a [`PanelData`] (the metrics, the
//! settings, the parameter definitions and their values, the tick rate, the
//! tick and the shaders and textures that failed to reload) and draws one
//! window in the top-left corner. It owns nothing and reads no clock, so a test runs it on a
//! fixed `RawInput` and reads back what it drew, and the window and
//! [`screenshot`](super::screenshot) share it (ADR 0006). The loop's own metric
//! names are here too, because the panel is their reader.

use std::time::Duration;

use hive_diagnostics::{Metric, Metrics, Quality, Settings, SettingsVisitor};
use hive_render::egui::{self, Align2, Color32, RichText};

use super::drawing::{ChunkSettings, MAX_DEBUG_DRAWING_CHUNKS};
use crate::{ParamDef, Tick, TickRate};

/// The time from the previous redraw's start to this one's: the frame rate is
/// its inverse.
pub(super) const FRAME: Metric = Metric::new("frame");
/// From the start of a redraw to the return of `render`: the work of a frame,
/// including the wait of a vsynced present.
pub(super) const FRAME_WORK: Metric = Metric::new("frame.work");
/// The time in `Runner::frame` (or `Runner::step`), in the frames that ran a
/// tick.
pub(super) const SIM: Metric = Metric::new("sim");
/// A gauge: the chunks of terrain generated in the frame. Set only once the
/// game has had some generated. Their time is part of `sim`.
pub(super) const WORLDGEN_CHUNKS: Metric = Metric::new("worldgen.chunks");
/// A gauge: the ticks run in the frame.
pub(super) const SIM_TICKS: Metric = Metric::new("sim.ticks");
/// `Game::present`.
pub(super) const PRESENT: Metric = Metric::new("present");
/// Building and tessellating the panel.
pub(super) const UI: Metric = Metric::new("ui");
/// The whole call of `Renderer::render`, which also records `render.*`.
pub(super) const RENDER: Metric = Metric::new("render");

/// The color of a metric whose mean is over its budget. Red enough to see at
/// a glance on the dark panel, light enough to read.
pub(super) const OVER_BUDGET: Color32 = Color32::from_rgb(255, 96, 96);

/// The color of a failed reload's message: the same red, for the same reason.
const RELOAD_ERROR: Color32 = OVER_BUDGET;

/// The panel's width in points at least, so that numbers changing from frame
/// to frame do not make the window jitter.
const MIN_WIDTH: f32 = 300.0;

/// Everything the panel shows and may change.
pub(super) struct PanelData<'a, 's> {
    /// The loop's and the crates' timings of the last second.
    pub(super) metrics: &'a Metrics,
    /// The settings structs of every crate that has one, in display order.
    /// The panel changes them in place.
    pub(super) settings: &'a mut [&'s mut dyn Settings],
    /// The world is too large for any drawing but the culling mesh
    /// ([`only_culling`](super::drawing::only_culling)): a line under the group
    /// `chunks` says so, since the choice shown there is then not what is
    /// drawn.
    pub(super) only_culling: bool,
    /// The game's parameters as declared.
    pub(super) params: &'a [ParamDef],
    /// The current value of each parameter, in the order of `params`. The
    /// panel changes them in place; the caller delivers what changed.
    pub(super) values: &'a mut [f32],
    /// The simulation's rate.
    pub(super) tick_rate: TickRate,
    /// The number of the next tick.
    pub(super) tick: Tick,
    /// The shaders whose last reload failed; the panel shows the section
    /// "Shaders" only when there are any.
    pub(super) shader_errors: &'a [ReloadFailure],
    /// The textures whose last reload failed; the panel shows the section
    /// "Textures" only when there are any.
    pub(super) texture_errors: &'a [ReloadFailure],
}

/// An asset (a shader or a texture) whose last reload failed, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReloadFailure {
    /// The asset's name: a shader's as in `hive_render::SHADER_FILES`, a
    /// texture's as the game declared it.
    pub(super) name: String,
    /// What went wrong: the compiler's or the decoder's message, or why the
    /// file was not read.
    pub(super) message: String,
}

/// The last failure of each asset of one kind, kept until that asset loads
/// again.
#[derive(Debug, Default)]
pub(super) struct ReloadFailures(Vec<ReloadFailure>);

impl ReloadFailures {
    /// Records that the last reload of `name` failed with `message`, replacing
    /// its earlier failure.
    pub(super) fn fail(&mut self, name: &str, message: String) {
        match self.0.iter_mut().find(|failure| failure.name == name) {
            Some(failure) => failure.message = message,
            None => self.0.push(ReloadFailure {
                name: name.to_owned(),
                message,
            }),
        }
    }

    /// Records that `name` loaded: its failure, if any, goes away.
    pub(super) fn succeed(&mut self, name: &str) {
        self.0.retain(|failure| failure.name != name);
    }

    /// The failures, in the order they first happened.
    pub(super) fn as_slice(&self) -> &[ReloadFailure] {
        &self.0
    }
}

/// Draws the panel into `ctx`, in the top-left corner.
///
/// With no frame in the metrics' window it says "no frames yet" instead of the
/// frame rate and the timings.
pub(super) fn show(ctx: &egui::Context, data: &mut PanelData<'_, '_>) {
    // The budgets come before the table that marks them, which is above the
    // settings that hold them, so they are read in a pass of their own.
    let mut budgets = Budgets::default();
    for group in data.settings.iter_mut() {
        group.visit(&mut budgets);
    }

    egui::Window::new("HIVE debug")
        .anchor(Align2::LEFT_TOP, [8.0, 8.0])
        .resizable(false)
        .collapsible(false)
        .show(ctx, |ui| {
            ui.set_min_width(MIN_WIDTH);
            if data.metrics.frames() == 0 {
                ui.label("no frames yet");
            } else {
                frame_summary(ui, data.metrics);
                ui.separator();
                metrics_table(ui, data.metrics, &budgets);
            }
            ui.label(format!(
                "tick {} at {} Hz",
                data.tick.0,
                data.tick_rate.hz()
            ));

            if !data.settings.is_empty() {
                egui::CollapsingHeader::new("Settings")
                    .default_open(true)
                    .show(ui, |ui| {
                        for group in data.settings.iter_mut() {
                            ui.label(RichText::new(group.name()).strong());
                            // Widgets are keyed by label (a combo box by its
                            // label alone), so the group's name keeps two
                            // groups' same label apart.
                            ui.push_id(group.name(), |ui| group.visit(&mut PanelVisitor { ui }));
                            if data.only_culling && group.name() == ChunkSettings::NAME {
                                ui.label(format!(
                                    "over {MAX_DEBUG_DRAWING_CHUNKS} chunks: drawn as culling"
                                ));
                            }
                        }
                    });
            }
            if !data.params.is_empty() {
                egui::CollapsingHeader::new("Game")
                    .default_open(true)
                    .show(ui, |ui| {
                        for (def, value) in data.params.iter().zip(data.values.iter_mut()) {
                            ui.add(egui::Slider::new(value, def.min..=def.max).text(&def.name));
                        }
                    });
            }
            failures(ui, "Shaders", data.shader_errors);
            failures(ui, "Textures", data.texture_errors);
        });
}

/// The section `title` with the failed reloads of one kind of asset, shown only
/// when there are any.
fn failures(ui: &mut egui::Ui, title: &str, failures: &[ReloadFailure]) {
    if failures.is_empty() {
        return;
    }
    egui::CollapsingHeader::new(title)
        .default_open(true)
        .show(ui, |ui| {
            for failure in failures {
                ui.label(RichText::new(&failure.name).strong());
                ui.label(
                    RichText::new(&failure.message)
                        .monospace()
                        .color(RELOAD_ERROR),
                );
            }
        });
}

/// The frame rate and the frame time, from the `frame` metric.
fn frame_summary(ui: &mut egui::Ui, metrics: &Metrics) {
    match metrics.timing(FRAME) {
        Some(stats) if !stats.mean.is_zero() => {
            ui.label(format!("{:.0} FPS", 1.0 / stats.mean.as_secs_f64()));
            ui.label(format!(
                "frame {} mean, {} max",
                millis(stats.mean),
                millis(stats.max)
            ));
        }
        // The first frame of a window, or of a screenshot with one tick, has
        // no predecessor to measure from.
        _ => {
            ui.label("FPS: no frame time yet");
        }
    }
}

/// The width, in characters, of every number column of the metrics table:
/// `999.999 ms` fits, the longest time under the largest budget the panel
/// offers. A fixed width keeps the columns from changing size: egui sizes a
/// grid's columns from the frame before, so a value that grew in this frame
/// used to overflow into its neighbour.
const NUMBER_WIDTH: usize = 10;

/// One table of the metrics: a row per timing metric, in name order, with the
/// over-budget ones red; then, if there are any, a row per gauge. One grid,
/// so the gauges' columns line up with the timings'. The numbers are
/// monospace and right-aligned in [`NUMBER_WIDTH`] characters.
fn metrics_table(ui: &mut egui::Ui, metrics: &Metrics, budgets: &Budgets) {
    let header = |ui: &mut egui::Ui, columns: [&str; 3]| {
        let [name, first, second] = columns;
        ui.label(RichText::new(name).weak());
        ui.label(RichText::new(number(first)).monospace().weak());
        ui.label(RichText::new(number(second)).monospace().weak());
        ui.end_row();
    };
    egui::Grid::new("metrics").striped(true).show(ui, |ui| {
        header(ui, ["timing", "mean", "max"]);
        for (metric, stats) in metrics.timings() {
            let over = budgets.over(metric, stats.mean);
            let cell = |text: String| {
                let text = RichText::new(text).monospace();
                if over { text.color(OVER_BUDGET) } else { text }
            };
            ui.label(cell(metric.name().to_owned()));
            ui.label(cell(number(&millis(stats.mean))));
            ui.label(cell(number(&millis(stats.max))));
            ui.end_row();
        }
        let mut gauges = metrics.gauges().peekable();
        if gauges.peek().is_some() {
            header(ui, ["gauge", "last", "max"]);
        }
        for (metric, stats) in gauges {
            ui.label(RichText::new(metric.name()).monospace());
            ui.label(RichText::new(number(&stats.last.to_string())).monospace());
            ui.label(RichText::new(number(&stats.max.to_string())).monospace());
            ui.end_row();
        }
    });
}

/// `text` right-aligned in a number column.
fn number(text: &str) -> String {
    format!("{text:>NUMBER_WIDTH$}")
}

/// A time as milliseconds with three decimals (microseconds).
fn millis(time: Duration) -> String {
    format!("{:.3} ms", time.as_secs_f64() * 1000.0)
}

/// The budgets that the settings declare, by metric.
#[derive(Default)]
struct Budgets(Vec<(Metric, Duration)>);

impl Budgets {
    /// Whether `mean` exceeds the budget of `metric`, if it has one.
    fn over(&self, metric: Metric, mean: Duration) -> bool {
        self.0
            .iter()
            .any(|&(budgeted, limit)| budgeted == metric && mean > limit)
    }
}

impl SettingsVisitor for Budgets {
    fn toggle(&mut self, _: &'static str, _: &mut bool) {}

    fn quality(&mut self, _: &'static str, _: &mut Quality) {}

    fn budget(&mut self, metric: Metric, value: &mut Duration) {
        self.0.push((metric, *value));
    }

    fn choice(&mut self, _: &'static str, _: &'static [&'static str], _: &mut usize) {}
}

/// Draws each settings field as the widget of its kind.
struct PanelVisitor<'a> {
    ui: &'a mut egui::Ui,
}

impl SettingsVisitor for PanelVisitor<'_> {
    fn toggle(&mut self, label: &'static str, value: &mut bool) {
        self.ui.checkbox(value, label);
    }

    fn quality(&mut self, label: &'static str, value: &mut Quality) {
        self.ui.horizontal(|ui| {
            ui.label(label);
            for level in Quality::ALL {
                ui.selectable_value(value, level, level.name());
            }
        });
    }

    fn choice(
        &mut self,
        label: &'static str,
        options: &'static [&'static str],
        selected: &mut usize,
    ) {
        // An index out of range shows no option, and `selectable_value` writes
        // only when an option is picked: the value is never rewritten here.
        let current = options.get(*selected).copied().unwrap_or("");
        egui::ComboBox::from_label(label)
            .selected_text(current)
            .show_ui(self.ui, |ui| {
                for (index, option) in options.iter().enumerate() {
                    ui.selectable_value(selected, index, *option);
                }
            });
    }

    fn budget(&mut self, metric: Metric, value: &mut Duration) {
        self.ui.horizontal(|ui| {
            let mut ms = value.as_secs_f64() * 1000.0;
            let before = ms;
            ui.add(
                egui::DragValue::new(&mut ms)
                    .speed(0.05)
                    // The range limits what a drag can reach; a budget set
                    // above it in code stays as it is until the user edits it.
                    .range(0.0..=1000.0)
                    .clamp_existing_to_range(false)
                    .fixed_decimals(2)
                    .suffix(" ms"),
            );
            ui.label(format!("{} budget", metric.name()));
            // Only a real edit writes back, so the round trip through `f64`
            // milliseconds never drifts a budget that nobody touched. Text
            // typed into the field can parse to NaN, which is not a time.
            if ms.to_bits() != before.to_bits()
                && let Ok(time) = Duration::try_from_secs_f64(ms / 1000.0)
            {
                *value = time;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use hive_diagnostics::Instant;
    use hive_render::egui::{Event, PointerButton, Pos2, RawInput, Rect, Shape, Vec2};

    use super::*;

    const SHADOWS: Metric = Metric::new("render.shadows");

    const MODES: &[&str] = &["fast", "fine"];

    /// One field of each kind, with the budget on a metric `metrics()` fills.
    struct TestSettings {
        enabled: bool,
        quality: Quality,
        mode: usize,
        budget: Duration,
    }

    impl Settings for TestSettings {
        fn name(&self) -> &'static str {
            "shadows"
        }

        fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
            visitor.toggle("enabled", &mut self.enabled);
            visitor.quality("detail", &mut self.quality);
            visitor.choice("mode", MODES, &mut self.mode);
            visitor.budget(SHADOWS, &mut self.budget);
        }
    }

    fn test_settings() -> TestSettings {
        TestSettings {
            enabled: true,
            quality: Quality::Medium,
            mode: 0,
            budget: Duration::from_millis(2),
        }
    }

    fn def(name: &str) -> ParamDef {
        ParamDef {
            name: name.to_owned(),
            min: 0.0,
            max: 1.0,
            default: 0.5,
        }
    }

    /// Ten frames 10 ms apart: `frame` 10 ms, `render.shadows` 3 ms, `ui`
    /// 1 ms, and a `sim.ticks` gauge of 2.
    fn metrics() -> Metrics {
        let start = Instant::now();
        let mut metrics = Metrics::new();
        for i in 0..10_u32 {
            metrics.record(FRAME, Duration::from_millis(10));
            metrics.record(SHADOWS, Duration::from_millis(3));
            metrics.record(UI, Duration::from_millis(1));
            metrics.gauge(SIM_TICKS, 2);
            metrics.end_frame(start + Duration::from_millis(10) * i);
        }
        metrics
    }

    fn input(events: Vec<Event>) -> RawInput {
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 480.0))),
            events,
            ..RawInput::default()
        }
    }

    /// Every piece of text a frame drew, with the color of its first section.
    fn drawn(output: &egui::FullOutput) -> Vec<(String, Pos2, Color32)> {
        fn walk(shape: &Shape, out: &mut Vec<(String, Pos2, Color32)>) {
            match shape {
                Shape::Text(text) => {
                    let color = text
                        .galley
                        .job
                        .sections
                        .first()
                        .map_or(Color32::PLACEHOLDER, |section| section.format.color);
                    out.push((text.galley.text().to_owned(), text.pos, color));
                }
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut out);
        }
        out
    }

    /// Whether some drawn text is `wanted`, ignoring the spaces that align
    /// the number columns.
    fn has(texts: &[(String, Pos2, Color32)], wanted: &str) -> bool {
        texts.iter().any(|(text, ..)| text.trim() == wanted)
    }

    /// Runs the panel for one frame, after one that only lays the window out:
    /// egui draws a new window from its second frame, once it knows its size.
    fn frame(
        ctx: &egui::Context,
        events: Vec<Event>,
        data: &mut PanelData<'_, '_>,
    ) -> egui::FullOutput {
        if ctx.cumulative_pass_nr() == 0 {
            ctx.run_ui(input(vec![]), |ui| show(ui.ctx(), data))
                .textures_delta
                .clear();
        }
        let mut output = ctx.run_ui(input(events), |ui| show(ui.ctx(), data));
        // Nothing paints it here; clearing is what egui's debug check asks.
        output.textures_delta.clear();
        output
    }

    #[test]
    fn every_metric_and_gauge_it_is_given_is_listed() {
        let metrics = metrics();
        let ctx = egui::Context::default();
        let output = frame(
            &ctx,
            vec![],
            &mut PanelData {
                metrics: &metrics,
                settings: &mut [],
                params: &[],
                values: &mut [],
                tick_rate: TickRate::DEFAULT,
                only_culling: false,
                shader_errors: &[],
                texture_errors: &[],
                tick: Tick(7),
            },
        );
        let texts = drawn(&output);
        for name in ["frame", "render.shadows", "ui", "sim.ticks"] {
            assert!(has(&texts, name), "{name} is missing from {texts:?}");
        }
        // Mean and max of `frame`, and the FPS they give.
        assert!(has(&texts, "100 FPS"), "{texts:?}");
        assert!(has(&texts, "frame 10.000 ms mean, 10.000 ms max"));
        assert!(has(&texts, "3.000 ms"));
        assert!(has(&texts, "tick 7 at 30 Hz"));
        assert!(!has(&texts, "no frames yet"));
        // No settings and no parameters: no headers for them.
        assert!(!has(&texts, "Settings") && !has(&texts, "Game"));
    }

    #[test]
    fn no_frames_say_so_instead_of_numbers() {
        let metrics = Metrics::new();
        let ctx = egui::Context::default();
        let output = frame(
            &ctx,
            vec![],
            &mut PanelData {
                metrics: &metrics,
                settings: &mut [],
                params: &[],
                values: &mut [],
                tick_rate: TickRate::DEFAULT,
                only_culling: false,
                shader_errors: &[],
                texture_errors: &[],
                tick: Tick(0),
            },
        );
        let texts = drawn(&output);
        assert!(has(&texts, "no frames yet"), "{texts:?}");
        assert!(!texts.iter().any(|(text, ..)| text.contains("FPS")));
        assert!(!has(&texts, "timing"));
    }

    #[test]
    fn frames_without_a_frame_time_say_so() {
        // The first frame of a loop has `ui` but no `frame`.
        let mut metrics = Metrics::new();
        metrics.record(UI, Duration::from_millis(1));
        metrics.end_frame(Instant::now());
        let ctx = egui::Context::default();
        let output = frame(
            &ctx,
            vec![],
            &mut PanelData {
                metrics: &metrics,
                settings: &mut [],
                params: &[],
                values: &mut [],
                tick_rate: TickRate::DEFAULT,
                only_culling: false,
                shader_errors: &[],
                texture_errors: &[],
                tick: Tick(0),
            },
        );
        let texts = drawn(&output);
        assert!(has(&texts, "FPS: no frame time yet"), "{texts:?}");
        assert!(has(&texts, "ui"));
    }

    #[test]
    fn a_slider_per_parameter_shows_its_name() {
        let metrics = Metrics::new();
        let params = [def("test:a"), def("test:b")];
        let mut values = [0.25, 0.75];
        let ctx = egui::Context::default();
        let output = frame(
            &ctx,
            vec![],
            &mut PanelData {
                metrics: &metrics,
                settings: &mut [],
                params: &params,
                values: &mut values,
                tick_rate: TickRate::DEFAULT,
                only_culling: false,
                shader_errors: &[],
                texture_errors: &[],
                tick: Tick(0),
            },
        );
        let texts = drawn(&output);
        assert!(has(&texts, "Game"));
        assert!(has(&texts, "test:a") && has(&texts, "test:b"), "{texts:?}");
        // The number field of each slider shows its value.
        assert!(has(&texts, "0.25") && has(&texts, "0.75"), "{texts:?}");
    }

    #[test]
    fn settings_get_a_checkbox_the_five_levels_and_a_budget_field() {
        let metrics = metrics();
        let mut settings = test_settings();
        let ctx = egui::Context::default();
        let output = frame(
            &ctx,
            vec![],
            &mut PanelData {
                metrics: &metrics,
                settings: &mut [&mut settings],
                params: &[],
                values: &mut [],
                tick_rate: TickRate::DEFAULT,
                only_culling: false,
                shader_errors: &[],
                texture_errors: &[],
                tick: Tick(0),
            },
        );
        let texts = drawn(&output);
        assert!(
            has(&texts, "Settings") && has(&texts, "shadows"),
            "{texts:?}"
        );
        assert!(has(&texts, "enabled"), "{texts:?}");
        assert!(has(&texts, "detail"));
        for level in Quality::ALL {
            assert!(has(&texts, level.name()), "{} in {texts:?}", level.name());
        }
        assert!(has(&texts, "render.shadows budget"), "{texts:?}");
        assert!(
            has(&texts, "2.00") && has(&texts, "ms"),
            "the budget's field: {texts:?}"
        );
    }

    /// Runs the panel for one frame with `settings` as its only group.
    fn settings_frame(
        ctx: &egui::Context,
        events: Vec<Event>,
        settings: &mut TestSettings,
    ) -> Vec<(String, Pos2, Color32)> {
        let metrics = Metrics::new();
        let output = frame(
            ctx,
            events,
            &mut PanelData {
                metrics: &metrics,
                settings: &mut [settings],
                params: &[],
                values: &mut [],
                tick_rate: TickRate::DEFAULT,
                only_culling: false,
                shader_errors: &[],
                texture_errors: &[],
                tick: Tick(0),
            },
        );
        drawn(&output)
    }

    /// A primary click at `at`, as the events of one frame.
    fn click_at(at: Pos2) -> Vec<Event> {
        [true, false]
            .into_iter()
            .map(|pressed| Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            })
            .collect()
    }

    #[test]
    fn a_choice_shows_its_label_and_the_selected_option() {
        let ctx = egui::Context::default();
        let mut settings = test_settings();
        settings.mode = 1;
        let texts = settings_frame(&ctx, vec![], &mut settings);
        assert!(has(&texts, "mode") && has(&texts, "fine"), "{texts:?}");
        assert!(!has(&texts, "fast"), "a closed combo box lists one option");
    }

    #[test]
    fn a_choice_out_of_range_shows_no_option_does_not_panic_and_writes_nothing() {
        let ctx = egui::Context::default();
        let mut settings = test_settings();
        settings.mode = 7;
        for _ in 0..3 {
            let texts = settings_frame(&ctx, vec![], &mut settings);
            assert!(has(&texts, "mode"), "{texts:?}");
            assert!(!has(&texts, "fast") && !has(&texts, "fine"), "{texts:?}");
        }
        assert_eq!(settings.mode, 7, "only a pick writes the index");
    }

    #[test]
    fn picking_an_option_of_a_choice_writes_its_index() {
        let ctx = egui::Context::default();
        let mut settings = test_settings();
        settings.mode = 7;
        let texts = settings_frame(&ctx, vec![], &mut settings);
        let label = texts
            .iter()
            .find(|(text, ..)| text == "mode")
            .expect("the choice's label");
        // The combo box's button sits left of its label, and so does the text
        // it would show; a point just left of the label is on the button.
        let button = label.1 - Vec2::new(12.0, -4.0);
        settings_frame(&ctx, vec![Event::PointerMoved(button)], &mut settings);
        settings_frame(&ctx, click_at(button), &mut settings);
        // The popup opens on the click and is laid out a frame later.
        settings_frame(&ctx, vec![], &mut settings);
        let texts = settings_frame(&ctx, vec![], &mut settings);
        let fine = texts
            .iter()
            .find(|(text, ..)| text == "fine")
            .unwrap_or_else(|| panic!("the opened list is missing: {texts:?}"));
        let at = fine.1 + Vec2::new(4.0, 4.0);
        settings_frame(&ctx, vec![Event::PointerMoved(at)], &mut settings);
        settings_frame(&ctx, click_at(at), &mut settings);
        assert_eq!(settings.mode, 1);
    }

    /// A second group with a `mode` choice, like `TestSettings`'.
    struct OtherSettings {
        mode: usize,
    }

    impl Settings for OtherSettings {
        fn name(&self) -> &'static str {
            "other"
        }

        fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
            visitor.choice("mode", MODES, &mut self.mode);
        }
    }

    #[test]
    fn two_groups_with_the_same_label_keep_their_combo_boxes_apart() {
        let metrics = Metrics::new();
        let ctx = egui::Context::default();
        let mut first = test_settings();
        let mut second = OtherSettings { mode: 1 };
        let run = |events: Vec<Event>, first: &mut TestSettings, second: &mut OtherSettings| {
            drawn(&frame(
                &ctx,
                events,
                &mut PanelData {
                    metrics: &metrics,
                    settings: &mut [first, second],
                    params: &[],
                    values: &mut [],
                    tick_rate: TickRate::DEFAULT,
                    only_culling: false,
                    shader_errors: &[],
                    texture_errors: &[],
                    tick: Tick(0),
                },
            ))
        };
        let texts = run(vec![], &mut first, &mut second);
        // The first `mode` label is the first group's.
        let label = texts
            .iter()
            .find(|(text, ..)| text == "mode")
            .expect("the first choice's label");
        let button = label.1 - Vec2::new(12.0, -4.0);
        run(vec![Event::PointerMoved(button)], &mut first, &mut second);
        run(click_at(button), &mut first, &mut second);
        run(vec![], &mut first, &mut second);
        let texts = run(vec![], &mut first, &mut second);
        let count = |name: &str| texts.iter().filter(|(text, ..)| text == name).count();
        // The first group's list is open: its button and its two options, and
        // the second group's closed button, which shows `fine`. A shared id
        // would open the second group's list too.
        assert_eq!(count("fast"), 2, "{texts:?}");
        assert_eq!(count("fine"), 2, "{texts:?}");
    }

    #[test]
    fn the_culling_line_is_under_the_chunks_group_only_while_the_world_is_too_large() {
        const LINE: &str = "over 8 chunks: drawn as culling";
        let metrics = Metrics::new();
        for only_culling in [false, true] {
            let mut chunks = ChunkSettings::default();
            let mut after = test_settings();
            let ctx = egui::Context::default();
            let output = frame(
                &ctx,
                vec![],
                &mut PanelData {
                    metrics: &metrics,
                    settings: &mut [&mut chunks, &mut after],
                    only_culling,
                    params: &[],
                    values: &mut [],
                    tick_rate: TickRate::DEFAULT,
                    shader_errors: &[],
                    texture_errors: &[],
                    tick: Tick(0),
                },
            );
            let texts = drawn(&output);
            let lines: Vec<f32> = texts
                .iter()
                .filter(|(text, ..)| text == LINE)
                .map(|(_, pos, _)| pos.y)
                .collect();
            if !only_culling {
                assert!(lines.is_empty(), "{texts:?}");
                continue;
            }
            let y = |wanted: &str| {
                texts
                    .iter()
                    .find(|(text, ..)| text == wanted)
                    .unwrap_or_else(|| panic!("{wanted} is missing from {texts:?}"))
                    .1
                    .y
            };
            // Once, after the group's last field and before the next group.
            assert_eq!(lines.len(), 1, "{texts:?}");
            assert!(
                y("remesh every frame") < lines[0] && lines[0] < y("shadows"),
                "{texts:?}"
            );
        }
    }

    #[test]
    fn a_metric_over_its_budget_is_red_and_one_within_is_not() {
        let metrics = metrics();
        let color_of = |texts: &[(String, Pos2, Color32)], name: &str| {
            texts
                .iter()
                .find(|(text, ..)| text == name)
                .map_or_else(|| panic!("{name} is missing"), |&(.., color)| color)
        };

        // 3 ms mean over a 2 ms budget.
        let mut over = test_settings();
        let ctx = egui::Context::default();
        let output = frame(
            &ctx,
            vec![],
            &mut PanelData {
                metrics: &metrics,
                settings: &mut [&mut over],
                params: &[],
                values: &mut [],
                tick_rate: TickRate::DEFAULT,
                only_culling: false,
                shader_errors: &[],
                texture_errors: &[],
                tick: Tick(0),
            },
        );
        let texts = drawn(&output);
        assert_eq!(color_of(&texts, "render.shadows"), OVER_BUDGET);
        assert_ne!(color_of(&texts, "ui"), OVER_BUDGET, "no budget on `ui`");
        assert_ne!(color_of(&texts, "frame"), OVER_BUDGET);

        // The same 3 ms mean within a 5 ms budget.
        let mut within = test_settings();
        within.budget = Duration::from_millis(5);
        let ctx = egui::Context::default();
        let output = frame(
            &ctx,
            vec![],
            &mut PanelData {
                metrics: &metrics,
                settings: &mut [&mut within],
                params: &[],
                values: &mut [],
                tick_rate: TickRate::DEFAULT,
                only_culling: false,
                shader_errors: &[],
                texture_errors: &[],
                tick: Tick(0),
            },
        );
        let texts = drawn(&output);
        assert_ne!(color_of(&texts, "render.shadows"), OVER_BUDGET);
    }

    #[test]
    fn a_click_on_the_checkbox_changes_the_setting_and_nothing_else() {
        let metrics = Metrics::new();
        let mut settings = test_settings();
        let ctx = egui::Context::default();
        let run = |events: Vec<Event>, settings: &mut TestSettings| {
            frame(
                &ctx,
                events,
                &mut PanelData {
                    metrics: &metrics,
                    settings: &mut [settings],
                    params: &[],
                    values: &mut [],
                    tick_rate: TickRate::DEFAULT,
                    only_culling: false,
                    shader_errors: &[],
                    texture_errors: &[],
                    tick: Tick(0),
                },
            )
        };
        let output = run(vec![], &mut settings);
        let label = drawn(&output)
            .into_iter()
            .find(|(text, ..)| text == "enabled")
            .expect("the checkbox's label");
        // A point inside the label: the whole widget is the click target.
        let at = label.1 + Vec2::new(4.0, 4.0);
        let click = vec![
            Event::PointerMoved(at),
            Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        run(click, &mut settings);
        assert!(!settings.enabled, "the click toggles the checkbox");
        assert_eq!(settings.quality, Quality::Medium);
        assert_eq!(settings.budget, Duration::from_millis(2));
    }

    #[test]
    fn an_untouched_budget_does_not_drift() {
        // 0.1 ms is not exact in f64 milliseconds; a frame with no edit must
        // leave the `Duration` as it was. Nor is a budget beyond the drag
        // range (1000 ms) clamped into it.
        for budget in [Duration::from_nanos(123_457), Duration::from_millis(1500)] {
            let metrics = Metrics::new();
            let mut settings = test_settings();
            settings.budget = budget;
            let ctx = egui::Context::default();
            for _ in 0..3 {
                frame(
                    &ctx,
                    vec![],
                    &mut PanelData {
                        metrics: &metrics,
                        settings: &mut [&mut settings],
                        params: &[],
                        values: &mut [],
                        tick_rate: TickRate::DEFAULT,
                        only_culling: false,
                        shader_errors: &[],
                        texture_errors: &[],
                        tick: Tick(0),
                    },
                );
            }
            assert_eq!(settings.budget, budget);
        }
    }

    /// Runs the panel on `ctx` with the failures of each kind and returns what
    /// it drew.
    fn with_failures(
        ctx: &egui::Context,
        metrics: &Metrics,
        shaders: &ReloadFailures,
        textures: &ReloadFailures,
    ) -> Vec<(String, Pos2, Color32)> {
        let output = frame(
            ctx,
            vec![],
            &mut PanelData {
                metrics,
                settings: &mut [],
                params: &[],
                values: &mut [],
                tick_rate: TickRate::DEFAULT,
                only_culling: false,
                shader_errors: shaders.as_slice(),
                texture_errors: textures.as_slice(),
                tick: Tick(0),
            },
        );
        drawn(&output)
    }

    #[test]
    fn a_shader_error_is_shown_in_red_and_hidden_after_a_success() {
        let metrics = Metrics::new();
        let ctx = egui::Context::default();
        let mut failures = ReloadFailures::default();
        let none = ReloadFailures::default();

        // Nothing failed: no section.
        let texts = with_failures(&ctx, &metrics, &failures, &none);
        assert!(!has(&texts, "Shaders"), "{texts:?}");

        failures.fail("cube", "12:5: expected `;`".to_owned());
        let texts = with_failures(&ctx, &metrics, &failures, &none);
        assert!(has(&texts, "Shaders") && has(&texts, "cube"), "{texts:?}");
        let message = texts
            .iter()
            .find(|(text, ..)| text == "12:5: expected `;`")
            .unwrap_or_else(|| panic!("the message is missing from {texts:?}"));
        assert_eq!(message.2, OVER_BUDGET);

        // A reload of another shader does not clear it.
        failures.succeed("ui");
        let texts = with_failures(&ctx, &metrics, &failures, &none);
        assert!(has(&texts, "12:5: expected `;`"), "{texts:?}");

        failures.succeed("cube");
        let texts = with_failures(&ctx, &metrics, &failures, &none);
        assert!(!has(&texts, "Shaders") && !has(&texts, "cube"), "{texts:?}");
        assert!(!has(&texts, "12:5: expected `;`"), "{texts:?}");
    }

    #[test]
    fn textures_are_listed_apart_from_shaders_and_only_while_they_fail() {
        let metrics = Metrics::new();
        let ctx = egui::Context::default();
        let mut shaders = ReloadFailures::default();
        let mut textures = ReloadFailures::default();

        textures.fail("test:stone", "not a readable PNG".to_owned());
        let texts = with_failures(&ctx, &metrics, &shaders, &textures);
        assert!(
            has(&texts, "Textures") && has(&texts, "test:stone"),
            "{texts:?}"
        );
        assert!(!has(&texts, "Shaders"), "{texts:?}");
        let message = texts
            .iter()
            .find(|(text, ..)| text == "not a readable PNG")
            .unwrap_or_else(|| panic!("the message is missing from {texts:?}"));
        assert_eq!(message.2, OVER_BUDGET);

        shaders.fail("cube", "expected `;`".to_owned());
        let texts = with_failures(&ctx, &metrics, &shaders, &textures);
        assert!(
            has(&texts, "Textures") && has(&texts, "Shaders"),
            "{texts:?}"
        );

        textures.succeed("test:stone");
        let texts = with_failures(&ctx, &metrics, &shaders, &textures);
        assert!(has(&texts, "Shaders"), "{texts:?}");
        assert!(!has(&texts, "Textures"), "{texts:?}");
        assert!(!has(&texts, "test:stone"), "{texts:?}");
    }

    #[test]
    fn a_new_failure_of_a_shader_replaces_its_old_one() {
        let mut failures = ReloadFailures::default();
        failures.fail("cube", "first".to_owned());
        failures.fail("ui", "other".to_owned());
        failures.fail("cube", "second".to_owned());
        assert_eq!(
            failures.as_slice(),
            [
                ReloadFailure {
                    name: "cube".to_owned(),
                    message: "second".to_owned()
                },
                ReloadFailure {
                    name: "ui".to_owned(),
                    message: "other".to_owned()
                },
            ]
        );
        failures.succeed("cube");
        failures.succeed("cube");
        assert_eq!(failures.as_slice().len(), 1);
    }
}
