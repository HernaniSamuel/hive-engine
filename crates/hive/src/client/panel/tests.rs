//! The tests of the panel, over the whole of it: they share their helpers.

use std::time::Duration;

use hive_diagnostics::{Instant, Metrics, Quality, SettingsVisitor, Slider};
use hive_platform::IS_WEB;
use hive_render::egui::{Event, PointerButton, Pos2, RawInput, Rect, Shape, Vec2, pos2};

use super::super::drawing::ChunkSettings;
use super::super::edits::{Compared, Set, SetNumbers};
use super::super::history::FrameSettings;
use super::super::map::ChunkMap;
use super::super::readings::{self, HISTORY, Kind, Readings};
use super::super::saving::SaveSettings;
use super::super::tuning::{Key, Reset, Tuning, ValueState};
use super::super::values::{PARAMETERS, Value};
use super::graph::{BACKGROUND, BAR, BUDGET_LINE, MEAN_LINE, PICKED, SMALL_WIDTH};
use super::metrics::{Budgets, NO_NUMBER};
use super::settings::{CHANGED, CLEAR, DOT, GUTTER, NOT_SAVING, RESET, RESET_ALL};
use super::*;
use crate::Setting;
use hive_render::GPU_SCENE;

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
    frame_with_action(ctx, events, data).0
}

/// [`frame`] with what was pressed in it.
fn frame_with_action(
    ctx: &egui::Context,
    events: Vec<Event>,
    data: &mut PanelData<'_, '_, '_>,
) -> (egui::FullOutput, Option<Action>) {
    let mut state = PanelState::default();
    let mut run = |input| {
        let mut action = None;
        let mut output = ctx.run_ui(input, |ui| {
            action = action.or(show(ui.ctx(), &mut state, data));
        });
        // Nothing paints it here; clearing is what egui's debug check asks.
        output.textures_delta.clear();
        (output, action)
    };
    if ctx.cumulative_pass_nr() == 0 {
        run(input(vec![]));
    }
    run(input(events))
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
            map: None,
            settings: &mut [],
            params: &[],
            values: &mut [],
            states: &[],
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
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
            map: None,
            settings: &mut [],
            params: &[],
            values: &mut [],
            states: &[],
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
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
            map: None,
            settings: &mut [],
            params: &[],
            values: &mut [],
            states: &[],
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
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
            map: None,
            settings: &mut [],
            params: &params,
            values: &mut values,
            states: &[],
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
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
            map: None,
            settings: &mut [&mut settings],
            params: &[],
            values: &mut [],
            states: &[],
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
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
            map: None,
            settings: &mut [settings],
            params: &[],
            values: &mut [],
            states: &[],
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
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
    let groups = |ctx: &egui::Context, events, settings: &mut TestSettings| {
        groups_output(ctx, events, &mut [settings])
    };
    let output = groups(&ctx, vec![], &mut settings);
    // The closed box shows the option in force.
    let at = centre_of(&output, "fast");
    groups(&ctx, vec![Event::PointerMoved(at)], &mut settings);
    groups(&ctx, click_at(at), &mut settings);
    // The popup opens on the click and is laid out a frame later.
    groups(&ctx, vec![], &mut settings);
    let output = groups(&ctx, vec![], &mut settings);
    let at = centre_of(&output, "fine");
    groups(&ctx, vec![Event::PointerMoved(at)], &mut settings);
    groups(&ctx, click_at(at), &mut settings);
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
    drawn(&groups_output(ctx, events, groups))
}

/// [`groups_frame`] with the whole output.
fn groups_output(
    ctx: &egui::Context,
    events: Vec<Event>,
    groups: &mut [&mut dyn Settings],
) -> egui::FullOutput {
    groups_acting(ctx, events, groups).0
}

/// [`groups_output`] with what was pressed, the states read before the run as
/// [`DebugPanel`](super::super::debug::DebugPanel) reads them.
fn groups_acting(
    ctx: &egui::Context,
    events: Vec<Event>,
    groups: &mut [&mut dyn Settings],
) -> (egui::FullOutput, Option<Action>) {
    let mut states = Vec::new();
    Tuning::default().read(groups, (&[], &[]), None, &mut states);
    let metrics = Metrics::new();
    frame_with_action(
        ctx,
        events,
        &mut PanelData {
            readings: &read(&metrics),
            map: None,
            settings: groups,
            params: &[],
            values: &mut [],
            states: &states,
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
            tick: Tick(0),
        },
    )
}

/// The middle of the first text `wanted` that `output` drew.
fn centre_of(output: &egui::FullOutput, wanted: &str) -> Pos2 {
    fn find<'a>(shape: &'a Shape, wanted: &str) -> Option<&'a Shape> {
        match shape {
            Shape::Text(text) if text.galley.text() == wanted => Some(shape),
            Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, wanted)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|clipped| find(&clipped.shape, wanted))
        .unwrap_or_else(|| panic!("no {wanted}"))
        .visual_bounding_rect()
        .center()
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

/// Where the widgets of the group `name` start, past the gutter: its header's
/// title is drawn past the icon that folds it.
fn left_of_group(ctx: &egui::Context, texts: &[(String, Pos2, Color32)], name: &str) -> f32 {
    position(texts, name, 0).x - ctx.global_style().spacing.indent + GUTTER
}

/// How many times `wanted` is drawn.
fn count_of(texts: &[(String, Pos2, Color32)], wanted: &str) -> usize {
    texts.iter().filter(|(text, ..)| text == wanted).count()
}

/// A press on the text `wanted`, the `nth`, of a panel of `groups`, and what it
/// asked for.
fn press_on(
    ctx: &egui::Context,
    groups: &mut [&mut dyn Settings],
    wanted: &str,
    nth: usize,
) -> Option<Action> {
    let texts = groups_frame(ctx, vec![], groups);
    let at = position(&texts, wanted, nth) + Vec2::new(3.0, 4.0);
    groups_acting(ctx, vec![Event::PointerMoved(at)], groups);
    groups_acting(ctx, click_at(at), groups).1
}

/// A held value has a dot while the game's moves under it, and no other does.
#[test]
fn a_slider_the_player_holds_has_a_dot_until_it_is_let_go() {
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
    assert!(!has(&texts, DOT), "{texts:?}");
    assert_eq!(settings.values[0].to_bits(), asked.to_bits());

    // The left end of the first rail is 0.
    let at = pos2(
        left_of_group(&ctx, &texts, "audio") + 2.0,
        position(&texts, "echo level", 0).y + 6.0,
    );
    shown(&tuning, &mut settings, vec![Event::PointerMoved(at)]);
    for event in click_at(at) {
        shown(&tuning, &mut settings, vec![event]);
    }
    tuning.ask(Setting::EchoLevel, 1.5);
    let texts = shown(&tuning, &mut settings, vec![]);
    assert_eq!(count_of(&texts, DOT), 1, "{texts:?}");
    let dot = position(&texts, DOT, 0);
    assert!((dot.y - position(&texts, "echo level", 0).y).abs() < 6.0);
    assert!(
        dot.x < left_of_group(&ctx, &texts, "audio"),
        "in the gutter"
    );
    assert_eq!(settings.values[0].to_bits(), 0.0_f32.to_bits());

    let key = Key::Field("audio", "echo level");
    let pressed = press_on(&ctx, &mut [&mut tuning.over(&mut settings)], DOT, 0);
    assert_eq!(pressed, Some(Action::Reset(Reset::One(key))));
}

