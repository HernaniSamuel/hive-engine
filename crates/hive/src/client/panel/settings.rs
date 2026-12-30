//! The settings' side of the panel: the search field, and under it the groups
//! of the engine's settings, the game's parameters and the group `save`, each
//! one a header that folds, open at the start but `sky`, and each field the
//! widget of its kind.
//!
//! A changed value (ADR 0047) has a dot in the gutter at the left of its field
//! and counts in its group's header; the dot, the header's `reset` and the
//! button `reset all` over the groups put it back, and `undo` and `redo` walk
//! through the changes. They only say so, as an [`Action`] that the caller
//! carries out.
//!
//! While the search has text, only the fields whose label or group name holds
//! it are drawn, their groups open, and while `changed` is pressed only the
//! changed ones and the one in use, so that a value passing through its default
//! does not take the field from under the pointer or the keyboard. A field that
//! is not drawn is never written.

use std::time::Duration;

use hive_diagnostics::{Metric, Quality, Settings, SettingsVisitor, Slider};
use hive_render::egui::{self, RichText, pos2, vec2};

use super::super::edits::{Compared, Set};
use super::super::saving::{SaveSettings, SaveStatus};
use super::super::sky::SkySettings;
use super::super::tuning::{Key, Reset, ValueState};
use super::super::values::{BUDGET_MAX_MS, PARAMETERS, Value, budget_label};
use super::{Action, Copied, PanelData, SAVE_ERROR, SavePanel};
use crate::ParamDef;

/// The button in a group's header that puts its values back.
pub(super) const RESET: &str = "reset";

/// The button over the groups that takes back the last change.
pub(super) const UNDO: &str = "undo";

/// The button over the groups that does again the last change taken back.
pub(super) const REDO: &str = "redo";

/// The button over the groups that forgets the set of values not in force.
pub(super) const DROP: &str = "drop";

/// The button over the groups that puts every value back.
pub(super) const RESET_ALL: &str = "reset all";

/// The button that copies the state of the panel as text.
pub(super) const COPY_STATE: &str = "copy state";

/// What that button says for a while after the clipboard took the text.
pub(super) const COPIED: &str = "copied";

/// What it says for a while after the clipboard refused it.
pub(super) const IN_THE_LOG: &str = "in the log";

/// The button that lists only the changed values.
pub(super) const CHANGED: &str = "changed";

/// What marks a changed value.
pub(super) const DOT: &str = "\u{2022}";

/// The width of the gutter at the left of every field, in points (the M18c
/// plan). The settings' window is wider by it.
pub(super) const GUTTER: f32 = 12.0;

/// The width kept at the right of a group's header for its count and `reset`,
/// in points: room for both with two digits, past the longest group's name.
const HEADER_KEPT: f32 = 80.0;

/// What the group `save` says while the game is paused by a fault.
pub(super) const NOT_SAVING: &str = "paused: nothing is being saved";

/// What the search field says while it is empty.
pub(super) const SEARCH_HINT: &str = "search";

/// The button that empties the search field.
pub(super) const CLEAR: &str = "clear";

/// The id of the search field: a fixed one, so that it keeps the focus when
/// what is above it, such as a failed reload, comes or goes.
pub(super) const SEARCH_ID: &str = "settings search";

/// Where egui keeps the fields in use from one run to the next.
const HELD_ID: &str = "settings held";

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

