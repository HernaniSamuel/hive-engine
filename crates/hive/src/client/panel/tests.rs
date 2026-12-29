//! The tests of the panel, over the whole of it: they share their helpers.

use std::time::Duration;

use hive_diagnostics::{Instant, Metrics, Quality, SettingsVisitor, Slider};
use hive_platform::IS_WEB;
use hive_render::egui::{Event, PointerButton, Pos2, RawInput, Rect, Shape, Vec2, pos2};

use super::super::drawing::ChunkSettings;
use super::super::history::{FRAMES, FrameSettings};
use super::super::map::{self, ChunkMap};
use super::super::readings::{self, Kind, Readings};
use super::super::saving::SaveSettings;
use super::super::tuning::Tuning;
use super::graph::{BACKGROUND, BAR, BUDGET_LINE};
use super::metrics::{Budgets, NO_NUMBER};
use super::settings::{NOT_SAVING, RESET};
use super::*;
use crate::Setting;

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

/// The rows of what `metrics` holds, and no others, so that a test says
/// which rows there are.
fn read(metrics: &Metrics) -> Readings {
    let mut readings = Readings::empty();
    readings.refresh(metrics);
    readings
}

fn input(events: Vec<Event>) -> RawInput {
    RawInput {
        // Wide enough for both windows.
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0))),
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
    data: &mut PanelData<'_, '_, '_>,
) -> egui::FullOutput {
    let mut state = PanelState::default();
    let mut run = |input| ctx.run_ui(input, |ui| show(ui.ctx(), &mut state, data));
    if ctx.cumulative_pass_nr() == 0 {
        run(input(vec![])).textures_delta.clear();
    }
    let mut output = run(input(events));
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
            readings: &read(&metrics),
            history: &FrameHistory::default(),
            settings: &mut [],
            params: &[],
            values: &mut [],
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: false,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
            tick: Tick(7),
        },
    );
    let texts = drawn(&output);
    // `render.shadows` and `sim.ticks` are parts, under their groups.
    for name in ["frame", "render", "shadows", "ui", "sim", "ticks"] {
        assert!(has(&texts, name), "{name} is missing from {texts:?}");
    }
    // Mean and max of `frame`, and the FPS they give; the unit is said
    // once, in the head of the table.
    assert!(has(&texts, "100 FPS"), "{texts:?}");
    assert!(has(&texts, "ms") && has(&texts, "10.000"), "{texts:?}");
    assert!(has(&texts, "3.000"));
    assert!(!texts.iter().any(|(text, ..)| text.contains("000 ms")));
    assert!(has(&texts, "tick 7 at 30 Hz"));
    // No settings and no parameters: no headers for them.
    assert!(!has(&texts, "Settings") && !has(&texts, "parameters"));
}

/// Draws `readings` alone on the panel.
fn table_of(readings: &Readings) -> Vec<(String, Pos2, Color32)> {
    let output = frame(
        &egui::Context::default(),
        vec![],
        &mut PanelData {
            readings,
            history: &FrameHistory::default(),
            settings: &mut [],
            params: &[],
            values: &mut [],
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: false,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
            tick: Tick(0),
        },
    );
    drawn(&output)
}

#[test]
fn before_any_frame_the_engines_rows_are_there_without_numbers() {
    let texts = table_of(&Readings::new());
    assert!(has(&texts, "FPS: no frame time yet"), "{texts:?}");
    for name in ["frame", "work", "audio", "mix"] {
        assert!(has(&texts, name), "{name} is missing from {texts:?}");
    }
    assert!(has(&texts, NO_NUMBER), "{texts:?}");
}

#[test]
fn rows_are_drawn_by_group_under_its_head_and_parts_indented() {
    const GPU_UI: Metric = Metric::new("gpu.ui");
    const RENDER_UI: Metric = Metric::new("render.ui");
    let mut metrics = Metrics::new();
    for metric in [
        UI,
        RENDER_UI,
        GPU_UI,
        Metric::new("render"),
        Metric::new("frame.work"),
        FRAME,
    ] {
        metrics.record(metric, Duration::from_millis(1));
    }
    metrics.end_frame(Instant::now());
    let texts = table_of(&read(&metrics));
    // The name column, from the top, under the head of the columns.
    let top = position(&texts, "ms", 0);
    let mut names: Vec<_> = texts
        .iter()
        .filter(|(_, at, _)| at.x.to_bits() == top.x.to_bits() && at.y > top.y)
        .map(|(text, at, _)| (at.y, text.as_str()))
        .collect();
    names.sort_by(|a, b| a.0.total_cmp(&b.0));
    let names: Vec<_> = names.into_iter().map(|(_, text)| text).collect();
    assert_eq!(
        names,
        ["frame", "  work", "gpu", "  ui", "render", "  ui", "ui",]
    );
    // `gpu` has no metric of its own, so its head has no numbers;
    // `render` has one.
    let numbers_beside = |name: &str| {
        let at = position(&texts, name, 0);
        texts
            .iter()
            .filter(|(_, other, _)| other.y.to_bits() == at.y.to_bits() && other.x > at.x)
            .count()
    };
    assert_eq!(numbers_beside("gpu"), 0, "{texts:?}");
    assert_eq!(numbers_beside("render"), 2, "{texts:?}");
}