#[test]
fn a_dot_a_header_and_reset_all_ask_for_one_value_a_group_and_all_of_them() {
    let ctx = egui::Context::default();
    let mut first = SliderSettings::new("first", &["near", "far"]);
    let mut second = SliderSettings::new("second", &["low"]);
    let texts = groups_frame(&ctx, vec![], &mut [&mut first, &mut second]);
    assert!(!has(&texts, DOT) && !has(&texts, RESET), "{texts:?}");
    assert!(has(&texts, RESET_ALL) && has(&texts, CHANGED), "{texts:?}");
    // Grey with nothing changed: it asks for nothing.
    let pressed = press_on(&ctx, &mut [&mut first, &mut second], RESET_ALL, 0);
    assert_eq!(pressed, None);

    first.values = [1.0, 9.0];
    let texts = groups_frame(&ctx, vec![], &mut [&mut first, &mut second]);
    assert_eq!(count_of(&texts, DOT), 2, "{texts:?}");
    assert_eq!(
        count_of(&texts, RESET),
        1,
        "one group has changes: {texts:?}"
    );
    assert!(has(&texts, "2"), "{texts:?}");
    let header = position(&texts, "first", 0);
    assert!((position(&texts, RESET, 0).y - header.y).abs() < 6.0);
    assert!(position(&texts, RESET, 0).x > position(&texts, "2", 0).x);

    let groups: &mut [&mut dyn Settings] = &mut [&mut first, &mut second];
    assert_eq!(
        press_on(&ctx, groups, DOT, 1),
        Some(Action::Reset(Reset::One(Key::Field("first", "far"))))
    );
    assert_eq!(
        press_on(&ctx, groups, RESET, 0),
        Some(Action::Reset(Reset::Group("first")))
    );
    assert_eq!(
        press_on(&ctx, groups, RESET_ALL, 0),
        Some(Action::Reset(Reset::All))
    );
    // The panel itself writes nothing.
    assert_eq!(bits(first.values), bits([1.0, 9.0]));
}

#[test]
fn a_slider_dragged_stays_dragged_when_its_dot_appears() {
    let ctx = egui::Context::default();
    let mut settings = SliderSettings::new("echo", &["near", "far"]);
    let texts = groups_frame(&ctx, vec![], &mut [&mut settings]);
    let left = left_of_group(&ctx, &texts, "echo");
    let y = position(&texts, "near", 0).y + 6.0;
    let width = ctx.global_style().spacing.slider_width;
    let run = |events, settings: &mut SliderSettings| groups_frame(&ctx, events, &mut [settings]);
    let start = pos2(left + width / 2.0, y);
    run(vec![Event::PointerMoved(start)], &mut settings);
    run(
        vec![Event::PointerButton {
            pos: start,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
        &mut settings,
    );
    run(
        vec![Event::PointerMoved(pos2(left + width * 0.75, y))],
        &mut settings,
    );
    let texts = run(vec![], &mut settings);
    assert_eq!(count_of(&texts, DOT), 1, "{texts:?}");
    let before = settings.values[0];
    run(
        vec![Event::PointerMoved(pos2(left + 2.0, y))],
        &mut settings,
    );
    assert!(
        settings.values[0] < before,
        "{} {before}",
        settings.values[0]
    );
    assert_eq!(settings.values[0].to_bits(), 0.0_f32.to_bits());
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
        left_of_group(&ctx, &texts, "echo") + 2.0,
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
        left_of_group(&ctx, &texts, "filter") + width / 2.0,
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
                map: None,
                settings: &mut [first, second],
                params: &[],
                values: &mut [],
                states: &[],
                history: (false, false),
                compared: Compared::default(),
                tick_rate: TickRate::DEFAULT,
                shader_errors: &[],
                texture_errors: &[],
                game: None,
                save: None,
                tick: Tick(0),
            },
        ))
    };
    let texts = run(vec![], &mut first, &mut second);
    // The first group's closed box shows `fast`.
    let button = position(&texts, "fast", 0) + Vec2::new(4.0, 4.0);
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
            map: None,
            settings: &mut [&mut over],
            params: &[],
            values: &mut [],
            states: &[],
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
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
            map: None,
            settings: &mut [&mut within],
            params: &[],
            values: &mut [],
            states: &[],
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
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

/// What one graph drew: its area, its bars from left to right with their
/// colors, and the heights of the lines of the mean and of the budget.
#[derive(Debug, PartialEq)]
struct Graph {
    area: Rect,
    bars: Vec<(Rect, Color32)>,
    mean: Option<f32>,
    budget: Option<f32>,
}

/// The graphs drawn, each one mesh of rectangles whose first is its background.
fn graphs(output: &egui::FullOutput) -> Vec<Graph> {
    fn walk(shape: &Shape, out: &mut Vec<Graph>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, out)),
            Shape::Mesh(mesh) if mesh.vertices.first().is_some_and(|v| v.color == BACKGROUND) => {
                let mut rects = mesh.vertices.chunks_exact(4).map(|corners| {
                    let mut rect = Rect::NOTHING;
                    for corner in corners {
                        rect.extend_with(corner.pos);
                    }
                    (rect, corners[0].color)
                });
                let (area, _) = rects.next().expect("a background");
                let mut graph = Graph {
                    area,
                    bars: Vec::new(),
                    mean: None,
                    budget: None,
                };
                for (rect, color) in rects {
                    match color {
                        MEAN_LINE => graph.mean = Some(rect.center().y),
                        BUDGET_LINE => graph.budget = Some(rect.center().y),
                        _ => graph.bars.push((rect, color)),
                    }
                }
                out.push(graph);
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in &output.shapes {
        walk(&clipped.shape, &mut out);
    }
    out
}

/// The large graph, the only one wider than a row's.
fn large(output: &egui::FullOutput) -> Graph {
    let mut large: Vec<_> = graphs(output)
        .into_iter()
        .filter(|graph| graph.area.width() > SMALL_WIDTH + 1.0)
        .collect();
    assert_eq!(large.len(), 1, "one large graph");
    large.remove(0)
}

/// The small graph beside the row named `name`.
fn small(output: &egui::FullOutput, name: &str) -> Graph {
    let at = text_at(output, name).unwrap_or_else(|| panic!("{name}"));
    graphs(output)
        .into_iter()
        .find(|graph| {
            graph.area.width() <= SMALL_WIDTH + 1.0 && (graph.area.top() - at.y).abs() < 6.0
        })
        .unwrap_or_else(|| panic!("no graph beside {name}"))
}

/// A loop's metrics and the rows that take them, a frame at a time.
struct Live {
    start: Instant,
    frames: u64,
    metrics: Metrics,
    readings: Readings,
}

impl Live {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            frames: 0,
            metrics: Metrics::new(),
            readings: Readings::empty(),
        }
    }

    /// Takes one frame with the timings `record`, in microseconds, and reads
    /// the numbers.
    fn take(&mut self, record: &[(Metric, u64)]) {
        for &(metric, time) in record {
            self.metrics.record(metric, Duration::from_micros(time));
        }
        let now = self.start + Duration::from_millis(self.frames);
        self.metrics.end_frame(now);
        self.readings.take(now, &self.metrics);
        self.readings.refresh(&self.metrics);
        self.frames += 1;
    }

    /// Takes frames up to `count`: frame n took n tenths of a millisecond
    /// (which `frame` says one frame later), `sim` n hundredths and the GPU's
    /// scene 2 ms, but `render` is recorded in even frames alone.
    fn run_to(&mut self, count: u64) {
        while self.frames < count {
            let n = self.frames;
            let mut record = vec![(SIM, n * 10), (GPU_SCENE, 2000)];
            if let Some(before) = n.checked_sub(1) {
                record.push((FRAME, before * 100));
            }
            if n.is_multiple_of(2) {
                record.push((RENDER, 1000));
            }
            self.take(&record);
        }
    }
}

/// Readings whose `metric` had `times`, in microseconds, one a frame. `frame`
/// gets an empty frame first, so that its times are those of frames 0 on.
fn history_of(metric: Metric, times: &[u64]) -> Readings {
    let mut live = Live::new();
    if metric == FRAME {
        live.take(&[]);
    }
    for &time in times {
        live.take(&[(metric, time)]);
    }
    live.readings
}

/// The panel with `readings` and `settings`, the large graph being of `chosen`.
fn panel_of(
    readings: &Readings,
    chosen: Metric,
    settings: &mut [&mut dyn Settings],
) -> egui::FullOutput {
    let ctx = egui::Context::default();
    // A window fading in would tint the shapes.
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    let mut state = PanelState::default();
    state.metrics.chosen = (chosen, Kind::Timing);
    let mut data = PanelData {
        readings,
        map: None,
        settings,
        params: &[],
        values: &mut [],
        states: &[],
        history: (false, false),
        compared: Compared::default(),
        tick_rate: TickRate::DEFAULT,
        shader_errors: &[],
        texture_errors: &[],
        game: None,
        save: None,
        tick: Tick(0),
    };
    let mut run = || {
        let mut output = ctx.run_ui(input(vec![]), |ui| {
            show(ui.ctx(), &mut state, &mut data);
        });
        output.textures_delta.clear();
        output
    };
    run();
    run()
}

