//! The settings' side of the panel: the groups of the engine's settings, the
//! game's parameters and the group `save`, each field as the widget of its
//! kind.

use std::borrow::Cow;
use std::time::Duration;

use hive_diagnostics::{Metric, Quality, Settings, SettingsVisitor, Slider};
use hive_render::egui::{self, RichText};

use super::super::drawing::{ChunkSettings, MAX_DEBUG_DRAWING_CHUNKS};
use super::super::saving::{SaveSettings, SaveStatus};
use super::{PanelData, SAVE_ERROR, SavePanel};

/// The button that puts a group's sliders back to their defaults.
pub(super) const RESET: &str = "reset sliders";

/// The name of the group of the game's parameters.
const PARAMETERS_GROUP: &str = "parameters";

/// What the group `save` says while the game is paused by a fault.
pub(super) const NOT_SAVING: &str = "paused: nothing is being saved";

/// Whether there is any group to draw.
pub(super) fn any(data: &PanelData<'_, '_, '_>) -> bool {
    !data.settings.is_empty() || !data.params.is_empty() || data.save.is_some()
}

/// Draws the groups: the settings in their order, `parameters`, then `save`,
/// last, so that the message of a failed one pushes nothing.
pub(super) fn show(ui: &mut egui::Ui, data: &mut PanelData<'_, '_, '_>) {
    for group in data.settings.iter_mut() {
        ui.label(RichText::new(group.name()).strong());
        // Widgets are keyed by label (a combo box by its label alone), so the
        // group's name keeps two groups' same label apart.
        ui.push_id(group.name(), |ui| settings_group(ui, &mut **group));
        if group.name() != ChunkSettings::NAME {
            continue;
        }
        if data.streamed {
            ui.label("streamed world: cubes, naive drawn as greedy");
            ui.label("streamed world: no remesh every frame");
        } else if data.large_world {
            ui.label(format!(
                "over {MAX_DEBUG_DRAWING_CHUNKS} chunks: cubes, naive drawn as greedy"
            ));
        }
    }
    if !data.params.is_empty() {
        ui.label(RichText::new(PARAMETERS_GROUP).strong());
        ui.push_id(PARAMETERS_GROUP, |ui| {
            for (def, value) in data.params.iter().zip(data.values.iter_mut()) {
                ui.add(egui::Slider::new(value, def.min..=def.max).text(&def.name));
            }
        });
    }
    if let Some(save) = &mut data.save {
        save_group(ui, save);
    }
}

/// The widgets of one group's fields, and under them, if it has a slider,
/// `reset sliders`, which writes the default of each of its sliders and
/// nothing else ([`Settings::reset`]).
fn settings_group(ui: &mut egui::Ui, group: &mut dyn Settings) {
    let mut visitor = PanelVisitor { ui, sliders: false };
    group.visit(&mut visitor);
    if visitor.sliders && visitor.ui.button(RESET).clicked() {
        group.reset();
    }
}

/// The group `save`: its settings, how the last save went and, for a terrain
/// of another generator, that there may be seams.
fn save_group(ui: &mut egui::Ui, save: &mut SavePanel<'_, '_>) {
    ui.label(RichText::new(SaveSettings::NAME).strong());
    ui.push_id(SaveSettings::NAME, |ui| {
        settings_group(ui, &mut *save.settings);
    });
    match save.status {
        _ if save.paused => ui.label(RichText::new(NOT_SAVING).color(SAVE_ERROR)),
        None => ui.label("not saved yet"),
        Some(SaveStatus::Saved(ago)) => ui.label(format!("saved {} s ago", ago.as_secs())),
        Some(SaveStatus::Failed(reason)) => ui.label(RichText::new(reason).color(SAVE_ERROR)),
    };
    if let Some(version) = save.generator {
        ui.label(format!(
            "edited with generator {version}: there may be seams"
        ));
    }
}

/// Draws each settings field as the widget of its kind.
struct PanelVisitor<'a> {
    ui: &'a mut egui::Ui,
    /// Whether a slider was drawn: the group then gets the button that resets.
    sliders: bool,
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

    fn slider(&mut self, slider: &Slider, value: &mut f32) {
        self.sliders = true;
        // The mark of a value that no longer follows the game.
        let text = if slider.held {
            Cow::from(format!("{} *", slider.label))
        } else {
            Cow::from(slider.label)
        };
        // Only an edit writes: a value set in code outside the range stays.
        self.ui.add(
            egui::Slider::new(value, slider.range.clone())
                .logarithmic(slider.logarithmic)
                .clamping(egui::SliderClamping::Edits)
                .text(text),
        );
    }
}