#[test]
fn an_idle_row_is_grey_with_its_last_numbers() {
    let start = Instant::now();
    let mut metrics = Metrics::new();
    metrics.record(SHADOWS, Duration::from_millis(3));
    metrics.end_frame(start);
    let mut readings = read(&metrics);
    let color = |texts: &[(String, Pos2, Color32)], wanted: &str| {
        texts
            .iter()
            .find(|(text, ..)| text.trim() == wanted)
            .map_or_else(|| panic!("{wanted} is missing"), |&(.., color)| color)
    };
    let busy = color(&table_of(&readings), "3.000");

    metrics.end_frame(start + Duration::from_secs(2));
    readings.refresh(&metrics);
    let texts = table_of(&readings);
    let idle = color(&texts, "3.000");
    assert_ne!(idle, busy);
    assert_eq!(color(&texts, "shadows"), idle, "the whole row");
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
            readings: &read(&metrics),
            history: &FrameHistory::default(),
            settings: &mut [],
            params: &[],
            values: &mut [],
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: false,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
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
            readings: &read(&metrics),
            history: &FrameHistory::default(),
            settings: &mut [],
            params: &params,
            values: &mut values,
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: false,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
            tick: Tick(0),
        },
    );
    let texts = drawn(&output);
    assert!(has(&texts, "Settings") && has(&texts, "parameters"));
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
            readings: &read(&metrics),
            history: &FrameHistory::default(),
            settings: &mut [&mut settings],
            params: &[],
            values: &mut [],
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: false,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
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
            readings: &read(&metrics),
            history: &FrameHistory::default(),
            settings: &mut [settings],
            params: &[],
            values: &mut [],
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: false,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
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

/// A group of a toggle and one or two sliders, all from 0 to 10.
struct SliderSettings {
    name: &'static str,
    labels: &'static [&'static str],
    toggle: bool,
    values: [f32; 2],
}

impl SliderSettings {
    /// The defaults of the sliders, in order.
    const DEFAULTS: [f32; 2] = [2.5, 7.5];

    fn new(name: &'static str, labels: &'static [&'static str]) -> Self {
        Self {
            name,
            labels,
            toggle: true,
            values: Self::DEFAULTS,
        }
    }
}

impl Settings for SliderSettings {
    fn name(&self) -> &'static str {
        self.name
    }

    fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
        visitor.toggle("on", &mut self.toggle);
        for ((label, value), default) in
            self.labels.iter().zip(&mut self.values).zip(Self::DEFAULTS)
        {
            visitor.slider(&Slider::new(label, 0.0..=10.0, default), value);
        }
    }
}

/// The values as bits: what was written, exactly.
fn bits(values: [f32; 2]) -> [u32; 2] {
    values.map(f32::to_bits)
}

/// Runs the panel for one frame with `groups` as its settings.
fn groups_frame(
    ctx: &egui::Context,
    events: Vec<Event>,
    groups: &mut [&mut dyn Settings],
) -> Vec<(String, Pos2, Color32)> {
    let metrics = Metrics::new();
    drawn(&frame(
        ctx,
        events,
        &mut PanelData {
            readings: &read(&metrics),
            history: &FrameHistory::default(),
            settings: groups,
            params: &[],
            values: &mut [],
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: false,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
            tick: Tick(0),
        },
    ))
}

/// Where the `nth` text `wanted` was drawn.
fn position(texts: &[(String, Pos2, Color32)], wanted: &str, nth: usize) -> Pos2 {
    texts
        .iter()
        .filter(|(text, ..)| text == wanted)
        .nth(nth)
        .unwrap_or_else(|| panic!("no {wanted} number {nth} in {texts:?}"))
        .1
}

/// A held value is marked and stays while the game's moves; the reset
/// takes the mark and gives the game's back.
#[test]
fn a_slider_the_player_holds_is_marked_until_the_reset() {
    let ctx = egui::Context::default();
    let mut tuning = Tuning::default();
    let mut settings = SliderSettings::new("audio", &["echo level", "other"]);
    let shown = |tuning: &Tuning, settings: &mut SliderSettings, events| {
        groups_frame(&ctx, events, &mut [&mut tuning.over(settings)])
    };
    // A value that no number of the panel's box can show exactly.
    let asked = 1.234_567_8_f32;
    tuning.ask(Setting::EchoLevel, asked);
    let mut texts = shown(&tuning, &mut settings, vec![]);
    for _ in 0..3 {
        texts = shown(&tuning, &mut settings, vec![]);
    }
    assert!(has(&texts, "echo level"), "{texts:?}");
    assert!(!has(&texts, "echo level *"), "{texts:?}");
    assert_eq!(settings.values[0].to_bits(), asked.to_bits());

    // The left end of the first rail is 0.
    let at = pos2(
        position(&texts, "audio", 0).x + 2.0,
        position(&texts, "echo level", 0).y + 6.0,
    );
    shown(&tuning, &mut settings, vec![Event::PointerMoved(at)]);
    for event in click_at(at) {
        shown(&tuning, &mut settings, vec![event]);
    }
    tuning.ask(Setting::EchoLevel, 1.5);
    let texts = shown(&tuning, &mut settings, vec![]);
    assert!(has(&texts, "echo level *"), "{texts:?}");
    assert!(
        has(&texts, "other"),
        "only the slider that is held: {texts:?}"
    );
    assert_eq!(settings.values[0].to_bits(), 0.0_f32.to_bits());

    let at = position(&texts, RESET, 0) + Vec2::new(4.0, 4.0);
    shown(&tuning, &mut settings, vec![Event::PointerMoved(at)]);
    for event in click_at(at) {
        shown(&tuning, &mut settings, vec![event]);
    }
    let texts = shown(&tuning, &mut settings, vec![]);
    assert!(has(&texts, "echo level"), "{texts:?}");
    assert!(!has(&texts, "echo level *"), "{texts:?}");
    assert_eq!(settings.values[0].to_bits(), 1.5_f32.to_bits());
}