/// How far up the graph `y` is, from 0 at the bottom to 1 at the top.
fn height_of(graph: &Graph, y: f32) -> f32 {
    (graph.area.bottom() - y) / graph.area.height()
}

fn assert_near(got: f32, wanted: f32) {
    assert!((got - wanted).abs() < 1e-2, "{got}, not {wanted}");
}

#[test]
fn a_bar_is_red_when_over_the_budget_by_more_than_a_millisecond() {
    let readings = history_of(FRAME, &[8_350, 17_700, 17_701, 100_000]);
    let mut settings = FrameSettings::default();
    let graph = large(&panel_of(&readings, FRAME, &mut [&mut settings]));
    let colors: Vec<_> = graph.bars.iter().map(|&(_, color)| color).collect();
    assert_eq!(colors, [BAR, BAR, OVER_BUDGET, OVER_BUDGET]);
    // A quarter of the scale, and one above it, cut at the top.
    assert_near(height_of(&graph, graph.bars[0].0.top()), 0.25);
    assert_near(height_of(&graph, graph.bars[3].0.top()), 1.0);
    // One beside the other, the newest before the column of the frame that
    // `frame` has not measured yet.
    let column = graph.area.width() / HISTORY as f32;
    assert_near(graph.bars[3].0.right(), graph.area.right() - column);
    assert_near(graph.bars[2].0.right(), graph.bars[3].0.left());
    assert_near(graph.bars[3].0.width(), column);
}

#[test]
fn a_full_history_fills_the_graph_and_gaps_have_no_bar() {
    let times = [5_000; HISTORY + 3];
    let full = large(&panel_of(&history_of(SIM, &times), SIM, &mut []));
    assert_eq!(full.bars.len(), HISTORY);
    assert_near(full.bars[0].0.left(), full.area.left());
    assert_near(full.bars[HISTORY - 1].0.right(), full.area.right());

    let mut live = Live::new();
    for record in [true, false, true] {
        live.take(if record { &[(SIM, 1_000)] } else { &[] });
    }
    let gaps = large(&panel_of(&live.readings, SIM, &mut []));
    let column = gaps.area.width() / HISTORY as f32;
    let lefts: Vec<_> = gaps
        .bars
        .iter()
        .map(|(bar, _)| ((bar.left() - gaps.area.left()) / column).round())
        .collect();
    assert_eq!(lefts, [237.0, 239.0]);
}

#[test]
fn the_lines_are_the_mean_of_the_last_second_and_the_budget() {
    let readings = history_of(FRAME, &[30_000]);
    // The budget, the line's height and the color of a 30 ms bar.
    for (budget, height, color) in [
        (16_700, 0.5, OVER_BUDGET),
        (8_350, 0.25, OVER_BUDGET),
        (31_000, 31.0 / 33.4, BAR),
        // Above the scale, which then grows to hold it.
        (50_000, 1.0, BAR),
    ] {
        let mut settings = OneBudget(FRAME, Duration::from_micros(budget));
        let graph = large(&panel_of(&readings, FRAME, &mut [&mut settings]));
        assert_near(height_of(&graph, graph.budget.expect("a line")), height);
        assert_eq!(graph.bars[0].1, color, "{budget} us");
        // The mean of the one frame time, 30 ms, over the same scale.
        let scale = (budget as f32 / 1000.0).max(33.4);
        assert_near(height_of(&graph, graph.mean.expect("a mean")), 30.0 / scale);
    }
}

#[test]
fn without_a_frame_budget_there_is_no_line_and_no_red_bar() {
    let readings = history_of(FRAME, &[100_000]);
    let mut other = test_settings();
    let graph = large(&panel_of(&readings, FRAME, &mut [&mut other]));
    assert_eq!(graph.budget, None);
    assert_eq!(graph.bars[0].1, BAR);
}

#[test]
fn the_large_graph_is_as_high_as_the_next_step_of_the_scale_and_says_it() {
    // 1.5 ms of `sim` reaches 3/4 of a graph 2 ms high.
    let output = panel_of(&history_of(SIM, &[1_500]), SIM, &mut []);
    assert!(has(&drawn(&output), "sim, up to 2 ms"));
    let graph = large(&output);
    assert_near(height_of(&graph, graph.bars[0].0.top()), 0.75);
    assert_eq!(graph.budget, None);
}

#[test]
fn a_row_has_a_bar_per_four_frames_the_largest_of_them() {
    let mut live = Live::new();
    // Frames 0..3 are one bar, 4..6 the next, not full yet.
    for time in [100, 700, 200, 300, 400, 500] {
        live.take(&[(SIM, time)]);
    }
    let graph = small(&panel_of(&live.readings, FRAME, &mut []), "sim");
    let heights: Vec<_> = graph
        .bars
        .iter()
        .map(|(bar, _)| height_of(&graph, bar.top()))
        .collect();
    // 0.7 and 0.5 ms on a graph 1 ms high.
    assert_eq!(heights.len(), 2);
    assert_near(heights[0], 0.7);
    assert_near(heights[1], 0.5);
    assert_near(graph.bars[1].0.right(), graph.area.right());
    assert_near(graph.bars[0].0.right(), graph.bars[1].0.left());

    // Two frames later the first group is where it was, as tall.
    live.take(&[(SIM, 100)]);
    live.take(&[(SIM, 100)]);
    let next = small(&panel_of(&live.readings, FRAME, &mut []), "sim");
    assert_eq!(next.bars.len(), 2);
    assert_near(next.bars[0].0.left(), graph.bars[0].0.left());
    assert_near(next.bars[0].0.top(), graph.bars[0].0.top());
}

#[test]
fn the_frame_group_budgets_the_frame_at_16_7_ms() {
    let mut settings = FrameSettings::default();
    let mut budgets = Budgets::default();
    settings.visit(&mut budgets);
    assert_eq!(settings.name(), "frame");
    assert_eq!(budgets.0, [(FRAME, Duration::from_micros(16_700))]);
}

/// Moves the pointer to `at` and clicks there, with `live`'s rows on the panel
/// and the simulation at `tick`; returns what the panel then draws.
fn click(
    screen: &mut Screen,
    all: &mut Everything,
    live: &Live,
    at: Pos2,
    tick: u64,
) -> egui::FullOutput {
    let readings = &live.readings;
    screen.run_at(
        vec![Event::PointerMoved(at)],
        all,
        readings,
        None,
        Tick(tick),
    );
    screen.run_at(click_at(at), all, readings, None, Tick(tick));
    screen.run_at(vec![], all, readings, None, Tick(tick));
    screen.run_at(vec![], all, readings, None, Tick(tick))
}

/// Presses at `at`, without letting go, with `live`'s rows on the panel.
fn press(screen: &mut Screen, all: &mut Everything, live: &Live, at: Pos2) -> egui::FullOutput {
    let readings = &live.readings;
    let mut down = click_at(at);
    down.pop();
    screen.run(down, all, readings, None);
    screen.run(vec![], all, readings, None)
}

/// The middle of the column of the large graph, `column` from the left.
fn column_of(output: &egui::FullOutput, column: usize) -> Pos2 {
    let area = large(output).area;
    let width = area.width() / HISTORY as f32;
    pos2(area.left() + (column as f32 + 0.5) * width, area.center().y)
}

/// The worst value `wanted`, on the line `worst`.
fn worst_at(output: &egui::FullOutput, wanted: &str) -> Pos2 {
    let line = text_at(output, "worst").expect("the worst line");
    let (_, at, _) = drawn(output)
        .into_iter()
        .find(|(text, at, _)| text.trim() == wanted && (at.y - line.y).abs() < 6.0)
        .unwrap_or_else(|| panic!("{wanted} is not among the worst"));
    at + Vec2::new(4.0, 4.0)
}

#[test]
fn a_click_on_a_row_shows_its_metric_large() {
    let mut all = Everything::new();
    let mut live = Live::new();
    live.run_to(20);
    let mut screen = Screen::new(1280.0, 720.0);
    let output = screen.settled(&mut all, &live.readings, None);
    assert!(text_at(&output, "frame, up to 33.4 ms").is_some());

    // On the name, and on the small graph of another.
    let at = text_at(&output, "sim").unwrap() + Vec2::new(4.0, 4.0);
    let output = click(&mut screen, &mut all, &live, at, 7);
    assert_eq!(screen.state.metrics.chosen, (SIM, Kind::Timing));
    assert!(
        text_at(&output, "sim, up to 0.2 ms").is_some(),
        "{:?}",
        drawn(&output)
    );
    // Frame 19 took 0.19 ms of `sim`.
    assert_eq!(large(&output).bars.len(), 20);

    let at = small(&output, "render").area.center();
    click(&mut screen, &mut all, &live, at, 7);
    assert_eq!(screen.state.metrics.chosen, (RENDER, Kind::Timing));
    assert!(!screen.state.metrics.frozen, "a row does not freeze");
}