/// Draws the two rows of buttons over the groups: `undo`, `redo`, the sets
/// `A` and `B`, the one in force selected, and `drop`; and `changed`, which
/// lists only the changed values, `reset all` and `copy state`. All are always
/// there, grey when they have nothing to do, so that nothing under them moves.
/// `history` says whether there is a change to undo and one to redo,
/// `compared` which set is in force and whether there is another, and `copied`
/// what `copy state` says it did.
pub(super) fn buttons(
    ui: &mut egui::Ui,
    states: &[ValueState],
    (undo, redo): (bool, bool),
    compared: Compared<'_>,
    (changed_only, copied): (&mut bool, Option<Copied>),
    action: &mut Option<Action>,
) {
    let any = states.iter().any(|value| value.state.is_some());
    ui.horizontal(|ui| {
        if ui.add_enabled(undo, egui::Button::new(UNDO)).clicked() {
            *action = Some(Action::Undo);
        }
        if ui.add_enabled(redo, egui::Button::new(REDO)).clicked() {
            *action = Some(Action::Redo);
        }
        for set in [Set::A, Set::B] {
            let in_force = set == compared.set;
            if ui.selectable_label(in_force, set.name()).clicked() && !in_force {
                *action = Some(Action::Switch);
            }
        }
        let other = compared.other.is_some();
        if ui.add_enabled(other, egui::Button::new(DROP)).clicked() {
            *action = Some(Action::Drop);
        }
    });
    ui.horizontal(|ui| {
        // Still pressable while pressed, to show all again.
        ui.add_enabled_ui(any || *changed_only, |ui| {
            ui.toggle_value(changed_only, CHANGED);
        });
        if ui.add_enabled(any, egui::Button::new(RESET_ALL)).clicked() {
            *action = Some(Action::Reset(Reset::All));
        }
        // Last, so that the change of its text moves nothing.
        let copy = match copied {
            None => COPY_STATE,
            Some(Copied::Clipboard) => COPIED,
            Some(Copied::Log) => IN_THE_LOG,
        };
        if ui.button(copy).clicked() {
            *action = Some(Action::Copy);
        }
    });
}

/// What limits the fields drawn, and the states they are drawn with.
struct Filter<'a> {
    search: Search,
    changed_only: bool,
    states: &'a [ValueState],
    /// The fields in use in the run before (see [`keep`]).
    held: Vec<Key>,
}

impl<'a> Filter<'a> {
    /// Whether some fields may be left out: the groups are then open and have
    /// no `reset`, which would write to fields not seen.
    fn active(&self) -> bool {
        self.changed_only || !self.search.is_empty()
    }

    fn state(&self, key: Key) -> Option<&'a ValueState> {
        self.states.iter().find(|value| value.key == key)
    }

    /// Whether the field `key`, drawn as `text`, is drawn. `all` says that
    /// the search finds its group's name.
    fn shows(&self, all: bool, text: &str, key: Key) -> bool {
        (all || self.search.finds(text))
            && (!self.changed_only
                || self.held.contains(&key)
                || self.state(key).is_some_and(|value| value.state.is_some()))
    }
}

/// Draws the groups that `search` and `changed_only` leave something of (all
/// of them without either): the settings in their order, `parameters`, then
/// `save`, last, so that the message of a failed one pushes nothing.
pub(super) fn show(
    ui: &mut egui::Ui,
    data: &mut PanelData<'_, '_, '_>,
    search: &str,
    changed_only: bool,
    action: &mut Option<Action>,
) {
    let filter = Filter {
        search: Search::new(search),
        changed_only,
        states: data.states,
        // Taken, so that only what `keep` finds in this run is in the next.
        held: ui
            .data_mut(|d| d.remove_temp(egui::Id::unique(HELD_ID)))
            .unwrap_or_default(),
    };
    for group in data.settings.iter_mut() {
        if !has_match(&filter, &mut **group) {
            continue;
        }
        let name = group.name();
        header(ui, name, &filter, action, |ui, action| {
            settings_group(ui, &mut **group, &filter, action);
        });
    }
    let all = filter.search.finds(PARAMETERS);
    let found = |index: usize, def: &ParamDef| filter.shows(all, &def.name, Key::Param(index));
    if data.params.iter().enumerate().any(|(i, def)| found(i, def)) {
        header(ui, PARAMETERS, &filter, action, |ui, action| {
            let params = data.params.iter().zip(data.values.iter_mut()).enumerate();
            for (index, (def, value)) in params {
                if found(index, def) {
                    field(ui, &filter, Key::Param(index), action, |ui| {
                        ui.add(egui::Slider::new(value, def.min..=def.max).text(&def.name));
                    });
                }
            }
        });
    }
    if let Some(save) = &mut data.save
        && has_match(&filter, &mut *save.settings)
    {
        header(ui, SaveSettings::NAME, &filter, action, |ui, action| {
            save_group(ui, save, &filter, action);
        });
    }
}