#[test]
fn a_slider_shows_its_label_and_value_and_a_press_on_its_rail_writes_it() {
    let ctx = egui::Context::default();
    let mut settings = SliderSettings::new("echo", &["near", "far"]);
    let texts = groups_frame(&ctx, vec![], &mut [&mut settings]);
    assert!(has(&texts, "near") && has(&texts, "far"), "{texts:?}");
    assert!(has(&texts, "2.50") || has(&texts, "2.5"), "{texts:?}");
    assert!(has(&texts, "7.50") || has(&texts, "7.5"), "{texts:?}");
    // The rail starts where the group's widgets do, level with its label:
    // its left end is the range's start.
    let at = pos2(
        position(&texts, "echo", 0).x + 2.0,
        position(&texts, "near", 0).y + 6.0,
    );
    groups_frame(&ctx, vec![Event::PointerMoved(at)], &mut [&mut settings]);
    // Held for a frame: a slider reads the pointer while it is down.
    for event in click_at(at) {
        groups_frame(&ctx, vec![event], &mut [&mut settings]);
    }
    assert_eq!(bits(settings.values), bits([0.0, 7.5]));
}

/// A group of one logarithmic slider, from 100 to 10 000.
struct LogSettings(f32);

impl Settings for LogSettings {
    fn name(&self) -> &'static str {
        "filter"
    }

    fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
        let slider = Slider {
            logarithmic: true,
            ..Slider::new("cutoff", 100.0..=10_000.0, 800.0)
        };
        visitor.slider(&slider, &mut self.0);
    }
}

#[test]
fn the_middle_of_a_logarithmic_slider_is_the_geometric_mean_of_its_range() {
    let ctx = egui::Context::default();
    let mut settings = LogSettings(100.0);
    let texts = groups_frame(&ctx, vec![], &mut [&mut settings]);
    // The rail starts where the group's widgets do and is
    // `slider_width` long, with the same margin for the handle at both
    // ends, so its middle is half of that along.
    let width = ctx.global_style().spacing.slider_width;
    let at = pos2(
        position(&texts, "filter", 0).x + width / 2.0,
        position(&texts, "cutoff", 0).y + 6.0,
    );
    groups_frame(&ctx, vec![Event::PointerMoved(at)], &mut [&mut settings]);
    for event in click_at(at) {
        groups_frame(&ctx, vec![event], &mut [&mut settings]);
    }
    // The square root of 100 times 10 000, to within the two points or so
    // the click may be off by; a linear slider would give about 5 050.
    assert!((900.0..=1100.0).contains(&settings.0), "{}", settings.0);
}

#[test]
fn drawing_leaves_a_value_outside_the_range_as_it_is() {
    let ctx = egui::Context::default();
    let mut settings = SliderSettings::new("echo", &["near", "far"]);
    settings.values = [25.0, -3.0];
    for _ in 0..3 {
        groups_frame(&ctx, vec![], &mut [&mut settings]);
    }
    assert_eq!(bits(settings.values), bits([25.0, -3.0]));
}

#[test]
fn reset_restores_the_sliders_of_its_group_and_nothing_else() {
    let ctx = egui::Context::default();
    let mut first = SliderSettings::new("first", &["near", "far"]);
    let mut second = SliderSettings::new("second", &["low"]);
    for settings in [&mut first, &mut second] {
        settings.toggle = false;
        settings.values = [1.0, 9.0];
    }
    let texts = groups_frame(&ctx, vec![], &mut [&mut first, &mut second]);
    let buttons = texts.iter().filter(|(text, ..)| text == RESET).count();
    assert_eq!(buttons, 2, "one button per group: {texts:?}");
    let at = position(&texts, RESET, 0) + Vec2::new(4.0, 4.0);
    groups_frame(
        &ctx,
        vec![Event::PointerMoved(at)],
        &mut [&mut first, &mut second],
    );
    groups_frame(&ctx, click_at(at), &mut [&mut first, &mut second]);
    assert_eq!(bits(first.values), bits(SliderSettings::DEFAULTS));
    assert!(!first.toggle, "a toggle is not reset");
    // `second` lists one slider, so its other number is never touched.
    assert_eq!(bits(second.values), bits([1.0, 9.0]));
    assert!(!second.toggle);
}

#[test]
fn a_group_without_sliders_has_no_reset_button() {
    let ctx = egui::Context::default();
    let mut plain = test_settings();
    let texts = groups_frame(&ctx, vec![], &mut [&mut plain]);
    assert!(has(&texts, "enabled"), "{texts:?}");
    assert!(!has(&texts, RESET), "{texts:?}");
    // With a group that has a slider beside it, only that one has it.
    let ctx = egui::Context::default();
    let mut sliders = SliderSettings::new("echo", &["near"]);
    let texts = groups_frame(&ctx, vec![], &mut [&mut plain, &mut sliders]);
    let buttons: Vec<_> = texts.iter().filter(|(text, ..)| text == RESET).collect();
    assert_eq!(buttons.len(), 1, "{texts:?}");
    assert!(buttons[0].1.y > position(&texts, "near", 0).y);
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
                readings: &read(&metrics),
                history: &FrameHistory::default(),
                settings: &mut [first, second],
                params: &[],
                values: &mut [],
                tick_rate: TickRate::DEFAULT,
                large_world: false,
                streamed: false,
                shader_errors: &[],
                texture_errors: &[],
                game: None,
                save: None,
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
fn the_large_world_line_is_under_the_chunks_group_only_while_the_world_is_too_large() {
    const LINE: &str = "over 8 chunks: cubes, naive drawn as greedy";
    let metrics = Metrics::new();
    for large_world in [false, true] {
        let mut chunks = ChunkSettings::default();
        let mut after = test_settings();
        let ctx = egui::Context::default();
        let output = frame(
            &ctx,
            vec![],
            &mut PanelData {
                readings: &read(&metrics),
                history: &FrameHistory::default(),
                settings: &mut [&mut chunks, &mut after],
                large_world,
                streamed: false,
                params: &[],
                values: &mut [],
                tick_rate: TickRate::DEFAULT,
                shader_errors: &[],
                texture_errors: &[],
                game: None,
                save: None,
                tick: Tick(0),
            },
        );
        let texts = drawn(&output);
        let lines: Vec<f32> = texts
            .iter()
            .filter(|(text, ..)| text == LINE)
            .map(|(_, pos, _)| pos.y)
            .collect();
        if !large_world {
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
            readings: &read(&metrics),
            history: &FrameHistory::default(),
            settings: &mut [&mut over],
            params: &[],
            values: &mut [],
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: false,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
            tick: Tick(0),
        },
    );
    let texts = drawn(&output);
    assert_eq!(color_of(&texts, "  shadows"), OVER_BUDGET);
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
            readings: &read(&metrics),
            history: &FrameHistory::default(),
            settings: &mut [&mut within],
            params: &[],
            values: &mut [],
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: false,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
            tick: Tick(0),
        },
    );
    let texts = drawn(&output);
    assert_ne!(color_of(&texts, "  shadows"), OVER_BUDGET);
}