#[test]
fn a_press_picks_the_frame_that_was_under_the_pointer_not_the_live_one() {
    let mut live = Live::new();
    live.run_to(100);
    let mut all = Everything::new();
    let mut screen = Screen::new(1280.0, 720.0);
    let before = screen.settled(&mut all, &live.readings, None);
    let pointer = column_of(&before, 200);
    screen.run(
        vec![Event::PointerMoved(pointer)],
        &mut all,
        &live.readings,
        None,
    );

    // The live history moves on by 60 frames before the press is seen.
    live.run_to(160);
    let after = press(&mut screen, &mut all, &live, pointer);
    // Of 100 frames, column 200 was frame 60; now it would be frame 120.
    assert_eq!(screen.state.metrics.picked, Some(60));
    assert!(screen.state.metrics.frozen);
    let wanted = "39 frames before the last: frame 6.000 ms";
    assert!(text_at(&after, wanted).is_some(), "{:?}", drawn(&after));
    let bars = large(&after).bars;
    let picked: Vec<_> = bars.iter().filter(|&&(_, color)| color == PICKED).collect();
    assert_eq!(picked.len(), 1);
    assert_near(picked[0].0.center().x, pointer.x);
}

#[test]
fn a_press_on_a_worst_value_picks_the_frame_it_stood_for() {
    let mut live = Live::new();
    live.run_to(100);
    let mut all = Everything::new();
    let mut screen = Screen::new(1280.0, 720.0);
    let before = screen.settled(&mut all, &live.readings, None);
    // Frame 98 is the longest measured: the newest is not yet.
    let pointer = worst_at(&before, "9.800");
    screen.run(
        vec![Event::PointerMoved(pointer)],
        &mut all,
        &live.readings,
        None,
    );

    live.run_to(160);
    let after = press(&mut screen, &mut all, &live, pointer);
    assert_eq!(screen.state.metrics.picked, Some(98));
    let wanted = "1 frames before the last: frame 9.800 ms";
    assert!(text_at(&after, wanted).is_some(), "{:?}", drawn(&after));
}

#[test]
fn a_press_on_the_gpus_bars_or_worst_picks_no_frame() {
    let mut live = Live::new();
    live.run_to(100);
    let mut all = Everything::new();
    let mut screen = Screen::new(1280.0, 720.0);
    screen.state.metrics.chosen = (GPU_SCENE, Kind::Timing);
    let output = screen.settled(&mut all, &live.readings, None);
    for pointer in [column_of(&output, 200), worst_at(&output, "2.000")] {
        screen.run(
            vec![Event::PointerMoved(pointer)],
            &mut all,
            &live.readings,
            None,
        );
        press(&mut screen, &mut all, &live, pointer);
        assert!(!screen.state.metrics.frozen, "{pointer:?}");
        assert_eq!(screen.state.metrics.picked, None);
        screen.run(vec![], &mut all, &live.readings, None);
    }
}

#[test]
fn a_picked_frame_is_not_highlighted_on_a_gpu_graph() {
    let mut live = Live::new();
    live.run_to(100);
    let mut all = Everything::new();
    let mut screen = Screen::new(1280.0, 720.0);
    screen.state.metrics.frozen = true;
    screen.state.metrics.picked = Some(60);
    // Frame 60 has a bar in both graphs; the GPU's is not of that frame.
    for (chosen, highlighted) in [(SIM, 1), (GPU_SCENE, 0)] {
        screen.state.metrics.chosen = (chosen, Kind::Timing);
        let output = screen.settled(&mut all, &live.readings, None);
        let bars = large(&output).bars;
        assert_eq!(bars.len(), 100);
        let picked = bars.iter().filter(|&&(_, color)| color == PICKED).count();
        assert_eq!(picked, highlighted, "{chosen:?}");
    }
}

#[test]
fn a_picked_frames_values_are_in_the_columns_with_a_dash_where_it_has_none() {
    let mut live = Live::new();
    live.run_to(100);
    let mut all = Everything::new();
    let mut screen = Screen::new(1280.0, 720.0);
    let before = screen.settled(&mut all, &live.readings, None);
    assert!(text_at(&before, "picked").is_none());
    // Where each text of the metrics' window stands, but for the button, which
    // says another word once frozen.
    let at = |output: &egui::FullOutput| {
        places(output)
            .into_iter()
            .filter(|(text, at)| at.x < 340.0 && text != "freeze" && text != "resume")
            .map(|(_, at)| at)
            .collect::<Vec<_>>()
    };
    let areas = |output: &egui::FullOutput| {
        graphs(output)
            .iter()
            .map(|graph| graph.area)
            .collect::<Vec<_>>()
    };
    // Frame 61: odd, so `render` is not recorded in it.
    let pointer = column_of(&before, 201);
    screen.run(
        vec![Event::PointerMoved(pointer)],
        &mut all,
        &live.readings,
        None,
    );
    press(&mut screen, &mut all, &live, pointer);
    // Once more: a grid sizes its columns from the run before.
    let after = screen.run(vec![], &mut all, &live.readings, None);
    assert!(text_at(&after, "picked").is_some() && text_at(&after, "mean/last").is_none());
    assert_eq!(at(&after), at(&before), "a pick moved a text");
    assert_eq!(areas(&after), areas(&before), "a pick moved a graph");
    // In the metrics' window: the settings have a group `frame` too.
    let beside = |name: &str| {
        let (_, at, _) = drawn(&after)
            .into_iter()
            .find(|(text, at, _)| text.trim_end() == name && at.x < 340.0)
            .unwrap_or_else(|| panic!("{name}"));
        let mut cells: Vec<_> = drawn(&after)
            .into_iter()
            .filter(|(_, other, _)| (other.y - at.y).abs() < 0.5 && other.x > at.x)
            .filter(|(_, other, _)| other.x < 340.0)
            .collect();
        cells.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
        cells
            .into_iter()
            .map(|(text, ..)| text.trim().to_owned())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
    };
    assert_eq!(beside("frame"), ["6.100"]);
    assert_eq!(beside("sim"), ["0.610"]);
    assert_eq!(beside("render"), [NO_NUMBER]);
    // The GPU's times are of no known frame.
    assert_eq!(beside("  scene"), [NO_NUMBER]);
}

#[test]
fn what_is_frozen_stays_while_the_live_data_changes_until_resumed() {
    let mut live = Live::new();
    live.run_to(50);
    let mut all = Everything::new();
    let maps = [ChunkMap::empty(3), ChunkMap::empty(10)];
    let mut screen = Screen::new(1280.0, 2400.0);
    let run = |screen: &mut Screen, all: &mut Everything, live: &Live, map: usize, tick: u64| {
        let map = Some(&maps[map]);
        screen.run_at(vec![], all, &live.readings, map, Tick(tick));
        screen.run_at(vec![], all, &live.readings, map, Tick(tick))
    };
    // The metrics' texts, the graphs and the map.
    let shown = |screen: &Screen, output: &egui::FullOutput| {
        let texts: Vec<_> = places(output)
            .into_iter()
            .filter(|(text, at)| at.x < 340.0 && text != "freeze" && text != "resume")
            .filter(|(text, _)| !text.starts_with("frozen") && !text.starts_with("press"))
            .collect();
        let map = window_of(&screen.ctx, "Chunks").expect("the map");
        (texts, graphs(output), map)
    };
    let output = run(&mut screen, &mut all, &live, 0, 7);
    let at = text_at(&output, "freeze").unwrap() + Vec2::new(4.0, 4.0);
    screen.run_at(
        vec![Event::PointerMoved(at)],
        &mut all,
        &live.readings,
        Some(&maps[0]),
        Tick(7),
    );
    screen.run_at(
        click_at(at),
        &mut all,
        &live.readings,
        Some(&maps[0]),
        Tick(7),
    );
    assert!(screen.state.metrics.frozen);
    let output = run(&mut screen, &mut all, &live, 0, 7);
    let frozen = shown(&screen, &output);

    live.run_to(300);
    let output = run(&mut screen, &mut all, &live, 1, 999);
    assert_eq!(shown(&screen, &output), frozen);
    assert!(text_at(&output, "tick 7 at 30 Hz").is_some());
    assert!(text_at(&output, "resume").is_some() && text_at(&output, "test:a").is_some());

    let at = text_at(&output, "resume").unwrap() + Vec2::new(4.0, 4.0);
    screen.run_at(
        vec![Event::PointerMoved(at)],
        &mut all,
        &live.readings,
        Some(&maps[1]),
        Tick(999),
    );
    screen.run_at(
        click_at(at),
        &mut all,
        &live.readings,
        Some(&maps[1]),
        Tick(999),
    );
    assert!(!screen.state.metrics.frozen);
    let output = run(&mut screen, &mut all, &live, 1, 999);
    let resumed = shown(&screen, &output);
    assert_ne!(resumed.0, frozen.0, "numbers");
    assert_ne!(resumed.1, frozen.1, "graphs");
    assert_ne!(resumed.2, frozen.2, "the map");
    assert!(text_at(&output, "tick 999 at 30 Hz").is_some());
}

