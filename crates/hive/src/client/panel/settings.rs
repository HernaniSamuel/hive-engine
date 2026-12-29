//! The settings' side of the panel: the search field, and under it the groups
//! of the engine's settings, the game's parameters and the group `save`, each
//! one a header that folds and each field the widget of its kind.
//!
//! While the search has text, only the fields whose label or group name holds
//! it are drawn, their groups open. A field that is not drawn is never written.

use std::borrow::Cow;
use std::time::Duration;

use hive_diagnostics::{Metric, Quality, Settings, SettingsVisitor, Slider};
use hive_render::egui::{self, RichText};

use super::super::drawing::{ChunkSettings, MAX_DEBUG_DRAWING_CHUNKS};
use super::super::saving::{SaveSettings, SaveStatus};
use super::{PanelData, SAVE_ERROR, SavePanel};
use crate::ParamDef;

/// The button that puts a group's sliders back to their defaults.
pub(super) const RESET: &str = "reset sliders";

/// The name of the group of the game's parameters.
const PARAMETERS_GROUP: &str = "parameters";

/// What the group `save` says while the game is paused by a fault.
pub(super) const NOT_SAVING: &str = "paused: nothing is being saved";

/// What the search field says while it is empty.
pub(super) const SEARCH_HINT: &str = "search";

/// The button that empties the search field.
pub(super) const CLEAR: &str = "clear";

/// The id of the search field: a fixed one, so that it keeps the focus when
/// what is above it, such as a failed reload, comes or goes.
const SEARCH_ID: &str = "settings search";

/// What is searched for: the text of the field, whatever its case.
struct Search(String);

impl Search {
    fn new(text: &str) -> Self {
        Self(text.to_lowercase())
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether `text` holds what is searched for; every text holds nothing.
    fn finds(&self, text: &str) -> bool {
        self.0.is_empty() || text.to_lowercase().contains(&self.0)
    }
}

/// Whether there is any group to draw.
pub(super) fn any(data: &PanelData<'_, '_, '_>) -> bool {
    !data.settings.is_empty() || !data.params.is_empty() || data.save.is_some()
}

/// Draws the search field, which stays over the groups, and the button that
/// empties it.
pub(super) fn search_field(ui: &mut egui::Ui, search: &mut String) {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(CLEAR).clicked() {
                search.clear();
            }
            ui.add(
                egui::TextEdit::singleline(search)
                    .id(egui::Id::unique(SEARCH_ID))
                    .hint_text(SEARCH_HINT)
                    .desired_width(f32::INFINITY),
            );
        });
    });
}

/// Draws the groups that `search` finds something in (all of them while it is
/// empty): the settings in their order, `parameters`, then `save`, last, so
/// that the message of a failed one pushes nothing.
pub(super) fn show(ui: &mut egui::Ui, data: &mut PanelData<'_, '_, '_>, search: &str) {
    let search = Search::new(search);
    for group in data.settings.iter_mut() {
        if !has_match(&search, &mut **group) {
            continue;
        }
        let name = group.name();
        header(ui, name, &search, |ui| {
            settings_group(ui, &mut **group, &search);
            if name != ChunkSettings::NAME {
                return;
            }
            if data.streamed {
                ui.label("streamed world: cubes, naive drawn as greedy");
                ui.label("streamed world: no remesh every frame");
            } else if data.large_world {
                ui.label(format!(
                    "over {MAX_DEBUG_DRAWING_CHUNKS} chunks: cubes, naive drawn as greedy"
                ));
            }
        });
    }
    let all = search.finds(PARAMETERS_GROUP);
    let found = |def: &ParamDef| all || search.finds(&def.name);
    if data.params.iter().any(found) {
        header(ui, PARAMETERS_GROUP, &search, |ui| {
            for (def, value) in data.params.iter().zip(data.values.iter_mut()) {
                if found(def) {
                    ui.add(egui::Slider::new(value, def.min..=def.max).text(&def.name));
                }
            }
        });
    }
    if let Some(save) = &mut data.save
        && has_match(&search, &mut *save.settings)
    {
        header(ui, SaveSettings::NAME, &search, |ui| {
            save_group(ui, save, &search);
        });
    }
}