/// What the frame graph drew: its area, its bars from left to right with
/// their colors, and the height of the budget's line.
struct Graph {
    area: Rect,
    bars: Vec<(Rect, Color32)>,
    line: Option<f32>,
}

/// Adds what `shape` draws of the graph to `areas` and `graph`.
fn walk_graph(shape: &Shape, areas: &mut Vec<Rect>, graph: &mut Graph) {
    match shape {
        Shape::Rect(rect) if rect.fill == BACKGROUND => areas.push(rect.rect),
        Shape::Rect(rect) if rect.fill == BAR || rect.fill == OVER_BUDGET => {
            graph.bars.push((rect.rect, rect.fill));
        }
        Shape::LineSegment { points, stroke } if stroke.color == BUDGET_LINE => {
            assert!(graph.line.replace(points[0].y).is_none(), "one line");
        }
        Shape::Vec(shapes) => shapes
            .iter()
            .for_each(|shape| walk_graph(shape, areas, graph)),
        _ => {}
    }
}

/// Runs the panel with `times` as the history and `settings` as its groups.
fn graph(times: &[Duration], settings: &mut [&mut dyn Settings]) -> Graph {
    let metrics = metrics();
    let mut history = FrameHistory::default();
    for &time in times {
        history.push(time);
    }
    let ctx = egui::Context::default();
    // As the panel's own context: a window fading in would tint the shapes.
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    let output = frame(
        &ctx,
        vec![],
        &mut PanelData {
            readings: &read(&metrics),
            history: &history,
            settings,
            params: &[],
            values: &mut [],
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: false,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
            tick: Tick(0),
        },
    );
    let mut areas = Vec::new();
    let mut graph = Graph {
        area: Rect::NOTHING,
        bars: Vec::new(),
        line: None,
    };
    for clipped in &output.shapes {
        walk_graph(&clipped.shape, &mut areas, &mut graph);
    }
    assert_eq!(areas.len(), 1, "one graph");
    graph.area = areas[0];
    graph
}

/// How far up the graph `y` is, from 0 at the bottom to 1 at the top.
fn height_of(graph: &Graph, y: f32) -> f32 {
    (graph.area.bottom() - y) / graph.area.height()
}

fn assert_near(got: f32, wanted: f32) {
    assert!((got - wanted).abs() < 1e-3, "{got}, not {wanted}");
}

#[test]
fn a_bar_is_red_when_over_the_budget_by_more_than_a_millisecond() {
    let us = Duration::from_micros;
    let times = [us(8_350), us(17_700), us(17_701), us(100_000)];
    let mut settings = FrameSettings::default();
    let graph = graph(&times, &mut [&mut settings]);
    let colors: Vec<_> = graph.bars.iter().map(|&(_, color)| color).collect();
    assert_eq!(colors, [BAR, BAR, OVER_BUDGET, OVER_BUDGET]);
    // A quarter of the scale, and one above it, cut at the top.
    assert_near(height_of(&graph, graph.bars[0].0.top()), 0.25);
    assert_near(height_of(&graph, graph.bars[3].0.top()), 1.0);
    // The newest at the right edge, one beside the other.
    assert_near(graph.bars[3].0.right(), graph.area.right());
    assert_near(graph.bars[2].0.right(), graph.bars[3].0.left());
}

#[test]
fn a_full_history_fills_the_graph() {
    let times = [Duration::from_millis(5); FRAMES];
    let graph = graph(&times, &mut []);
    assert_eq!(graph.bars.len(), 240);
    assert_near(graph.bars[0].0.left(), graph.area.left());
    assert_near(graph.bars[239].0.right(), graph.area.right());
}

#[test]
fn the_budget_line_follows_the_setting() {
    let times = [Duration::from_millis(30)];
    // The budget, the line's height and the color of a 30 ms bar.
    for (budget, height, color) in [
        (16_700, 0.5, OVER_BUDGET),
        (8_350, 0.25, OVER_BUDGET),
        (31_000, 31.0 / 33.4, BAR),
        // Above the scale, which then grows to hold it.
        (50_000, 1.0, BAR),
    ] {
        let mut settings = OneBudget(FRAME, Duration::from_micros(budget));
        let graph = graph(&times, &mut [&mut settings]);
        assert_near(height_of(&graph, graph.line.expect("a line")), height);
        assert_eq!(graph.bars[0].1, color, "{budget} us");
    }
}

#[test]
fn without_a_frame_budget_there_is_no_line_and_no_red_bar() {
    let mut other = test_settings();
    let graph = graph(&[Duration::from_millis(100)], &mut [&mut other]);
    assert_eq!(graph.line, None);
    assert_eq!(graph.bars[0].1, BAR);
}