#[test]
fn a_second_press_picks_from_the_same_copy_and_resume_drops_the_pick() {
    let mut live = Live::new();
    live.run_to(100);
    let mut all = Everything::new();
    let mut screen = Screen::new(1280.0, 720.0);
    let before = screen.settled(&mut all, &live.readings, None);
    let (first, second) = (column_of(&before, 200), column_of(&before, 220));
    for (pointer, number) in [(first, 60), (second, 80)] {
        screen.run(
            vec![Event::PointerMoved(pointer)],
            &mut all,
            &live.readings,
            None,
        );
        press(&mut screen, &mut all, &live, pointer);
        assert_eq!(screen.state.metrics.picked, Some(number));
        let mut up = click_at(pointer);
        up.remove(0);
        screen.run(up, &mut all, &live.readings, None);
        // The live history moves on; the copy does not.
        live.run_to(160);
    }

    let output = screen.run(vec![], &mut all, &live.readings, None);
    let at = text_at(&output, "resume").unwrap() + Vec2::new(4.0, 4.0);
    click(&mut screen, &mut all, &live, at, 7);
    assert!(!screen.state.metrics.frozen);
    assert_eq!(screen.state.metrics.picked, None);
}

#[test]
fn a_picked_gauge_shows_its_value_without_decimals() {
    let mut live = Live::new();
    for count in [1234, 5678] {
        live.metrics.gauge(SIM_TICKS, count);
        live.take(&[]);
    }
    let mut all = Everything::new();
    let mut screen = Screen::new(1280.0, 720.0);
    screen.state.metrics.chosen = (SIM_TICKS, Kind::Gauge);
    let before = screen.settled(&mut all, &live.readings, None);
    let pointer = column_of(&before, HISTORY - 2);
    screen.run(
        vec![Event::PointerMoved(pointer)],
        &mut all,
        &live.readings,
        None,
    );
    let after = press(&mut screen, &mut all, &live, pointer);
    assert_eq!(screen.state.metrics.picked, Some(0));
    let cells: Vec<_> = drawn(&after)
        .into_iter()
        .filter(|(text, at, _)| text.trim().starts_with("1234") && at.x < 340.0)
        .map(|(text, ..)| text.trim().to_owned())
        .collect();
    // The row's cell; the worst buttons hold the values of both frames.
    assert!(
        cells.len() >= 2 && cells.iter().all(|text| text == "1234"),
        "{cells:?}"
    );
}