/// A group under its name, which folds it, with the number of its changed
/// values and `reset` at the right of the header if it has any. While there is
/// a filter it is open whatever was folded: under an id of its own, so that the
/// fold is as it was once the filter is gone.
fn header(
    ui: &mut egui::Ui,
    name: &'static str,
    filter: &Filter<'_>,
    action: &mut Option<Action>,
    body: impl FnOnce(&mut egui::Ui, &mut Option<Action>),
) {
    let filtering = filter.active();
    let response = egui::CollapsingHeader::new(RichText::new(name).strong())
        .id_salt((name, filtering))
        // The sky's 21 sliders would push the rest off the screen.
        .default_open(name != SkySettings::NAME)
        .open(filtering.then_some(true))
        // Indented, the five levels of a quality would not fit the window.
        .show_unindented(ui, |ui| {
            // Widgets are keyed by label (a combo box by its label alone), so
            // the group's name keeps two groups' same label apart.
            ui.push_id(name, |ui| body(ui, action));
        });
    let count = filter
        .states
        .iter()
        .filter(|value| value.key.group() == name && value.state.is_some())
        .count();
    if count == 0 {
        return;
    }
    // Over the header's row, taking no place of its own, so that nothing
    // moves when the first value of the group changes.
    let row = response.header_response.rect;
    let right = ui.max_rect().right();
    let rect = egui::Rect::from_min_max(
        pos2(right - HEADER_KEPT, row.top()),
        pos2(right, row.bottom()),
    );
    let mut at = ui.new_child(
        egui::UiBuilder::new()
            .id_salt((name, RESET))
            .max_rect(rect)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    if !filtering && at.small_button(RESET).clicked() {
        *action = Some(Action::Reset(Reset::Group(name)));
    }
    at.label(count.to_string());
}

/// The field `key` drawn by `add`, behind the gutter that has the dot of a
/// changed one.
fn field(
    ui: &mut egui::Ui,
    filter: &Filter<'_>,
    key: Key,
    action: &mut Option<Action>,
    add: impl FnOnce(&mut egui::Ui),
) {
    let row = ui.horizontal(|ui| {
        gutter(ui, filter.state(key), action);
        add(ui);
    });
    keep(ui, filter, key, row.response.rect);
}

/// Notes that the field `key`, drawn over `row`, is in use: one of its widgets
/// has the keyboard, or a pointer button that went down on it still is. It is
/// then listed in the next run, changed or not.
fn keep(ui: &egui::Ui, filter: &Filter<'_>, key: Key, row: egui::Rect) {
    let focused = ui
        .memory(egui::Memory::focused)
        .and_then(|id| ui.ctx().read_response(id))
        .is_some_and(|widget| row.contains(widget.rect.center()));
    // Where the press was counts only as it happens: rows above may leave the
    // list during a drag, and the held one moves with them.
    let pressed = ui.input(|input| {
        let pointer = &input.pointer;
        pointer.any_down()
            && (filter.held.contains(&key)
                || pointer.any_pressed()
                    && pointer.press_origin().is_some_and(|at| row.contains(at)))
    });
    if focused || pressed {
        ui.data_mut(|d| {
            d.get_temp_mut_or_default::<Vec<Key>>(egui::Id::unique(HELD_ID))
                .push(key);
        });
    }
}

/// The [`GUTTER`] points at the left of a field: a button that puts the value
/// back, if it is changed. Its id is its own, so that the ids of the widgets
/// after it, and so a drag, are the same with and without it.
fn gutter(ui: &mut egui::Ui, value: Option<&ValueState>, action: &mut Option<Action>) {
    // No space after it: the gutter is all the window gives it.
    let spacing = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, 0.0);
    let (_, rect) = ui.allocate_space(vec2(GUTTER, ui.spacing().interact_size.y));
    ui.spacing_mut().item_spacing.x = spacing;
    let Some(value) = value.filter(|value| value.state.is_some()) else {
        return;
    };
    let id = egui::Id::unique((DOT, value.key));
    let response = ui.interact(rect, id, egui::Sense::click());
    let color = if response.hovered() {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().warn_fg_color
    };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        DOT,
        egui::TextStyle::Body.resolve(ui.style()),
        color,
    );
    if response.clicked() {
        *action = Some(Action::Reset(Reset::One(value.key)));
    }
    let default = value.default;
    response.on_hover_ui(|ui| {
        let unit = if matches!(default, Value::Time(_)) {
            " ms"
        } else {
            ""
        };
        ui.label(format!("default: {default}{unit}"));
    });
}

/// Whether `filter` leaves something of `group`: a field, or, without
/// `changed`, the group's name.
fn has_match(filter: &Filter<'_>, group: &mut dyn Settings) -> bool {
    let all = filter.search.finds(group.name());
    if all && !filter.changed_only {
        return true;
    }
    let mut matches = Matches {
        filter,
        group: group.name(),
        all,
        found: false,
    };
    group.visit(&mut matches);
    matches.found
}