#[test]
fn the_frame_group_budgets_the_frame_at_16_7_ms() {
    let mut settings = FrameSettings::default();
    let mut budgets = Budgets::default();
    settings.visit(&mut budgets);
    assert_eq!(settings.name(), "frame");
    assert_eq!(budgets.0, [(FRAME, Duration::from_micros(16_700))]);
}

/// A group with one budget, `limit` on `metric`.
struct OneBudget(Metric, Duration);

impl Settings for OneBudget {
    fn name(&self) -> &'static str {
        "one"
    }

    fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
        visitor.budget(self.0, &mut self.1);
    }
}

/// Where the window titled `title` is, if it was ever drawn on `ctx`.
fn window_of(ctx: &egui::Context, title: &str) -> Option<Rect> {
    ctx.memory(|memory| memory.area_rect(egui::Id::unique(Some(title))))
}

/// Runs the panel on a 1280x720 screen with `count` parameters, after the
/// pointer scrolled by `scroll` points over the settings' window. Says where
/// that window is and what it drew.
fn tall(count: usize, scroll: f32) -> (Rect, Vec<(String, Pos2, Color32)>) {
    let metrics = metrics();
    let params: Vec<ParamDef> = (0..count).map(|i| def(&format!("test:p{i}"))).collect();
    let mut values = vec![0.5; count];
    let ctx = egui::Context::default();
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    let mut state = PanelState::default();
    let mut run = |events: Vec<Event>| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0))),
            events,
            ..RawInput::default()
        };
        let history = FrameHistory::default();
        let mut data = PanelData {
            readings: &read(&metrics),
            history: &history,
            settings: &mut [],
            params: &params,
            values: &mut values,
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: false,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
            tick: Tick(0),
        };
        let mut output = ctx.run_ui(input, |ui| show(ui.ctx(), &mut state, &mut data));
        output.textures_delta.clear();
        output
    };
    run(vec![]);
    run(vec![Event::PointerMoved(Pos2::new(1100.0, 300.0))]);
    run(vec![Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: Vec2::new(0.0, -scroll),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    }]);
    // egui spreads a scroll over several frames.
    for _ in 0..60 {
        run(vec![]);
    }
    let output = run(vec![]);
    let window = window_of(&ctx, "Settings").expect("the settings' window");
    (window, drawn(&output))
}

#[test]
fn settings_taller_than_the_screen_fit_it_and_scroll_to_their_end() {
    let (window, texts) = tall(30, 0.0);
    assert!(window.bottom() <= 720.0, "{window:?}");
    assert!(
        window.height() > 690.0,
        "all the height there is: {window:?}"
    );
    assert!(has(&texts, "test:p0"), "{texts:?}");
    assert!(!has(&texts, "test:p29"), "below the window");

    let (scrolled, texts) = tall(30, 5000.0);
    assert_eq!(scrolled, window);
    assert!(has(&texts, "test:p29"), "{texts:?}");
    assert!(!has(&texts, "test:p0"), "above the window");
}

#[test]
fn a_window_that_fits_is_only_as_tall_as_its_content() {
    let (window, texts) = tall(2, 0.0);
    assert!(window.height() < 500.0, "{window:?}");
    assert!(has(&texts, "test:p1"), "{texts:?}");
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
                readings: &read(&metrics),
                history: &FrameHistory::default(),
                settings: &mut [settings],
                params: &[],
                values: &mut [],
                tick_rate: TickRate::DEFAULT,
                large_world: false,
                streamed: false,
                shader_errors: &[],
                texture_errors: &[],
                game: None,
                save: None,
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
                    readings: &read(&metrics),
                    history: &FrameHistory::default(),
                    settings: &mut [&mut settings],
                    params: &[],
                    values: &mut [],
                    tick_rate: TickRate::DEFAULT,
                    large_world: false,
                    streamed: false,
                    shader_errors: &[],
                    texture_errors: &[],
                    game: None,
                    save: None,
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
            readings: &read(metrics),
            history: &FrameHistory::default(),
            settings: &mut [],
            params: &[],
            values: &mut [],
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: false,
            shader_errors: shaders.as_slice(),
            texture_errors: textures.as_slice(),
            game: None,
            save: None,
            tick: Tick(0),
        },
    );
    drawn(&output)
}

/// Runs the panel with `save` and no other settings and returns what it
/// drew.
fn with_save(save: Option<SavePanel<'_, '_>>) -> Vec<(String, Pos2, Color32)> {
    let output = frame(
        &egui::Context::default(),
        vec![],
        &mut PanelData {
            readings: &Readings::empty(),
            history: &FrameHistory::default(),
            settings: &mut [],
            params: &[],
            values: &mut [],
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: false,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save,
            tick: Tick(0),
        },
    );
    drawn(&output)
}

/// Runs the panel of a hosted game with `status` and a save, paused or
/// not, and returns what it drew.
fn with_game(status: &GameStatus, paused: bool) -> Vec<(String, Pos2, Color32)> {
    let mut settings = SaveSettings::default();
    let saved = SaveStatus::Saved(Duration::from_secs(3));
    let output = frame(
        &egui::Context::default(),
        vec![],
        &mut PanelData {
            readings: &Readings::empty(),
            history: &FrameHistory::default(),
            settings: &mut [],
            params: &[],
            values: &mut [],
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: false,
            shader_errors: &[],
            texture_errors: &[],
            game: Some(status),
            save: Some(SavePanel {
                settings: &mut settings,
                status: Some(&saved),
                generator: None,
                paused,
            }),
            tick: Tick(0),
        },
    );
    drawn(&output)
}