#[test]
fn a_graph_out_of_view_makes_no_mesh() {
    let readings = every_row(Duration::from_micros(7), 1, 0, 0);
    let mut all = Everything::new();
    let height = 400.0;
    let mut screen = Screen::new(1280.0, height);
    let output = screen.settled(&mut all, &readings, None);
    let graphs = graphs(&output);
    assert!(graphs.len() > 1, "the large graph and the rows in view");
    assert!(graphs.len() < 20, "{} graphs", graphs.len());
    assert!(graphs.iter().all(|graph| graph.area.top() < height));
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
        let mut data = PanelData {
            readings: &read(&metrics),
            map: None,
            settings: &mut [],
            params: &params,
            values: &mut values,
            states: &[],
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
            tick: Tick(0),
        };
        let mut output = ctx.run_ui(input, |ui| {
            show(ui.ctx(), &mut state, &mut data);
        });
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
                map: None,
                settings: &mut [settings],
                params: &[],
                values: &mut [],
                states: &[],
                history: (false, false),
                compared: Compared::default(),
                tick_rate: TickRate::DEFAULT,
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
                    map: None,
                    settings: &mut [&mut settings],
                    params: &[],
                    values: &mut [],
                    states: &[],
                    history: (false, false),
                    compared: Compared::default(),
                    tick_rate: TickRate::DEFAULT,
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
            map: None,
            settings: &mut [],
            params: &[],
            values: &mut [],
            states: &[],
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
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
            map: None,
            settings: &mut [],
            params: &[],
            values: &mut [],
            states: &[],
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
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
            map: None,
            settings: &mut [],
            params: &[],
            values: &mut [],
            states: &[],
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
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

    /// Runs the panel once on `events`, with `all`, the rows `readings` (the
    /// tick 7) and the map of a world with view distance 16, the
    /// sandbox's largest, if `map` is given.
    fn run(
        &mut self,
        events: Vec<Event>,
        all: &mut Everything,
        readings: &Readings,
        map: Option<&ChunkMap>,
    ) -> egui::FullOutput {
        self.run_at(events, all, readings, map, Tick(7))
    }

    /// [`run`](Self::run) with the simulation at `tick`.
    fn run_at(
        &mut self,
        events: Vec<Event>,
        all: &mut Everything,
        readings: &Readings,
        map: Option<&ChunkMap>,
        tick: Tick,
    ) -> egui::FullOutput {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events,
            ..RawInput::default()
        };
        let mut data = PanelData {
            readings,
            map,
            settings: &mut [&mut all.settings, &mut all.chunks, &mut all.frame],
            params: &all.params,
            values: &mut all.values,
            states: &[],
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
            shader_errors: all.shaders.as_slice(),
            texture_errors: &[],
            game: Some(&all.game),
            save: Some(SavePanel {
                settings: &mut all.save,
                status: Some(&all.status),
                generator: None,
                paused: false,
            }),
            tick,
        };
        let state = &mut self.state;
        let mut output = self.ctx.run_ui(input, |ui| {
            show(ui.ctx(), state, &mut data);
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
        map: Option<&ChunkMap>,
    ) -> egui::FullOutput {
        for _ in 0..2 {
            self.run(vec![], all, readings, map);
        }
        self.run(vec![], all, readings, map)
    }
}

/// Every row of the engine's, with `value` (and `count` for a gauge) once, and
/// then only every other row, those at `phase`, with twice as much: the
/// others are idle. `more` frames of those rows follow, so that the graphs
/// differ too.
fn every_row(value: Duration, count: u64, phase: usize, more: u32) -> Readings {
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
    readings.take(start, &metrics);
    for frame in 0..=more {
        for (index, &(metric, kind)) in rows() {
            if index % 2 != phase {
                continue;
            }
            match kind {
                Kind::Timing => metrics.record(metric, value * 2),
                Kind::Gauge => metrics.gauge(metric, count * 2),
            }
        }
        let now = start + Duration::from_secs(2) + Duration::from_millis(frame.into());
        metrics.end_frame(now);
        readings.take(now, &metrics);
    }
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
    // graphs.
    let first = every_row(Duration::from_micros(7), 1, 0, 0);
    let second = every_row(Duration::from_millis(450), 1_000_000, 1, 250);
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
        let before = screen.settled(&mut all, &first, None);
        let after = screen.settled(&mut all, &second, None);
        let (before_texts, after_texts) = (places(&before), places(&after));
        assert_eq!(before_texts.len(), after_texts.len(), "{width} {tab:?}");
        for ((old, old_at), (new, new_at)) in before_texts.iter().zip(&after_texts) {
            assert_eq!(old_at, new_at, "{width} {tab:?}: {old} then {new}");
        }
        // The graphs stand where they did, with other bars.
        let areas = |output: &egui::FullOutput| {
            graphs(output)
                .iter()
                .map(|graph| graph.area)
                .collect::<Vec<_>>()
        };
        assert_eq!(areas(&before), areas(&after), "{width} {tab:?}");
        if tab == Tab::Metrics {
            assert!(areas(&before).len() > 30, "a graph a row");
            assert_ne!(graphs(&before), graphs(&after));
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
    screen.settled(&mut all, &Readings::new(), Some(&map));
    let [metrics, settings, chunks] =
        ["HIVE debug", "Settings", "Chunks"].map(|title| window_of(&screen.ctx, title).unwrap());
    // The middle, over the whole height: the 200 points of the M18b plan,
    // of which the gutter of the settings' window (the M18c plan) moved the
    // map into half as many.
    for window in [metrics, settings, chunks] {
        assert!(
            window.right() <= 540.0 || window.left() >= 740.0 - GUTTER / 2.0,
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
        screen.settled(&mut all, &Readings::new(), Some(&map));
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

/// Where the text `wanted` of `output` is, all of it.
fn text_rect(output: &egui::FullOutput, wanted: &str) -> Option<Rect> {
    fn find(shape: &Shape, wanted: &str) -> Option<Rect> {
        match shape {
            Shape::Text(text) if text.galley.text() == wanted => {
                Some(text.galley.rect.translate(text.pos.to_vec2()))
            }
            Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, wanted)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|clipped| find(&clipped.shape, wanted))
}

#[test]
fn the_maps_title_is_whole_beside_the_other_windows_folded_and_unfolded() {
    let map = ChunkMap::empty(16 + 2);
    let readings = Readings::new();
    // The owner's window, the width of `panel`, one that starts folded and a
    // narrow one.
    for (width, height) in [
        (1920.0, 1027.0),
        (1280.0, 720.0),
        (1100.0, 720.0),
        (800.0, 720.0),
    ] {
        let mut all = Everything::new();
        let mut screen = Screen::new(width, height);
        let mut output = screen.settled(&mut all, &readings, Some(&map));
        let mut open = width >= MAP_FOLDED_UNDER;
        // As it starts, after a click on its title and after another.
        for clicks in 0..3 {
            let at = format!("{width} points after {clicks} clicks");
            let window = window_of(&screen.ctx, "Chunks").unwrap();
            assert_eq!(window.height() > 300.0, open, "{at}: {window:?}");
            let title = text_rect(&output, "Chunks").expect("the title");
            assert!(window.contains_rect(title), "{at}: {title:?} in {window:?}");
            let others = ["HIVE debug", "Settings"].map(|title| window_of(&screen.ctx, title));
            for other in others.into_iter().flatten() {
                assert!(!window.intersects(other), "{at}: {window:?} on {other:?}");
            }
            let right = others[1].map_or(width, |settings| settings.left());
            assert!(
                (right - MARGIN - window.right()).abs() < 1.0,
                "{at}: {window:?}"
            );

            let on_title = title.center();
            screen.run(
                vec![Event::PointerMoved(on_title)],
                &mut all,
                &readings,
                Some(&map),
            );
            screen.run(click_at(on_title), &mut all, &readings, Some(&map));
            // Away, so that the next run draws no hover.
            screen.run(vec![Event::PointerGone], &mut all, &readings, Some(&map));
            output = screen.settled(&mut all, &readings, Some(&map));
            open = !open;
        }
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
    let readings = Readings::new();
    screen.run(vec![Event::PointerMoved(at)], all, &readings, None);
    screen.run(click_at(at), all, &readings, None);
    screen.settled(all, &readings, None)
}

#[test]
fn under_1000_points_the_two_are_tabs_with_the_metrics_open_at_the_start() {
    let mut all = Everything::new();
    let mut screen = Screen::new(800.0, 960.0);
    let output = screen.settled(&mut all, &Readings::new(), None);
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
    let output = wide.settled(&mut all, &Readings::new(), None);
    assert!(text_at(&output, "metrics").is_none() && text_at(&output, "settings").is_none());
    assert!(text_at(&output, "work").is_some() && text_at(&output, "test:a").is_some());
}

#[test]
fn the_save_group_and_its_failure_are_under_the_parameters() {
    let mut all = Everything::new();
    // Tall enough for every group to be whole.
    let mut screen = Screen::new(1280.0, 2400.0);
    let output = screen.settled(&mut all, &Readings::new(), None);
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
    for tab in [Tab::Metrics, Tab::Settings] {
        let mut screen = Screen::new(800.0, 720.0);
        screen.state.tab = tab;
        let output = screen.settled(&mut all, &Readings::new(), None);
        for wanted in ["reloaded", "Shaders", "12:5: expected `;`"] {
            assert!(text_at(&output, wanted).is_some(), "{tab:?}: {wanted}");
        }
    }

    let long: Vec<_> = (0..100).map(|line| format!("line {line}")).collect();
    all.shaders.fail("cube", long.join("\n"));
    for width in [800.0, 1280.0] {
        let mut screen = Screen::new(width, 720.0);
        let output = screen.settled(&mut all, &Readings::new(), None);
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
    let readings = Readings::new();
    let mut screen = Screen::new(1280.0, 720.0);
    let before = screen.settled(&mut all, &readings, None);
    let summary = text_at(&before, "FPS: no frame time yet").unwrap();
    let pointer = Pos2::new(100.0, 500.0);
    screen.run(
        vec![Event::PointerMoved(pointer)],
        &mut all,
        &readings,
        None,
    );
    let wheel = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: Vec2::new(0.0, -5000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    };
    screen.run(vec![wheel], &mut all, &readings, None);
    // egui spreads a scroll over several frames.
    for _ in 0..60 {
        screen.run(vec![], &mut all, &readings, None);
    }
    let after = screen.settled(&mut all, &readings, None);
    assert_eq!(text_at(&after, "FPS: no frame time yet"), Some(summary));
    // `work` is a row alone, as `frame` is a group of the settings too.
    assert!(text_at(&before, "work").is_some() && text_at(&after, "work").is_none());
}

/// What the settings' column of a wide screen says, trimmed.
fn settings_column(output: &egui::FullOutput) -> Vec<String> {
    let left = SEARCH_WIDTH - MARGIN - SETTINGS_WIDTH;
    places(output)
        .into_iter()
        .filter(|(_, at)| at.x >= left)
        .map(|(text, _)| text)
        .collect()
}

/// The width of the screen of the tests of the search.
const SEARCH_WIDTH: f32 = 1280.0;

/// The settings' column of a screen tall enough for every group, with
/// `search` typed.
fn searched(screen: &mut Screen, all: &mut Everything, search: &str) -> Vec<String> {
    search.clone_into(&mut screen.state.search);
    settings_column(&screen.settled(all, &Readings::new(), None))
}

/// Which of `wanted` the column says.
fn says<'a>(column: &[String], wanted: &[&'a str]) -> Vec<&'a str> {
    wanted
        .iter()
        .copied()
        .filter(|wanted| column.iter().any(|text| text == wanted))
        .collect()
}

/// Every group's name and every field's text of [`Everything`].
const FIELDS: [&str; 14] = [
    "shadows",
    "enabled",
    "detail",
    "mode",
    "render.shadows budget",
    "chunks",
    "drawing",
    "remesh every frame",
    "frame",
    "frame budget",
    "parameters",
    "test:a",
    "test:b",
    "save",
];

#[test]
fn a_search_keeps_the_fields_whose_label_or_group_holds_it_whatever_the_case() {
    let mut all = Everything::new();
    let mut screen = Screen::new(SEARCH_WIDTH, 2400.0);
    assert_eq!(says(&searched(&mut screen, &mut all, ""), &FIELDS), FIELDS);
    for (search, wanted) in [
        // A label, in capitals.
        ("ENAB", &["shadows", "enabled"][..]),
        // A group's name shows all of its fields.
        (
            "Shadows",
            &[
                "shadows",
                "enabled",
                "detail",
                "mode",
                "render.shadows budget",
            ][..],
        ),
        // The text drawn of a budget.
        ("frame budget", &["frame", "frame budget"][..]),
        ("test:B", &["parameters", "test:b"][..]),
        ("parameters", &["parameters", "test:a", "test:b"][..]),
        ("interval", &["save"][..]),
        ("nothing has this", &[][..]),
    ] {
        let column = searched(&mut screen, &mut all, search);
        assert_eq!(says(&column, &FIELDS), wanted, "{search}: {column:?}");
    }
}

#[test]
fn the_line_of_save_shows_whenever_its_group_does() {
    const FAILED: &str = "the disk is full";
    let mut all = Everything::new();
    let mut screen = Screen::new(SEARCH_WIDTH, 2400.0);
    for (search, wanted) in [("interval", &[FAILED][..]), ("enabled", &[][..])] {
        let column = searched(&mut screen, &mut all, search);
        assert_eq!(says(&column, &[FAILED]), wanted, "{search}");
    }
}

#[test]
fn a_hidden_field_is_never_written() {
    let ctx = egui::Context::default();
    let mut settings = SliderSettings::new("echo", &["near", "far"]);
    settings.values = [1.0, 9.0];
    let mut state = PanelState {
        search: "far".to_owned(),
        ..PanelState::default()
    };
    let mut run = |events: Vec<Event>, settings: &mut SliderSettings| {
        let readings = Readings::empty();
        let mut data = PanelData {
            readings: &readings,
            map: None,
            settings: &mut [settings],
            params: &[],
            values: &mut [],
            states: &[],
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
            tick: Tick(0),
        };
        let mut output = ctx.run_ui(input(events), |ui| {
            show(ui.ctx(), &mut state, &mut data);
        });
        output.textures_delta.clear();
        drawn(&output)
    };
    run(vec![], &mut settings);
    let texts = run(vec![], &mut settings);
    assert!(has(&texts, "far") && !has(&texts, "near"), "{texts:?}");
    assert!(!has(&texts, "on"), "the toggle is hidden too");
    // The one slider left stands where the hidden one did: its rail's left
    // end writes it, and only it.
    let at = pos2(
        left_of_group(&ctx, &texts, "echo") + 2.0,
        // The first `far` is what the search field holds.
        position(&texts, "far", 1).y + 6.0,
    );
    run(vec![Event::PointerMoved(at)], &mut settings);
    for event in click_at(at) {
        run(vec![event], &mut settings);
    }
    assert_eq!(bits(settings.values), bits([1.0, 0.0]));
    assert!(settings.toggle);
}

#[test]
fn a_folded_group_keeps_its_values_and_opens_while_a_search_finds_it() {
    let mut all = Everything::new();
    all.settings.mode = 1;
    let mut screen = Screen::new(SEARCH_WIDTH, 2400.0);
    let output = screen.settled(&mut all, &Readings::new(), None);
    let folded = click_on(&mut screen, &mut all, &output, "shadows");
    let fields = ["shadows", "enabled", "mode", "chunks", "drawing"];
    let folded_shows = ["shadows", "chunks", "drawing"];
    assert_eq!(says(&settings_column(&folded), &fields), folded_shows);
    assert!(all.settings.enabled && all.settings.mode == 1);
    assert_eq!(all.settings.budget, Duration::from_millis(2));

    let column = searched(&mut screen, &mut all, "enab");
    assert_eq!(says(&column, &fields), ["shadows", "enabled"]);
    // Emptied, the group is folded as it was.
    let column = searched(&mut screen, &mut all, "");
    assert_eq!(says(&column, &fields), folded_shows);
}

#[test]
fn the_button_beside_the_search_empties_it() {
    let mut all = Everything::new();
    let mut screen = Screen::new(SEARCH_WIDTH, 2400.0);
    screen.state.search = "enab".to_owned();
    let output = screen.settled(&mut all, &Readings::new(), None);
    assert!(text_at(&output, "test:a").is_none());
    let output = click_on(&mut screen, &mut all, &output, CLEAR);
    assert!(screen.state.search.is_empty());
    assert!(text_at(&output, "test:a").is_some());
}

/// The states of a panel where the `changed` of `keys` are changed, and every
/// other key listed is not.
fn states_of(keys: &[Key], changed: &[Key]) -> Vec<ValueState> {
    keys.iter()
        .map(|&key| ValueState {
            key,
            state: changed.contains(&key).then_some(Value::Number(1.0)),
            default: Value::Number(0.0),
        })
        .collect()
}

/// Every value [`Everything`] draws.
fn everything_keys() -> Vec<Key> {
    let field = Key::Field;
    vec![
        field("shadows", "enabled"),
        field("shadows", "detail"),
        field("shadows", "mode"),
        field("shadows", "render.shadows"),
        field("chunks", "drawing"),
        field("chunks", "remesh every frame"),
        field("frame", "frame"),
        Key::Param(0),
        Key::Param(1),
        field("save", "interval (s)"),
    ]
}

/// One run of a panel of `all` with `states`, on a screen tall enough for
/// every group, its window laid out by the runs before.
fn with_states(
    state: &mut PanelState,
    all: &mut Everything,
    states: &[ValueState],
) -> Vec<(String, Pos2, Color32)> {
    let ctx = egui::Context::default();
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    let readings = Readings::new();
    let mut texts = Vec::new();
    for _ in 0..3 {
        let mut data = PanelData {
            readings: &readings,
            map: None,
            settings: &mut [&mut all.settings, &mut all.chunks, &mut all.frame],
            params: &all.params,
            values: &mut all.values,
            states,
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: Some(SavePanel {
                settings: &mut all.save,
                status: None,
                generator: None,
                paused: false,
            }),
            tick: Tick(0),
        };
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 2400.0))),
            ..RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            show(ui.ctx(), state, &mut data);
        });
        output.textures_delta.clear();
        texts = drawn(&output);
    }
    texts
}