/// A group under its name, which folds it. While there is a search it is open
/// whatever was folded: under an id of its own, so that the fold is as it was
/// once the search is emptied.
fn header(ui: &mut egui::Ui, name: &str, search: &Search, body: impl FnOnce(&mut egui::Ui)) {
    let searching = !search.is_empty();
    egui::CollapsingHeader::new(RichText::new(name).strong())
        .id_salt((name, searching))
        .default_open(true)
        .open(searching.then_some(true))
        // Indented, the five levels of a quality would not fit the window.
        .show_unindented(ui, |ui| {
            // Widgets are keyed by label (a combo box by its label alone), so
            // the group's name keeps two groups' same label apart.
            ui.push_id(name, body);
        });
}

/// Whether `search` finds the name of `group` or the label of one of its
/// fields.
fn has_match(search: &Search, group: &mut dyn Settings) -> bool {
    if search.finds(group.name()) {
        return true;
    }
    let mut matches = Matches {
        search,
        found: false,
    };
    group.visit(&mut matches);
    matches.found
}

/// The widgets of the fields of one group that `search` finds, and under them,
/// if it has a slider and there is no search, `reset sliders`, which writes
/// the default of each of its sliders and nothing else ([`Settings::reset`]).
/// With a search it would write to sliders that are not seen.
fn settings_group(ui: &mut egui::Ui, group: &mut dyn Settings, search: &Search) {
    let mut visitor = PanelVisitor {
        ui,
        search,
        all: search.finds(group.name()),
        sliders: false,
    };
    group.visit(&mut visitor);
    if visitor.sliders && search.is_empty() && visitor.ui.button(RESET).clicked() {
        group.reset();
    }
}

/// The group `save`: its settings, how the last save went and, for a terrain
/// of another generator, that there may be seams.
fn save_group(ui: &mut egui::Ui, save: &mut SavePanel<'_, '_>, search: &Search) {
    settings_group(ui, &mut *save.settings, search);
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

/// The text of a budget's field.
fn budget_label(metric: Metric) -> String {
    format!("{} budget", metric.name())
}

/// The text of a slider, with the mark of a value that no longer follows the
/// game.
fn slider_text(slider: &Slider) -> Cow<'static, str> {
    if slider.held {
        Cow::from(format!("{} *", slider.label))
    } else {
        Cow::from(slider.label)
    }
}

/// Finds whether any field's drawn text is searched for. Writes nothing.
struct Matches<'a> {
    search: &'a Search,
    found: bool,
}

impl Matches<'_> {
    fn look(&mut self, text: &str) {
        self.found |= self.search.finds(text);
    }
}

impl SettingsVisitor for Matches<'_> {
    fn toggle(&mut self, label: &'static str, _: &mut bool) {
        self.look(label);
    }

    fn quality(&mut self, label: &'static str, _: &mut Quality) {
        self.look(label);
    }

    fn choice(&mut self, label: &'static str, _: &'static [&'static str], _: &mut usize) {
        self.look(label);
    }

    fn budget(&mut self, metric: Metric, _: &mut Duration) {
        self.look(&budget_label(metric));
    }

    fn slider(&mut self, slider: &Slider, _: &mut f32) {
        self.look(&slider_text(slider));
    }
}

/// Draws each settings field that is searched for as the widget of its kind.
struct PanelVisitor<'a> {
    ui: &'a mut egui::Ui,
    search: &'a Search,
    /// Whether every field of the group is drawn: its name is searched for,
    /// or nothing is.
    all: bool,
    /// Whether a slider was drawn: the group then gets the button that resets.
    sliders: bool,
}

impl PanelVisitor<'_> {
    fn shows(&self, text: &str) -> bool {
        self.all || self.search.finds(text)
    }
}

impl SettingsVisitor for PanelVisitor<'_> {
    fn toggle(&mut self, label: &'static str, value: &mut bool) {
        if self.shows(label) {
            self.ui.checkbox(value, label);
        }
    }

    fn quality(&mut self, label: &'static str, value: &mut Quality) {
        if !self.shows(label) {
            return;
        }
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
        if !self.shows(label) {
            return;
        }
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
        let text = budget_label(metric);
        if !self.shows(&text) {
            return;
        }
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
            ui.label(text);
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
        let text = slider_text(slider);
        if !self.shows(&text) {
            return;
        }
        self.sliders = true;
        // Only an edit writes: a value set in code outside the range stays.
        self.ui.add(
            egui::Slider::new(value, slider.range.clone())
                .logarithmic(slider.logarithmic)
                .clamping(egui::SliderClamping::Edits)
                .text(text),
        );
    }
}