#[test]
fn the_game_group_has_a_line_for_each_state() {
    let failed = GameStatus::Failed("error: expected one of".to_owned());
    let paused = GameStatus::Paused("the fixture panics".to_owned());
    for (status, line, red) in [
        (GameStatus::Running, "running", false),
        (GameStatus::Building, "building...", false),
        (GameStatus::Reloaded, "reloaded", false),
        (failed, "error: expected one of", true),
        (paused, "paused: the fixture panics", true),
    ] {
        let texts = with_game(&status, false);
        assert!(has(&texts, "game"), "{status:?}");
        let color = texts.iter().find(|(text, ..)| text == line);
        let color = color.unwrap_or_else(|| panic!("no {line}: {texts:?}")).2;
        assert_eq!(color == RELOAD_ERROR, red, "{status:?}");
    }
    assert!(!has(&with_save(None), "game"));
}

#[test]
fn a_paused_game_says_that_nothing_is_being_saved() {
    let texts = with_game(&GameStatus::Running, false);
    assert!(has(&texts, "saved 3 s ago") && !has(&texts, NOT_SAVING));
    let texts = with_game(&GameStatus::Building, true);
    assert!(has(&texts, NOT_SAVING) && !has(&texts, "saved 3 s ago"));
}

#[test]
fn the_save_group_and_its_line_are_shown_only_with_a_save() {
    let texts = with_save(None);
    for absent in ["Settings", "save", "interval (s)", "not saved yet"] {
        assert!(!has(&texts, absent), "{absent}: {texts:?}");
    }

    let mut settings = SaveSettings::default();
    let mut shown = |status: Option<&SaveStatus>, generator| {
        let texts = with_save(Some(SavePanel {
            settings: &mut settings,
            status,
            generator,
            paused: false,
        }));
        assert!(
            has(&texts, "save") && has(&texts, "interval (s)"),
            "{texts:?}"
        );
        texts
    };
    assert!(has(&shown(None, None), "not saved yet"));
    let saved = SaveStatus::Saved(Duration::from_millis(3900));
    let texts = shown(Some(&saved), None);
    assert!(has(&texts, "saved 3 s ago"), "{texts:?}");
    assert!(!texts.iter().any(|(text, ..)| text.contains("seams")));

    let failed = SaveStatus::Failed("the disk is full".to_owned());
    let texts = shown(Some(&failed), Some(7));
    let reason = texts
        .iter()
        .find(|(text, ..)| text == "the disk is full")
        .unwrap_or_else(|| panic!("the reason is missing from {texts:?}"));
    assert_eq!(reason.2, OVER_BUDGET);
    assert!(has(&texts, "edited with generator 7: there may be seams"));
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

/// Everything the two windows may show, for the tests of the places: every
/// kind of group, a game's state, failures and a failed save.
struct Everything {
    settings: TestSettings,
    chunks: ChunkSettings,
    frame: FrameSettings,
    save: SaveSettings,
    status: SaveStatus,
    game: GameStatus,
    shaders: ReloadFailures,
    params: [ParamDef; 2],
    values: [f32; 2],
}

impl Everything {
    fn new() -> Self {
        let mut shaders = ReloadFailures::default();
        shaders.fail("cube", "12:5: expected `;`".to_owned());
        Self {
            settings: test_settings(),
            chunks: ChunkSettings::default(),
            frame: FrameSettings::default(),
            save: SaveSettings::default(),
            status: SaveStatus::Failed("the disk is full".to_owned()),
            game: GameStatus::Reloaded,
            shaders,
            params: [def("test:a"), def("test:b")],
            values: [0.25, 0.75],
        }
    }
}

/// The panel on a screen of `size`, kept from one run to the next.
struct Screen {
    ctx: egui::Context,
    size: Vec2,
    state: PanelState,
}

impl Screen {
    fn new(width: f32, height: f32) -> Self {
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        Self {
            ctx,
            size: Vec2::new(width, height),
            state: PanelState::default(),
        }
    }

    /// Runs the panel once on `events`, with `all`, the rows `readings` and
    /// `history`, and the map of a world with view distance 16, the
    /// sandbox's largest, if `map` is given.
    fn run(
        &mut self,
        events: Vec<Event>,
        all: &mut Everything,
        readings: &Readings,
        history: &FrameHistory,
        map: Option<&ChunkMap>,
    ) -> egui::FullOutput {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events,
            ..RawInput::default()
        };
        let mut data = PanelData {
            readings,
            history,
            settings: &mut [&mut all.settings, &mut all.chunks, &mut all.frame],
            params: &all.params,
            values: &mut all.values,
            tick_rate: TickRate::DEFAULT,
            large_world: false,
            streamed: true,
            shader_errors: all.shaders.as_slice(),
            texture_errors: &[],
            game: Some(&all.game),
            save: Some(SavePanel {
                settings: &mut all.save,
                status: Some(&all.status),
                generator: None,
                paused: false,
            }),
            tick: Tick(7),
        };
        let state = &mut self.state;
        let mut output = self.ctx.run_ui(input, |ui| {
            show(ui.ctx(), state, &mut data);
            if let Some(map) = map {
                map::show(ui.ctx(), map, map_place(ui.ctx()));
            }
        });
        output.textures_delta.clear();
        output
    }

    /// The output of the third run with nothing new: every window has its
    /// size by then.
    fn settled(
        &mut self,
        all: &mut Everything,
        readings: &Readings,
        history: &FrameHistory,
        map: Option<&ChunkMap>,
    ) -> egui::FullOutput {
        for _ in 0..2 {
            self.run(vec![], all, readings, history, map);
        }
        self.run(vec![], all, readings, history, map)
    }
}