#[test]
fn no_widget_moves_when_values_become_changed() {
    let mut all = Everything::new();
    let keys = everything_keys();
    let none = states_of(&keys, &[]);
    let every = states_of(&keys, &keys);
    let mut state = PanelState::default();
    let before = with_states(&mut state, &mut all, &none);
    let after = with_states(&mut state, &mut all, &every);
    assert_eq!(count_of(&before, DOT), 0, "{before:?}");
    assert_eq!(count_of(&after, DOT), keys.len(), "{after:?}");
    // Five groups with a change, each with its `reset`.
    assert_eq!(count_of(&after, RESET), 5, "{after:?}");
    for (text, at, _) in &before {
        assert!(
            after.iter().any(|(t, p, _)| t == text && p == at),
            "{text} moved from {at:?}: {after:?}"
        );
    }
}

#[test]
fn changed_lists_the_changed_values_and_no_others() {
    let mut all = Everything::new();
    let keys = everything_keys();
    let changed = [
        Key::Field("shadows", "detail"),
        Key::Field("frame", "frame"),
        Key::Param(1),
    ];
    let states = states_of(&keys, &changed);
    let mut state = PanelState {
        changed_only: true,
        ..PanelState::default()
    };
    let mut texts = with_states(&mut state, &mut all, &states);
    // The settings' window alone: the metrics have rows of the same names.
    texts.retain(|(_, at, _)| at.x > 1280.0 - MARGIN - SETTINGS_WIDTH);
    for drawn in ["shadows", "detail", "frame", "test:b", PARAMETERS, DOT] {
        assert!(has(&texts, drawn), "{drawn}: {texts:?}");
    }
    for hidden in [
        "enabled",
        "mode",
        "render.shadows budget",
        "chunks",
        "drawing",
        "test:a",
        "save",
        "interval (s)",
    ] {
        assert!(!has(&texts, hidden), "{hidden}: {texts:?}");
    }
    assert_eq!(count_of(&texts, DOT), 3, "{texts:?}");
    // The counts stay; a filtered group has no `reset`, `reset all` does.
    assert!(has(&texts, "1") && !has(&texts, RESET), "{texts:?}");
    assert!(has(&texts, RESET_ALL), "{texts:?}");
}

#[test]
fn a_search_keeps_the_counts_and_has_no_group_reset() {
    let mut all = Everything::new();
    let keys = everything_keys();
    let states = states_of(&keys, &[Key::Field("shadows", "enabled")]);
    let mut state = PanelState {
        search: "detail".to_owned(),
        ..PanelState::default()
    };
    let texts = with_states(&mut state, &mut all, &states);
    // The changed field is not drawn, its group's count is.
    assert!(!has(&texts, DOT) && has(&texts, "1"), "{texts:?}");
    assert!(!has(&texts, RESET), "{texts:?}");
}