/// The widgets of the fields of one group that `filter` leaves.
fn settings_group(
    ui: &mut egui::Ui,
    group: &mut dyn Settings,
    filter: &Filter<'_>,
    action: &mut Option<Action>,
) {
    let name = group.name();
    let mut visitor = PanelVisitor {
        ui,
        filter,
        group: name,
        all: filter.search.finds(name),
        action,
    };
    group.visit(&mut visitor);
}

/// The group `save`: its settings, how the last save went and, for a terrain
/// of another generator, that there may be seams.
fn save_group(
    ui: &mut egui::Ui,
    save: &mut SavePanel<'_, '_>,
    filter: &Filter<'_>,
    action: &mut Option<Action>,
) {
    settings_group(ui, &mut *save.settings, filter, action);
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

/// Finds whether any field is drawn. Writes nothing.
struct Matches<'a> {
    filter: &'a Filter<'a>,
    group: &'static str,
    all: bool,
    found: bool,
}

impl Matches<'_> {
    fn look(&mut self, text: &str, label: &'static str) {
        let key = Key::Field(self.group, label);
        self.found |= self.filter.shows(self.all, text, key);
    }
}

impl SettingsVisitor for Matches<'_> {
    fn toggle(&mut self, label: &'static str, _: &mut bool) {
        self.look(label, label);
    }

    fn quality(&mut self, label: &'static str, _: &mut Quality) {
        self.look(label, label);
    }

    fn choice(&mut self, label: &'static str, _: &'static [&'static str], _: &mut usize) {
        self.look(label, label);
    }

    fn budget(&mut self, metric: Metric, _: &mut Duration) {
        self.look(&budget_label(metric.name()), metric.name());
    }

    fn slider(&mut self, slider: &Slider, _: &mut f32) {
        self.look(slider.label, slider.label);
    }
}

/// Draws each settings field that the filter leaves as the widget of its kind,
/// behind its gutter.
struct PanelVisitor<'a> {
    ui: &'a mut egui::Ui,
    filter: &'a Filter<'a>,
    group: &'static str,
    /// Whether the search finds the group's name, or has no text.
    all: bool,
    action: &'a mut Option<Action>,
}

impl PanelVisitor<'_> {
    /// Draws the field `label`, whose drawn text is `text`, with `add`, if the
    /// filter leaves it.
    fn field(&mut self, text: &str, label: &'static str, add: impl FnOnce(&mut egui::Ui)) {
        let key = Key::Field(self.group, label);
        if self.filter.shows(self.all, text, key) {
            field(self.ui, self.filter, key, self.action, add);
        }
    }
}

impl SettingsVisitor for PanelVisitor<'_> {
    fn toggle(&mut self, label: &'static str, value: &mut bool) {
        self.field(label, label, |ui| {
            ui.checkbox(value, label);
        });
    }

    fn quality(&mut self, label: &'static str, value: &mut Quality) {
        self.field(label, label, |ui| {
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
        self.field(label, label, |ui| {
            // An index out of range shows no option, and `selectable_value`
            // writes only when an option is picked: the value is never
            // rewritten here.
            let current = options.get(*selected).copied().unwrap_or("");
            egui::ComboBox::from_label(label)
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for (index, option) in options.iter().enumerate() {
                        ui.selectable_value(selected, index, *option);
                    }
                });
        });
    }

    fn budget(&mut self, metric: Metric, value: &mut Duration) {
        let text = budget_label(metric.name());
        self.field(&text, metric.name(), |ui| {
            let mut ms = value.as_secs_f64() * 1000.0;
            let before = ms;
            ui.add(
                egui::DragValue::new(&mut ms)
                    .speed(0.05)
                    // The range limits what a drag can reach; a budget set
                    // above it in code stays as it is until the user edits it.
                    .range(0.0..=f64::from(BUDGET_MAX_MS))
                    .clamp_existing_to_range(false)
                    .fixed_decimals(2)
                    .suffix(" ms"),
            );
            ui.label(&text);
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
        self.field(slider.label, slider.label, |ui| {
            // Only an edit writes: a value set in code outside the range stays.
            ui.add(
                egui::Slider::new(value, slider.range.clone())
                    .logarithmic(slider.logarithmic)
                    .clamping(egui::SliderClamping::Edits)
                    .text(slider.label),
            );
        });
    }
}