/// Every row of the engine's, with `value` (and `count` for a gauge) once, and
/// then only every other row, those at `phase`, with twice as much: the
/// others are idle.
fn every_row(value: Duration, count: u64, phase: usize) -> Readings {
    let rows = || {
        readings::KNOWN
            .iter()
            // Recorded on the web alone, and elsewhere it would add a row.
            .filter(|(metric, _)| IS_WEB || *metric != JOBS_MESSAGES)
            .enumerate()
    };
    let start = Instant::now();
    let mut metrics = Metrics::new();
    for (_, &(metric, kind)) in rows() {
        match kind {
            Kind::Timing => metrics.record(metric, value),
            Kind::Gauge => metrics.gauge(metric, count),
        }
    }
    metrics.end_frame(start);
    let mut readings = Readings::new();
    readings.refresh(&metrics);
    for (index, &(metric, kind)) in rows() {
        if index % 2 != phase {
            continue;
        }
        match kind {
            Kind::Timing => metrics.record(metric, value * 2),
            Kind::Gauge => metrics.gauge(metric, count * 2),
        }
    }
    metrics.end_frame(start + Duration::from_secs(2));
    readings.refresh(&metrics);
    readings
}

/// Where every text was drawn, and what it says.
fn places(output: &egui::FullOutput) -> Vec<(String, Pos2)> {
    drawn(output)
        .into_iter()
        .map(|(text, at, _)| (text, at))
        .collect()
}

/// The bounds of every shape that starts right of `left`: the widgets of the
/// settings' window, their texts included.
fn right_of(output: &egui::FullOutput, left: f32) -> Vec<Rect> {
    output
        .shapes
        .iter()
        .map(|clipped| clipped.shape.visual_bounding_rect())
        .filter(|rect| rect.is_finite() && rect.left() >= left)
        .collect()
}

#[test]
fn nothing_moves_when_every_metric_its_idleness_and_the_graph_change() {
    // Two runs that differ in every value, in which rows are idle and in the
    // graph.
    let first = every_row(Duration::from_micros(7), 1, 0);
    let second = every_row(Duration::from_millis(450), 1_000_000, 1);
    let mut histories = [FrameHistory::default(), FrameHistory::default()];
    histories[0].push(Duration::from_millis(2));
    for _ in 0..FRAMES {
        histories[1].push(Duration::from_millis(40));
    }
    // Tall enough for every row and group to be whole, wide and narrow; the
    // narrow one in both tabs.
    for (width, tab) in [
        (1280.0, Tab::Metrics),
        (800.0, Tab::Metrics),
        (800.0, Tab::Settings),
    ] {
        let mut all = Everything::new();
        let mut screen = Screen::new(width, 2400.0);
        screen.state.tab = tab;
        let before = screen.settled(&mut all, &first, &histories[0], None);
        let after = screen.settled(&mut all, &second, &histories[1], None);
        let (before_texts, after_texts) = (places(&before), places(&after));
        assert_eq!(before_texts.len(), after_texts.len(), "{width} {tab:?}");
        for ((old, old_at), (new, new_at)) in before_texts.iter().zip(&after_texts) {
            assert_eq!(old_at, new_at, "{width} {tab:?}: {old} then {new}");
        }
        if width >= NARROW {
            let left = width - MARGIN - SETTINGS_WIDTH;
            let widgets = right_of(&before, left);
            assert!(widgets.len() > 20, "the settings' widgets: {widgets:?}");
            assert_eq!(widgets, right_of(&after, left));
        }
        if tab == Tab::Metrics {
            let has_name = |wanted: &str| before_texts.iter().any(|(text, _)| text == wanted);
            assert!(has_name("frame") && has_name("  triangles"), "every row");
            let idle = |texts: &[(String, Pos2, Color32)]| {
                texts
                    .iter()
                    .filter(|(text, ..)| text == "  work")
                    .map(|&(.., color)| color)
                    .collect::<Vec<_>>()
            };
            assert_ne!(idle(&drawn(&before)), idle(&drawn(&after)), "idle rows");
        } else {
            assert!(before_texts.iter().any(|(text, _)| text == "test:a"));
        }
    }
}

#[test]
fn the_middle_of_1280_points_is_free_beside_the_map_of_the_largest_view() {
    let mut all = Everything::new();
    let map = ChunkMap::empty(16 + 2);
    let mut screen = Screen::new(1280.0, 720.0);
    let history = FrameHistory::default();
    screen.settled(&mut all, &Readings::new(), &history, Some(&map));
    let [metrics, settings, chunks] =
        ["HIVE debug", "Settings", "Chunks"].map(|title| window_of(&screen.ctx, title).unwrap());
    // 200 points in the middle, over the whole height.
    for window in [metrics, settings, chunks] {
        assert!(
            window.right() <= 540.0 || window.left() >= 740.0,
            "{window:?}"
        );
        assert!(window.bottom() <= 720.0, "{window:?}");
    }
    assert!((metrics.width() - METRICS_WIDTH).abs() < 1.0, "{metrics:?}");
    assert!(
        (settings.width() - SETTINGS_WIDTH).abs() < 1.0,
        "{settings:?}"
    );
    assert!(chunks.height() > 300.0, "unfolded: {chunks:?}");
    assert!(chunks.right() < settings.left(), "left of the settings");
}

#[test]
fn the_map_starts_folded_under_1200_points_and_stands_at_the_edge_when_narrow() {
    let map = ChunkMap::empty(16 + 2);
    for (width, folded, narrow) in [
        (1200.0, false, false),
        (1199.0, true, false),
        (1000.0, true, false),
        (999.0, true, true),
    ] {
        let mut all = Everything::new();
        let mut screen = Screen::new(width, 720.0);
        screen.settled(
            &mut all,
            &Readings::new(),
            &FrameHistory::default(),
            Some(&map),
        );
        let chunks = window_of(&screen.ctx, "Chunks").unwrap();
        assert_eq!(chunks.height() < 60.0, folded, "{width}: {chunks:?}");
        let settings = window_of(&screen.ctx, "Settings");
        assert_eq!(settings.is_none(), narrow, "{width}");
        let right = settings.map_or(width, |settings| settings.left());
        assert!(
            (right - MARGIN - chunks.right()).abs() < 1.0,
            "{width}: {chunks:?}"
        );
    }
}