#[test]
fn the_button_changed_is_pressed_and_released() {
    let ctx = egui::Context::default();
    let mut settings = SliderSettings::new("echo", &["near", "far"]);
    settings.values = [1.0, 7.5];
    let mut state = PanelState::default();
    let mut run = |events: Vec<Event>| {
        let mut states = Vec::new();
        Tuning::default().read(&mut [&mut settings], (&[], &[]), None, &mut states);
        let readings = Readings::empty();
        let mut data = PanelData {
            readings: &readings,
            map: None,
            settings: &mut [&mut settings],
            params: &[],
            values: &mut [],
            states: &states,
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
            tick: Tick(0),
        };
        let mut output = ctx.run_ui(input(events), |ui| {
            show(ui.ctx(), &mut state, &mut data);
        });
        output.textures_delta.clear();
        drawn(&output)
    };
    run(vec![]);
    let texts = run(vec![]);
    assert!(has(&texts, "near") && has(&texts, "far"), "{texts:?}");
    for shown in [false, true] {
        let texts = run(vec![]);
        let at = position(&texts, CHANGED, 0) + Vec2::new(3.0, 4.0);
        run(vec![Event::PointerMoved(at)]);
        run(click_at(at));
        let texts = run(vec![]);
        assert!(has(&texts, "near"), "{texts:?}");
        assert_eq!(has(&texts, "far"), shown, "{texts:?}");
    }
}

/// A panel with `changed` pressed, over one group of settings and the
/// parameters `values` of `params`, run a frame at a time.
struct ChangedOnly {
    ctx: egui::Context,
    state: PanelState,
    settings: SliderSettings,
    params: Vec<ParamDef>,
    values: Vec<f32>,
}

impl ChangedOnly {
    fn new(settings: SliderSettings, params: Vec<ParamDef>, values: Vec<f32>) -> Self {
        Self {
            ctx: egui::Context::default(),
            state: PanelState {
                changed_only: true,
                ..PanelState::default()
            },
            settings,
            params,
            values,
        }
    }

    fn run(&mut self, events: Vec<Event>) -> Vec<(String, Pos2, Color32)> {
        let mut states = Vec::new();
        Tuning::default().read(
            &mut [&mut self.settings],
            (&self.params, &self.values),
            None,
            &mut states,
        );
        let metrics = Metrics::new();
        let mut data = PanelData {
            readings: &read(&metrics),
            map: None,
            settings: &mut [&mut self.settings],
            params: &self.params,
            values: &mut self.values,
            states: &states,
            history: (false, false),
            compared: Compared::default(),
            tick_rate: TickRate::DEFAULT,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
            tick: Tick(0),
        };
        let mut output = self.ctx.run_ui(input(events), |ui| {
            show(ui.ctx(), &mut self.state, &mut data);
        });
        output.textures_delta.clear();
        drawn(&output)
    }
}

fn button_at(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn under_changed_a_field_dragged_through_its_default_stays_until_let_go() {
    let param = ParamDef {
        min: 0.0,
        default: 0.0,
        max: 10.0,
        ..def("test:a")
    };
    let mut panel = ChangedOnly::new(
        SliderSettings::new("echo", &["near"]),
        vec![param],
        vec![5.0],
    );
    panel.run(vec![]);
    let texts = panel.run(vec![]);
    let left = left_of_group(&panel.ctx, &texts, PARAMETERS);
    let y = position(&texts, "test:a", 0).y + 6.0;
    let width = panel.ctx.global_style().spacing.slider_width;
    let start = pos2(left + width / 2.0, y);
    let at_default = pos2(left + 2.0, y);
    panel.run(vec![Event::PointerMoved(start)]);
    panel.run(vec![button_at(start, true)]);
    panel.run(vec![Event::PointerMoved(at_default)]);
    assert_eq!(panel.values[0].to_bits(), 0.0_f32.to_bits());
    for _ in 0..3 {
        let texts = panel.run(vec![]);
        assert!(has(&texts, "test:a") && !has(&texts, DOT), "{texts:?}");
    }
    panel.run(vec![Event::PointerMoved(start)]);
    assert!(panel.values[0] > 0.0, "the drag goes on");

    panel.run(vec![Event::PointerMoved(at_default)]);
    panel.run(vec![button_at(at_default, false)]);
    let texts = panel.run(vec![]);
    assert!(!has(&texts, "test:a"), "{texts:?}");
}

#[test]
fn under_changed_a_value_typed_through_its_default_stays_until_the_box_is_left() {
    let mut settings = SliderSettings::new("echo", &["near"]);
    settings.values[0] = 7.5;
    let mut panel = ChangedOnly::new(settings, Vec::new(), Vec::new());
    panel.run(vec![]);
    let texts = panel.run(vec![]);
    let at = position(&texts, "7.5", 0) + Vec2::new(3.0, 4.0);
    panel.run(vec![Event::PointerMoved(at)]);
    panel.run(click_at(at));
    panel.run(vec![]);
    for key in ["2", ".", "5"] {
        panel.run(vec![Event::Text(key.to_owned())]);
    }
    assert_eq!(panel.settings.values[0].to_bits(), 2.5_f32.to_bits());
    let mut texts = Vec::new();
    for _ in 0..3 {
        texts = panel.run(vec![]);
    }
    // Its group, with no changed value left, is still there with it.
    assert!(has(&texts, "echo") && has(&texts, "near"), "{texts:?}");
    panel.run(vec![Event::Text("5".to_owned())]);
    assert_eq!(panel.settings.values[0].to_bits(), 2.55_f32.to_bits());

    let enter = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    panel.run(vec![enter(egui::Key::Backspace)]);
    panel.run(vec![enter(egui::Key::Enter)]);
    panel.run(vec![]);
    let texts = panel.run(vec![]);
    assert_eq!(panel.settings.values[0].to_bits(), 2.5_f32.to_bits());
    assert!(!has(&texts, "near") && !has(&texts, "echo"), "{texts:?}");
}

/// The texts of the panel on `readings` with `compared`.
fn compared_texts(readings: &Readings, compared: Compared<'_>) -> Vec<(String, Pos2, Color32)> {
    let ctx = egui::Context::default();
    drawn(&frame(
        &ctx,
        vec![],
        &mut PanelData {
            readings,
            map: None,
            settings: &mut [],
            params: &[],
            values: &mut [],
            states: &[],
            history: (false, false),
            compared,
            tick_rate: TickRate::DEFAULT,
            shader_errors: &[],
            texture_errors: &[],
            game: None,
            save: None,
            tick: Tick(0),
        },
    ))
}

#[test]
fn the_other_set_stands_where_max_does_and_drop_gives_max_back() {
    let (kept, live) = (
        history_of(SIM, &[7_000]),
        // `ui` has no number in the other set.
        history_of(SIM, &[1_000, 3_000]),
    );
    let mut live = live;
    let mut metrics = Metrics::new();
    metrics.record(SIM, Duration::from_millis(1));
    metrics.record(UI, Duration::from_millis(5));
    metrics.end_frame(Instant::now());
    live.refresh(&metrics);
    let numbers = SetNumbers::of(&kept);

    let alone = compared_texts(&live, Compared::default());
    let compared = compared_texts(
        &live,
        Compared {
            set: Set::B,
            other: Some(&numbers),
        },
    );

    // The head, then the numbers of `sim` and of `ui` in that column.
    let head = position(&alone, &format!("{:>7}", "max"), 0);
    let at_head = |texts: &[(String, Pos2, Color32)]| {
        texts
            .iter()
            .find(|(_, at, _)| *at == head)
            .map(|(text, ..)| text.trim().to_owned())
    };
    assert_eq!(at_head(&alone).as_deref(), Some("max"));
    assert_eq!(at_head(&compared).as_deref(), Some("A"));
    let column = |texts: &[(String, Pos2, Color32)], name: &str| {
        let row = position(texts, name, 0).y;
        texts
            .iter()
            .find(|(_, at, _)| (at.x - head.x).abs() < 0.5 && (at.y - row).abs() < 0.5)
            .map(|(text, ..)| text.trim().to_owned())
            .expect("a number")
    };
    assert_eq!(column(&compared, "sim"), "7.000");
    assert_eq!(column(&compared, "ui"), NO_NUMBER);
    assert_eq!(column(&alone, "ui"), "5.000");

    // Every metric's name and its first number are where they were.
    for name in ["sim", "ui"] {
        assert_eq!(position(&alone, name, 0), position(&compared, name, 0));
    }
}