/// The only text of `output` that is `wanted`.
fn text_at(output: &egui::FullOutput, wanted: &str) -> Option<Pos2> {
    drawn(output)
        .into_iter()
        .find(|(text, ..)| text.trim() == wanted)
        .map(|(_, at, _)| at)
}

/// Clicks the text `wanted` of `output` and returns what the panel then
/// draws.
fn click_on(
    screen: &mut Screen,
    all: &mut Everything,
    output: &egui::FullOutput,
    wanted: &str,
) -> egui::FullOutput {
    let at = text_at(output, wanted).expect("the text to click") + Vec2::new(4.0, 4.0);
    let history = FrameHistory::default();
    let readings = Readings::new();
    screen.run(
        vec![Event::PointerMoved(at)],
        all,
        &readings,
        &history,
        None,
    );
    screen.run(click_at(at), all, &readings, &history, None);
    screen.settled(all, &readings, &history, None)
}

#[test]
fn under_1000_points_the_two_are_tabs_with_the_metrics_open_at_the_start() {
    let mut all = Everything::new();
    let mut screen = Screen::new(800.0, 960.0);
    let history = FrameHistory::default();
    let output = screen.settled(&mut all, &Readings::new(), &history, None);
    assert!(text_at(&output, "metrics").is_some() && text_at(&output, "work").is_some());
    assert!(text_at(&output, "test:a").is_none(), "no settings yet");

    let output = click_on(&mut screen, &mut all, &output, "settings");
    assert!(text_at(&output, "test:a").is_some(), "the settings");
    assert!(text_at(&output, "work").is_none(), "no rows");

    let output = click_on(&mut screen, &mut all, &output, "metrics");
    assert!(text_at(&output, "work").is_some());
    assert!(text_at(&output, "test:a").is_none());

    // Wide, there are no tabs.
    let mut wide = Screen::new(1000.0, 960.0);
    let output = wide.settled(&mut all, &Readings::new(), &history, None);
    assert!(text_at(&output, "metrics").is_none() && text_at(&output, "settings").is_none());
    assert!(text_at(&output, "work").is_some() && text_at(&output, "test:a").is_some());
}

#[test]
fn the_save_group_and_its_failure_are_under_the_parameters() {
    let mut all = Everything::new();
    let history = FrameHistory::default();
    // Tall enough for every group to be whole.
    let mut screen = Screen::new(1280.0, 2400.0);
    let output = screen.settled(&mut all, &Readings::new(), &history, None);
    // The metrics have a row named `save` too.
    let left = 1280.0 - MARGIN - SETTINGS_WIDTH;
    let texts = places(&output);
    let ys = ["parameters", "test:b", "save", "the disk is full"].map(|wanted| {
        let (_, at) = texts
            .iter()
            .find(|(text, at)| text == wanted && at.x >= left)
            .unwrap_or_else(|| panic!("{wanted}"));
        at.y
    });
    assert!(ys.is_sorted_by(|above, below| above < below), "{ys:?}");
}

#[test]
fn a_failure_is_seen_in_both_tabs_and_a_long_one_leaves_the_rows_on_the_screen() {
    let mut all = Everything::new();
    let history = FrameHistory::default();
    for tab in [Tab::Metrics, Tab::Settings] {
        let mut screen = Screen::new(800.0, 720.0);
        screen.state.tab = tab;
        let output = screen.settled(&mut all, &Readings::new(), &history, None);
        for wanted in ["reloaded", "Shaders", "12:5: expected `;`"] {
            assert!(text_at(&output, wanted).is_some(), "{tab:?}: {wanted}");
        }
    }

    let long: Vec<_> = (0..100).map(|line| format!("line {line}")).collect();
    all.shaders.fail("cube", long.join("\n"));
    for width in [800.0, 1280.0] {
        let mut screen = Screen::new(width, 720.0);
        let output = screen.settled(&mut all, &Readings::new(), &history, None);
        for wanted in ["work", "mix"] {
            let at = text_at(&output, wanted).unwrap_or_else(|| panic!("{wanted} at {width}"));
            assert!(at.y < 700.0, "{wanted}: {at:?}");
        }
        let window = window_of(&screen.ctx, "HIVE debug").unwrap();
        assert!(window.bottom() <= 720.0, "{window:?}");
    }
}

#[test]
fn the_rows_scroll_under_the_graph_which_stays() {
    let mut all = Everything::new();
    let history = FrameHistory::default();
    let readings = Readings::new();
    let mut screen = Screen::new(1280.0, 720.0);
    let before = screen.settled(&mut all, &readings, &history, None);
    let summary = text_at(&before, "FPS: no frame time yet").unwrap();
    let pointer = Pos2::new(100.0, 500.0);
    screen.run(
        vec![Event::PointerMoved(pointer)],
        &mut all,
        &readings,
        &history,
        None,
    );
    let wheel = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: Vec2::new(0.0, -5000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    };
    screen.run(vec![wheel], &mut all, &readings, &history, None);
    // egui spreads a scroll over several frames.
    for _ in 0..60 {
        screen.run(vec![], &mut all, &readings, &history, None);
    }
    let after = screen.settled(&mut all, &readings, &history, None);
    assert_eq!(text_at(&after, "FPS: no frame time yet"), Some(summary));
    // `work` is a row alone, as `frame` is a group of the settings too.
    assert!(text_at(&before, "work").is_some() && text_at(&after, "work").is_none());
}
