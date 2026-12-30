//! The values of the engine's settings in the window and in screenshots: what
//! the game asks for and, over it, what the player holds (ADR 0038).
//!
//! The crates' settings structs know neither: [`Tuning::over`] wraps one in a
//! [`Layered`], itself a [`Settings`], that lays both over its sliders as they
//! are visited. The panel is given those, and [`Tuning::settle`] visits them
//! when there is no panel.
//!
//! The settings of the sky are not those of the latest tick but glided between
//! it and the one before (ADR 0048), as [`Tuning::follow`] says.
//!
//! It is also the one place that knows which values are changed (ADR 0047):
//! [`Tuning::read`] gives the state and the default of each, [`Tuning::reset`]
//! puts some back, [`Tuning::write`] writes one state by name (undo and redo)
//! and [`Tuning::set`] writes the values given at the start by name. The last
//! three write to the structs themselves.

use std::cell::Cell;
use std::time::Duration;

use hive_audio::AudioSettings;
use hive_diagnostics::{Metric, Quality, Settings, SettingsVisitor, Slider};
use hive_render::RenderSettings;

use super::bodies::PhysicsSettings;
use super::drawing::ChunkSettings;
use super::history::FrameSettings;
use super::jobs::JobSettings;
use super::saving::SaveSettings;
use super::sky::SkySettings;
use super::values::{Kind, MICROPHONE, PARAMETERS, State, Value, Values, budget_label, field_name};
use crate::{ParamDef, ParamId, Program, Runner, Setting, WorldState};

/// The group and the label of the slider that shows `setting`: all a new
/// setting needs here. One in the group of [`SkySettings`] is a setting of the
/// sky, which glides.
pub(super) const fn place(setting: Setting) -> (&'static str, &'static str) {
    match setting {
        Setting::EchoLevel => ("audio", "echo level"),
        Setting::EchoShortest => ("audio", "echo shortest (s)"),
        Setting::EchoPerMetre => ("audio", "echo per metre (s)"),
        Setting::MuffledLevel => ("audio", "muffled level"),
        Setting::MuffledCutoff => ("audio", "muffled cutoff (Hz)"),
        Setting::GameVolume => ("audio", "game volume"),
        Setting::SaveInterval => ("save", "interval (s)"),
        Setting::SkyAmount => (SkySettings::NAME, "amount"),
        Setting::HorizonRed => (SkySettings::NAME, "horizon red"),
        Setting::HorizonGreen => (SkySettings::NAME, "horizon green"),
        Setting::HorizonBlue => (SkySettings::NAME, "horizon blue"),
        Setting::ZenithRed => (SkySettings::NAME, "zenith red"),
        Setting::ZenithGreen => (SkySettings::NAME, "zenith green"),
        Setting::ZenithBlue => (SkySettings::NAME, "zenith blue"),
        Setting::CloudCover => (SkySettings::NAME, "cloud cover"),
        Setting::CloudHeight => (SkySettings::NAME, "cloud height (m)"),
        Setting::CloudSize => (SkySettings::NAME, "cloud size (m)"),
        Setting::CloudBrightness => (SkySettings::NAME, "cloud brightness"),
        Setting::WindX => (SkySettings::NAME, "wind x (m/s)"),
        Setting::WindZ => (SkySettings::NAME, "wind z (m/s)"),
        Setting::BodyHeading => (SkySettings::NAME, "body heading (deg)"),
        Setting::BodyElevation => (SkySettings::NAME, "body elevation (deg)"),
        Setting::BodySize => (SkySettings::NAME, "body size (deg)"),
        Setting::BodyRed => (SkySettings::NAME, "body red"),
        Setting::BodyGreen => (SkySettings::NAME, "body green"),
        Setting::BodyBlue => (SkySettings::NAME, "body blue"),
        Setting::BodyHole => (SkySettings::NAME, "body hole"),
        Setting::BodyBend => (SkySettings::NAME, "body bend"),
    }
}

/// Which value: a field of a settings struct or a parameter of the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Key {
    /// The name of the group and the field's label, or the name of the metric
    /// of a budget.
    Field(&'static str, &'static str),
    /// The parameter at this position of the game's declarations.
    Param(usize),
}

impl Key {
    /// The name of the group the value is drawn in.
    pub(super) fn group(self) -> &'static str {
        match self {
            Self::Field(group, _) => group,
            Self::Param(_) => PARAMETERS,
        }
    }
}

/// One value as [`Tuning::read`] found it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ValueState {
    pub(super) key: Key,
    pub(super) state: State,
    /// What putting it back gives: the struct's default, the parameter's as
    /// declared or, for a value a game asks for, what the game asks for now.
    pub(super) default: Value,
}

impl ValueState {
    /// The value's name (ADR 0047), `params` being the game's parameters in
    /// the order they were read.
    ///
    /// # Panics
    ///
    /// If it is of a parameter that `params` does not have.
    pub(super) fn name(&self, params: &[ParamDef]) -> String {
        match self.key {
            Key::Param(index) => params[index].name.clone(),
            // A budget's key is its metric's name, and its name follows the
            // label that is drawn.
            Key::Field(group, metric) if matches!(self.default, Value::Time(_)) => {
                field_name(group, &budget_label(metric))
            }
            Key::Field(group, label) => field_name(group, label),
        }
    }
}

/// Which values to put back to not changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reset {
    /// This one.
    One(Key),
    /// Those of the group of this name.
    Group(&'static str),
    /// Every one, shown on the panel or not.
    All,
}

impl Reset {
    fn covers(self, key: Key) -> bool {
        match self {
            Self::One(one) => one == key,
            Self::Group(group) => key.group() == group,
            Self::All => true,
        }
    }
}

/// What the game asks for of each [`Setting`], and what the player holds.
#[derive(Debug)]
pub(super) struct Tuning {
    /// What the game asked for in the latest tick, at each setting's place in
    /// [`Setting::ALL`].
    game: [f32; Setting::ALL.len()],
    /// What the player set on the panel and has not let go, in the same order.
    /// `Cell`s, since the groups that write them are lent at once.
    held: [Cell<Option<f32>>; Setting::ALL.len()],
    /// The default of every toggle, quality, choice and budget, as a default
    /// of its settings struct has it. A slider says its own.
    defaults: Vec<(Key, Value)>,
}

impl Default for Tuning {
    fn default() -> Self {
        // Every settings struct of the engine: a new one is added here.
        let mut groups: [&mut dyn Settings; 8] = [
            &mut RenderSettings::default(),
            &mut ChunkSettings::default(),
            &mut FrameSettings::default(),
            &mut PhysicsSettings::default(),
            &mut AudioSettings::default(),
            &mut SkySettings::default(),
            &mut JobSettings::default(),
            &mut SaveSettings::default(),
        ];
        let mut defaults = Defaults {
            group: "",
            found: Vec::new(),
        };
        for group in &mut groups {
            defaults.group = group.name();
            group.visit(&mut defaults);
        }
        Self {
            game: Setting::ALL.map(Setting::default_value),
            held: Default::default(),
            defaults: defaults.found,
        }
    }
}

impl Tuning {
    /// Takes what the game asked for in the latest tick of `world`, and for
    /// the settings of the sky the value `alpha` of the way from the tick
    /// before to it, the two angles of the body by the short way round. What
    /// the player holds is laid over this and does not glide.
    pub(super) fn follow(&mut self, world: &WorldState, alpha: f32) {
        self.game = Setting::ALL.map(|setting| {
            let now = world.setting(setting);
            if place(setting).0 != SkySettings::NAME {
                return now;
            }
            glide(setting, world.setting_before(setting), now, alpha)
        });
    }

    /// `group` with the game's values and the player's laid over its sliders.
    pub(super) fn over<'a>(&'a self, group: &'a mut dyn Settings) -> Layered<'a> {
        Layered {
            tuning: self,
            group,
        }
    }

    /// Writes the values in force into `groups`, as showing them on a panel
    /// that nobody touches would.
    pub(super) fn settle(&self, groups: &mut [&mut dyn Settings]) {
        for group in groups {
            self.over(&mut **group).visit(&mut Unchanged);
        }
    }

    /// Writes `values`, in their order, before the first tick: a setting of
    /// `groups` into its struct, held if a game may ask for it too, as one
    /// moved by hand is, and a parameter of the game into `runner`. Each name
    /// is looked up in all of `groups`, which are to be every settings struct,
    /// shown on the panel or not.
    ///
    /// # Errors
    ///
    /// What is wrong, naming the value: a name that nothing has, a text that is
    /// no value of it, a number out of its range or the microphone. What came
    /// before it in `values` is written already.
    pub(super) fn set<P: Program>(
        &self,
        values: &Values,
        groups: &mut [&mut dyn Settings],
        runner: &mut Runner<P>,
    ) -> Result<(), String> {
        for (name, text) in values.iter() {
            let refused = |expected: String| format!("cannot set {name}={text}: {expected}");
            if name == MICROPHONE {
                return Err(refused(
                    "only the panel's switch turns the microphone on or off".to_owned(),
                ));
            }
            let params = runner.simulation().params();
            if let Some(index) = params.iter().position(|param| param.name == name) {
                let kind = Kind::Number(params[index].min..=params[index].max);
                if let Value::Number(number) = Value::read(&kind, text).map_err(refused)? {
                    // A game declares at most 32 parameters, so this fits.
                    runner.input_param(ParamId::new(index as u8), number);
                }
                continue;
            }
            let mut write = Write {
                tuning: self,
                group: "",
                name,
                text,
                outcome: None,
            };
            for group in &mut *groups {
                write.group = group.name();
                group.visit(&mut write);
            }
            write
                .outcome
                .unwrap_or_else(|| Err("there is no value of that name".to_owned()))
                .map_err(refused)?;
        }
        Ok(())
    }

    /// Puts the state and the default of every value into `into`, in the
    /// panel's order: the fields of `groups`, the game's `params`, whose
    /// current values are `values`, and the fields of `save`. `groups` and
    /// `save` are to be [`Layered`] as the panel is given them, since only
    /// those say what the player holds.
    ///
    /// A field is changed if the player holds it or it differs from its
    /// default; a toggle, quality, choice or budget of a struct that has no
    /// default here is left out.
    pub(super) fn read(
        &self,
        groups: &mut [&mut dyn Settings],
        (params, values): (&[ParamDef], &[f32]),
        save: Option<&mut dyn Settings>,
        into: &mut Vec<ValueState>,
    ) {
        into.clear();
        let mut read = Read {
            tuning: self,
            group: "",
            into,
        };
        for group in groups {
            read.group = group.name();
            group.visit(&mut read);
        }
        let parameters = params.iter().zip(values).enumerate();
        read.into.extend(parameters.map(|(index, (def, &value))| {
            let changed = value.to_bits() != def.default.to_bits();
            ValueState {
                key: Key::Param(index),
                state: changed.then_some(Value::Number(value)),
                default: Value::Number(def.default),
            }
        }));
        if let Some(save) = save {
            read.group = save.name();
            save.visit(&mut read);
        }
    }

    /// Puts the values `reset` covers back to not changed: lets go of one the
    /// player holds, which gives back the game's, writes the default into any
    /// other field of `groups` and gives a parameter its default through
    /// `runner`, for the next tick. The microphone is turned off by it, and
    /// nothing turns it on.
    ///
    /// `groups` are to be every settings struct itself, shown on the panel or
    /// not: a [`Layered`] would take a written default for the player's hand.
    pub(super) fn reset<P: Program>(
        &self,
        reset: Reset,
        groups: &mut [&mut dyn Settings],
        runner: &mut Runner<P>,
    ) {
        self.put(Target::Reset(reset), groups);
        for index in 0..runner.simulation().params().len() {
            if reset.covers(Key::Param(index)) {
                let default = runner.simulation().params()[index].default;
                // A game declares at most 32 parameters, so this fits.
                runner.input_param(ParamId::new(index as u8), default);
            }
        }
    }

    /// [`read`](Self::read) of the structs themselves, not under the player's
    /// hold, and of every one of the game's parameters.
    pub(super) fn read_structs<P: Program>(
        &self,
        groups: &mut [&mut dyn Settings],
        runner: &Runner<P>,
        into: &mut Vec<ValueState>,
    ) {
        let mut layered: Vec<Layered<'_>> = groups
            .iter_mut()
            .map(|group| self.over(&mut **group))
            .collect();
        let mut layered: Vec<&mut dyn Settings> = layered
            .iter_mut()
            .map(|group| group as &mut dyn Settings)
            .collect();
        let params = runner.simulation().params();
        let values: Vec<f32> = (0..params.len())
            // A game declares at most 32 parameters, so this fits.
            .map(|index| runner.param_value(ParamId::new(index as u8)))
            .collect();
        self.read(&mut layered, (params, &values), None, into);
    }

    /// Writes `state` into the value called `name`: `None` lets go of a held
    /// value or writes the default, `Some` holds or writes. A name that no
    /// field and no parameter has, as of a parameter gone after a reload, is
    /// passed over.
    ///
    /// `groups` are to be the structs themselves, as for
    /// [`reset`](Self::reset); a parameter is given to the game through
    /// `runner`, for the next tick.
    pub(super) fn write<P: Program>(
        &self,
        name: &str,
        state: State,
        groups: &mut [&mut dyn Settings],
        runner: &mut Runner<P>,
    ) {
        let params = runner.simulation().params();
        let Some(index) = params.iter().position(|param| param.name == name) else {
            self.put(Target::Name(name, state), groups);
            return;
        };
        let value = match state {
            None => params[index].default,
            Some(Value::Number(number)) => number,
            // A parameter's state is a number.
            Some(_) => return,
        };
        // A game declares at most 32 parameters, so this fits.
        runner.input_param(ParamId::new(index as u8), value);
    }

    /// Writes into the fields of `groups` what `target` says.
    fn put(&self, target: Target<'_>, groups: &mut [&mut dyn Settings]) {
        let mut put = Put {
            tuning: self,
            group: "",
            target,
        };
        for group in groups {
            put.group = group.name();
            group.visit(&mut put);
        }
    }

    fn default_of(&self, key: Key) -> Option<Value> {
        self.defaults
            .iter()
            .find(|(of, _)| *of == key)
            .map(|&(_, value)| value)
    }

    /// Whether the player holds no value.
    #[cfg(test)]
    pub(super) fn holds_nothing(&self) -> bool {
        self.held.iter().all(|held| held.get().is_none())
    }

    /// As [`follow`](Self::follow), of one setting and without a world.
    #[cfg(test)]
    pub(super) fn ask(&mut self, setting: Setting, value: f32) {
        self.game[setting as usize] = value;
    }
}

/// The value of `setting` `alpha` of the way from `from` to `to`, exactly
/// `from` if the two are the same. The body's heading and elevation, in
/// degrees, go the short way round, and stay in -180..=180.
fn glide(setting: Setting, from: f32, to: f32, alpha: f32) -> f32 {
    if !matches!(setting, Setting::BodyHeading | Setting::BodyElevation) {
        return from + (to - from) * alpha;
    }
    let turn = (to - from + 180.0).rem_euclid(360.0) - 180.0;
    let angle = from + turn * alpha;
    if angle > 180.0 {
        angle - 360.0
    } else if angle < -180.0 {
        angle + 360.0
    } else {
        angle
    }
}

/// A settings struct under a [`Tuning`].
///
/// A slider that has a [`Setting`] shows the value the player holds, marked so
/// ([`Slider::held`]), or else the game's, which is also its default; what a
/// visitor writes into it is held. Every other field is the struct's own.
pub(super) struct Layered<'a> {
    tuning: &'a Tuning,
    group: &'a mut dyn Settings,
}

impl Settings for Layered<'_> {
    fn name(&self) -> &'static str {
        self.group.name()
    }

    fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
        let mut over = Over {
            tuning: self.tuning,
            group: self.group.name(),
            visitor,
        };
        self.group.visit(&mut over);
    }
}

/// The visitor a [`Layered`] puts between its struct and `visitor`.
struct Over<'a, 'v> {
    tuning: &'a Tuning,
    group: &'static str,
    visitor: &'v mut dyn SettingsVisitor,
}

impl SettingsVisitor for Over<'_, '_> {
    fn toggle(&mut self, label: &'static str, value: &mut bool) {
        self.visitor.toggle(label, value);
    }

    fn quality(&mut self, label: &'static str, value: &mut Quality) {
        self.visitor.quality(label, value);
    }

    fn budget(&mut self, metric: Metric, value: &mut Duration) {
        self.visitor.budget(metric, value);
    }

    fn choice(
        &mut self,
        label: &'static str,
        options: &'static [&'static str],
        selected: &mut usize,
    ) {
        self.visitor.choice(label, options, selected);
    }

    fn slider(&mut self, slider: &Slider, value: &mut f32) {
        let here = (self.group, slider.label);
        let Some(setting) = Setting::ALL.into_iter().find(|&s| place(s) == here) else {
            self.visitor.slider(slider, value);
            return;
        };
        let game = self.tuning.game[setting as usize];
        let held = &self.tuning.held[setting as usize];
        let mut shown = held.get().unwrap_or(game);
        let before = shown.to_bits();
        let over = Slider {
            default: game,
            held: held.get().is_some(),
            ..slider.clone()
        };
        self.visitor.slider(&over, &mut shown);
        if shown.to_bits() != before && shown.is_finite() {
            // Within the range, as the struct will take it: what is shown next
            // is what is in force.
            held.set(Some(
                shown.clamp(*slider.range.start(), *slider.range.end()),
            ));
        }
        *value = held.get().unwrap_or(game);
    }
}

/// Records the default of each field that is not a slider.
struct Defaults {
    group: &'static str,
    found: Vec<(Key, Value)>,
}

impl Defaults {
    fn add(&mut self, label: &'static str, value: Value) {
        self.found.push((Key::Field(self.group, label), value));
    }
}

impl SettingsVisitor for Defaults {
    fn toggle(&mut self, label: &'static str, value: &mut bool) {
        self.add(label, Value::Toggle(*value));
    }

    fn quality(&mut self, label: &'static str, value: &mut Quality) {
        self.add(label, Value::Quality(*value));
    }

    fn budget(&mut self, metric: Metric, value: &mut Duration) {
        self.add(metric.name(), Value::Time(*value));
    }

    fn choice(
        &mut self,
        label: &'static str,
        options: &'static [&'static str],
        selected: &mut usize,
    ) {
        if let Some(option) = options.get(*selected) {
            self.add(label, Value::Choice(option));
        }
    }

    fn slider(&mut self, _: &Slider, _: &mut f32) {}
}

/// Records the state of each field, and writes nothing.
struct Read<'a> {
    tuning: &'a Tuning,
    group: &'static str,
    into: &'a mut Vec<ValueState>,
}

impl Read<'_> {
    /// A field other than a slider, changed if it is not its default.
    fn add(&mut self, label: &'static str, value: Value) {
        let key = Key::Field(self.group, label);
        let Some(default) = self.tuning.default_of(key) else {
            return;
        };
        self.into.push(ValueState {
            key,
            state: (value != default).then_some(value),
            default,
        });
    }
}

impl SettingsVisitor for Read<'_> {
    fn toggle(&mut self, label: &'static str, value: &mut bool) {
        self.add(label, Value::Toggle(*value));
    }

    fn quality(&mut self, label: &'static str, value: &mut Quality) {
        self.add(label, Value::Quality(*value));
    }

    fn budget(&mut self, metric: Metric, value: &mut Duration) {
        self.add(metric.name(), Value::Time(*value));
    }

    fn choice(
        &mut self,
        label: &'static str,
        options: &'static [&'static str],
        selected: &mut usize,
    ) {
        // An index out of range is a value set in code, which names no option.
        if let Some(option) = options.get(*selected) {
            self.add(label, Value::Choice(option));
        }
    }

    fn slider(&mut self, slider: &Slider, value: &mut f32) {
        let changed = slider.held || value.to_bits() != slider.default.to_bits();
        self.into.push(ValueState {
            key: Key::Field(self.group, slider.label),
            state: changed.then_some(Value::Number(*value)),
            default: Value::Number(slider.default),
        });
    }
}

/// Which fields [`Put`] writes, and what.
#[derive(Clone, Copy)]
enum Target<'a> {
    /// The fields a reset covers, not changed.
    Reset(Reset),
    /// The field of this name, in this state.
    Name(&'a str, State),
}

/// Writes into each field that `target` says, of the group being visited.
struct Put<'a> {
    tuning: &'a Tuning,
    group: &'static str,
    target: Target<'a>,
}

impl Put<'_> {
    /// The state to write into the field `key`, drawn as `text`; `None` to
    /// leave it alone.
    fn state(&self, key: Key, text: &str) -> Option<State> {
        match self.target {
            Target::Reset(reset) => reset.covers(key).then_some(None),
            Target::Name(name, state) => (field_name(self.group, text) == name).then_some(state),
        }
    }

    /// The value to write into the field kept as `label` and drawn as `text`,
    /// of those whose default is the struct's: all but the sliders.
    fn value(&self, label: &'static str, text: &str) -> Option<Value> {
        let key = Key::Field(self.group, label);
        self.state(key, text)?
            .or_else(|| self.tuning.default_of(key))
    }
}

impl SettingsVisitor for Put<'_> {
    fn toggle(&mut self, label: &'static str, value: &mut bool) {
        if let Some(Value::Toggle(on)) = self.value(label, label) {
            *value = on;
        }
    }

    fn quality(&mut self, label: &'static str, value: &mut Quality) {
        if let Some(Value::Quality(level)) = self.value(label, label) {
            *value = level;
        }
    }

    fn budget(&mut self, metric: Metric, value: &mut Duration) {
        if let Some(Value::Time(time)) = self.value(metric.name(), &budget_label(metric.name())) {
            *value = time;
        }
    }

    fn choice(
        &mut self,
        label: &'static str,
        options: &'static [&'static str],
        selected: &mut usize,
    ) {
        let Some(Value::Choice(wanted)) = self.value(label, label) else {
            return;
        };
        // By name: a large world offers fewer options than the default struct.
        // One no longer offered meets the end of a pick that stops being
        // offered, the default.
        let index = |wanted| options.iter().position(|&option| option == wanted);
        let default = || match self.tuning.default_of(Key::Field(self.group, label)) {
            Some(Value::Choice(default)) => index(default),
            _ => None,
        };
        if let Some(index) = index(wanted).or_else(default) {
            *selected = index;
        }
    }

    fn slider(&mut self, slider: &Slider, value: &mut f32) {
        let Some(state) = self.state(Key::Field(self.group, slider.label), slider.label) else {
            return;
        };
        let number = match state {
            Some(Value::Number(number)) => Some(number),
            _ => None,
        };
        let here = (self.group, slider.label);
        match Setting::ALL.into_iter().find(|&s| place(s) == here) {
            Some(setting) => {
                self.tuning.held[setting as usize].set(number);
                *value = number.unwrap_or(self.tuning.game[setting as usize]);
            }
            None => *value = number.unwrap_or(slider.default),
        }
    }
}

/// Writes `text` into the field called `name`, of the group being visited.
struct Write<'a> {
    tuning: &'a Tuning,
    group: &'static str,
    name: &'a str,
    text: &'a str,
    /// Of the field called `name`, once it is found.
    outcome: Option<Result<(), String>>,
}

impl Write<'_> {
    /// The value to write into the field drawn as `label`: `None` if it is not
    /// the one named or its text does not read.
    fn read(&mut self, label: &str, kind: &Kind) -> Option<Value> {
        if field_name(self.group, label) != self.name {
            return None;
        }
        let read = Value::read(kind, self.text);
        self.outcome = Some(read.as_ref().map(|_| ()).map_err(Clone::clone));
        read.ok()
    }
}

impl SettingsVisitor for Write<'_> {
    fn toggle(&mut self, label: &'static str, value: &mut bool) {
        if let Some(Value::Toggle(on)) = self.read(label, &Kind::Toggle) {
            *value = on;
        }
    }

    fn quality(&mut self, label: &'static str, value: &mut Quality) {
        if let Some(Value::Quality(level)) = self.read(label, &Kind::Quality) {
            *value = level;
        }
    }

    fn budget(&mut self, metric: Metric, value: &mut Duration) {
        if let Some(Value::Time(time)) = self.read(&budget_label(metric.name()), &Kind::Time) {
            *value = time;
        }
    }

    fn choice(
        &mut self,
        label: &'static str,
        options: &'static [&'static str],
        selected: &mut usize,
    ) {
        if let Some(Value::Choice(option)) = self.read(label, &Kind::Choice(options))
            && let Some(index) = options.iter().position(|&o| o == option)
        {
            *selected = index;
        }
    }

    fn slider(&mut self, slider: &Slider, value: &mut f32) {
        let kind = Kind::Number(slider.range.clone());
        let Some(Value::Number(number)) = self.read(slider.label, &kind) else {
            return;
        };
        *value = number;
        let here = (self.group, slider.label);
        if let Some(setting) = Setting::ALL.into_iter().find(|&s| place(s) == here) {
            self.tuning.held[setting as usize].set(Some(number));
        }
    }
}

/// A visitor that changes nothing.
struct Unchanged;

impl SettingsVisitor for Unchanged {
    fn toggle(&mut self, _: &'static str, _: &mut bool) {}

    fn quality(&mut self, _: &'static str, _: &mut Quality) {}

    fn budget(&mut self, _: Metric, _: &mut Duration) {}

    fn choice(&mut self, _: &'static str, _: &'static [&'static str], _: &mut usize) {}

    fn slider(&mut self, _: &Slider, _: &mut f32) {}
}

#[cfg(test)]
mod tests {
    use super::super::drawing::{ChunkDrawing, WorldKind};
    use super::*;
    use crate::{Frame, Game, PresentInput, Setup, SetupError, TickInput, TickRate, World};
    use hive_jobs::Jobs;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// The fields of the groups it visits.
    #[derive(Default)]
    struct Collected {
        group: &'static str,
        sliders: Vec<((&'static str, &'static str), Slider)>,
        others: Vec<(&'static str, &'static str)>,
    }

    impl SettingsVisitor for Collected {
        fn toggle(&mut self, label: &'static str, _: &mut bool) {
            self.others.push((self.group, label));
        }

        fn quality(&mut self, label: &'static str, _: &mut Quality) {
            self.others.push((self.group, label));
        }

        fn budget(&mut self, metric: Metric, _: &mut Duration) {
            self.others.push((self.group, metric.name()));
        }

        fn choice(&mut self, label: &'static str, _: &'static [&'static str], _: &mut usize) {
            self.others.push((self.group, label));
        }

        fn slider(&mut self, slider: &Slider, _: &mut f32) {
            self.sliders
                .push(((self.group, slider.label), slider.clone()));
        }
    }

    #[test]
    fn every_setting_has_its_slider_and_no_value_of_the_player_has_a_setting() {
        let mut groups: [&mut dyn Settings; 7] = [
            &mut RenderSettings::default(),
            &mut ChunkSettings::default(),
            &mut FrameSettings::default(),
            &mut PhysicsSettings::default(),
            &mut AudioSettings::default(),
            &mut SkySettings::default(),
            &mut SaveSettings::default(),
        ];
        let mut fields = Collected::default();
        for group in &mut groups {
            fields.group = group.name();
            group.visit(&mut fields);
        }
        for setting in Setting::ALL {
            let at: Vec<&Slider> = fields
                .sliders
                .iter()
                .filter(|(here, _)| *here == place(setting))
                .map(|(_, slider)| slider)
                .collect();
            let [slider] = at[..] else {
                panic!("{setting:?} has {} sliders", at.len());
            };
            assert_eq!(slider.range, setting.range(), "{setting:?}");
            assert_eq!(
                slider.default.to_bits(),
                setting.default_value().to_bits(),
                "{setting:?}"
            );
        }
        for players in [
            ("audio", "volume"),
            ("audio", "microphone"),
            ("audio", "microphone gain"),
            ("render", "vsync"),
        ] {
            assert!(fields.others.contains(&players), "{players:?}");
        }
        for setting in Setting::ALL {
            assert!(!fields.others.contains(&place(setting)), "{setting:?}");
        }
    }

    /// A group `audio` with a slider that has a setting, one that has none and
    /// a toggle.
    #[derive(Debug, PartialEq)]
    struct Group {
        level: f32,
        other: f32,
        on: bool,
    }

    const OTHER: f32 = 3.0;

    impl Default for Group {
        fn default() -> Self {
            Self {
                level: 1.0,
                other: OTHER,
                on: false,
            }
        }
    }

    impl Settings for Group {
        fn name(&self) -> &'static str {
            "audio"
        }

        fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
            visitor.toggle("on", &mut self.on);
            visitor.slider(&Slider::new("echo level", 0.0..=2.0, 1.0), &mut self.level);
            visitor.slider(&Slider::new("other", 0.0..=10.0, OTHER), &mut self.other);
        }
    }

    /// Writes what it is told to and records what it is shown.
    #[derive(Default)]
    struct Script {
        level: Option<f32>,
        other: Option<f32>,
        toggle: bool,
        /// Of `echo level`: the value, the default and whether it is held.
        seen: Option<(f32, f32, bool)>,
    }

    impl SettingsVisitor for Script {
        fn toggle(&mut self, _: &'static str, value: &mut bool) {
            *value ^= self.toggle;
        }

        fn quality(&mut self, _: &'static str, _: &mut Quality) {}

        fn budget(&mut self, _: Metric, _: &mut Duration) {}

        fn choice(&mut self, _: &'static str, _: &'static [&'static str], _: &mut usize) {}

        fn slider(&mut self, slider: &Slider, value: &mut f32) {
            let written = if slider.label == "echo level" {
                self.seen = Some((*value, slider.default, slider.held));
                self.level
            } else {
                assert!(!slider.held);
                self.other
            };
            *value = written.unwrap_or(*value);
        }
    }

    /// One visit of `group` under `tuning` by `script`.
    fn run(tuning: &Tuning, group: &mut Group, mut script: Script) -> (f32, f32, bool) {
        tuning.over(group).visit(&mut script);
        script.seen.expect("the slider was shown")
    }

    fn write(level: f32) -> Script {
        Script {
            level: Some(level),
            ..Script::default()
        }
    }

    /// Asks on its tick `n` for the sky and echo of `ticks[n]`, then of the
    /// last one.
    struct Gliding {
        ticks: Vec<[(Setting, f32); 3]>,
        tick: usize,
    }

    impl Game for Gliding {
        fn init(&mut self, _: &mut Setup) -> Result<(), SetupError> {
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, world: &mut World) {
            let asked = self.ticks[self.tick.min(self.ticks.len() - 1)];
            world.set_settings(&asked).unwrap();
            self.tick += 1;
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    /// A runner after the two ticks of a game that asks for `from` and then
    /// for `to`: heading, amount and echo level.
    fn after_two_ticks(from: [f32; 3], to: [f32; 3]) -> Runner<Gliding> {
        let ticks = [from, to].map(|[heading, amount, level]| {
            [
                (Setting::BodyHeading, heading),
                (Setting::SkyAmount, amount),
                (Setting::EchoLevel, level),
            ]
        });
        let game = Gliding {
            ticks: ticks.to_vec(),
            tick: 0,
        };
        let mut runner = Runner::with_jobs(game, TickRate::DEFAULT, Jobs::inline()).unwrap();
        runner.step();
        runner.step();
        runner
    }

    /// What `tuning` takes for `setting`, `alpha` of the way.
    fn followed(runner: &Runner<Gliding>, setting: Setting, alpha: f32) -> f32 {
        let mut tuning = Tuning::default();
        tuning.follow(runner.world(), alpha);
        tuning.game[setting as usize]
    }

    #[test]
    fn a_setting_of_the_sky_glides_between_two_ticks_and_others_do_not() {
        let runner = after_two_ticks([10.0, 0.2, 0.5], [20.0, 1.0, 1.5]);
        for (alpha, heading, amount) in [(0.0, 10.0, 0.2), (0.25, 12.5, 0.4), (0.5, 15.0, 0.6)] {
            let found = followed(&runner, Setting::BodyHeading, alpha);
            assert!((found - heading).abs() < 1e-4, "{alpha}: {found}");
            let found = followed(&runner, Setting::SkyAmount, alpha);
            assert!((found - amount).abs() < 1e-6, "{alpha}: {found}");
            let level = followed(&runner, Setting::EchoLevel, alpha);
            assert_eq!(level.to_bits(), 1.5_f32.to_bits(), "{alpha}");
        }
    }

    #[test]
    fn an_angle_glides_the_short_way_round() {
        // Past 180 either way, not through 0.
        for (from, to, quarter, half, three_quarters) in [
            (170.0, -170.0, 175.0, 180.0, -175.0),
            (-170.0, 170.0, -175.0, -180.0, 175.0),
        ] {
            let runner = after_two_ticks([from, 1.0, 1.0], [to, 1.0, 1.0]);
            for (alpha, expected) in [(0.25, quarter), (0.5, half), (0.75, three_quarters)] {
                let found = followed(&runner, Setting::BodyHeading, alpha);
                assert!((found - expected).abs() < 1e-4, "{from} {alpha}: {found}");
            }
        }
        // The elevation goes round too.
        let found = glide(Setting::BodyElevation, 179.0, -179.0, 0.25);
        assert!((found - 179.5).abs() < 1e-4, "{found}");
        // A value that is not an angle goes straight.
        assert!((glide(Setting::WindX, 100.0, -100.0, 0.5)).abs() < 1e-6);
    }

    #[test]
    fn a_value_that_stays_is_exactly_the_games() {
        let runner = after_two_ticks([-149.04, 0.72, 1.0], [-149.04, 0.72, 1.0]);
        for setting in [Setting::BodyHeading, Setting::SkyAmount] {
            let found = followed(&runner, setting, 0.7);
            assert_eq!(found.to_bits(), runner.world().setting(setting).to_bits());
        }
    }

    #[test]
    fn a_held_value_of_the_sky_stands_still() {
        let runner = after_two_ticks([10.0, 0.2, 1.0], [20.0, 1.0, 1.0]);
        let mut tuning = Tuning::default();
        let mut sky = SkySettings::default();
        tuning
            .set(
                &"sky.amount=0.3".parse().unwrap(),
                &mut [&mut sky],
                &mut self::runner(Speed::default()),
            )
            .unwrap();
        let mut held = None;
        for alpha in [0.0, 0.5, 0.9] {
            tuning.follow(runner.world(), alpha);
            tuning.settle(&mut [&mut sky]);
            let found = sky.scene_sky([0.0; 2]).unwrap().amount;
            assert_eq!(found.to_bits(), 0.3_f32.to_bits(), "{alpha}");
            // The body, not held, glides all the same.
            let body = sky.scene_sky([0.0; 2]).unwrap().body.direction;
            assert_ne!(held.replace(body), Some(body), "{alpha}");
        }
    }

    #[test]
    fn a_slider_follows_the_game_until_the_player_edits_it() {
        let mut tuning = Tuning::default();
        let mut group = Group::default();
        for asked in [1.6, 0.4] {
            tuning.ask(Setting::EchoLevel, asked);
            let seen = run(&tuning, &mut group, Script::default());
            assert_eq!(seen, (asked, asked, false));
            assert_eq!(group.level.to_bits(), asked.to_bits());
        }
        run(&tuning, &mut group, write(1.5));
        assert_eq!(group.level.to_bits(), 1.5_f32.to_bits());
        // The game's value moves, up to the held one and past it.
        for asked in [0.2, 1.5, 2.0] {
            tuning.ask(Setting::EchoLevel, asked);
            let seen = run(&tuning, &mut group, Script::default());
            assert_eq!(seen, (1.5, asked, true));
            assert_eq!(group.level.to_bits(), 1.5_f32.to_bits());
        }
    }

    /// A reset of `what` on `group` alone, which has no parameters.
    fn reset(tuning: &Tuning, what: Reset, group: &mut Group) {
        tuning.reset(what, &mut [group], &mut runner(Speed::default()));
    }

    #[test]
    fn a_reset_lets_go_and_the_value_follows_the_game_again() {
        let level = Key::Field("audio", "echo level");
        // Also when the game's value is the held one.
        for game in [0.4, 1.5] {
            for what in [Reset::One(level), Reset::Group("audio"), Reset::All] {
                let mut tuning = Tuning::default();
                let mut group = Group::default();
                tuning.ask(Setting::EchoLevel, 1.0);
                run(
                    &tuning,
                    &mut group,
                    Script {
                        other: Some(9.0),
                        ..write(1.5)
                    },
                );
                tuning.ask(Setting::EchoLevel, game);
                reset(&tuning, what, &mut group);
                assert_eq!(group.level.to_bits(), game.to_bits(), "{what:?}");
                let other = if what == Reset::One(level) {
                    9.0
                } else {
                    OTHER
                };
                assert_eq!(group.other.to_bits(), other.to_bits(), "{what:?}");
                for next in [0.1, 1.9] {
                    tuning.ask(Setting::EchoLevel, next);
                    let seen = run(&tuning, &mut group, Script::default());
                    assert_eq!(seen, (next, next, false), "{what:?}");
                }
            }
        }
    }

    /// The names of the values that are changed, over every struct of `all`
    /// as the panel would read it.
    fn changed_of<P: Program>(tuning: &Tuning, all: &mut All, runner: &Runner<P>) -> Vec<Key> {
        let params = runner.simulation().params();
        let values: Vec<f32> = (0..params.len())
            .map(|index| runner.param_value(ParamId::new(index as u8)))
            .collect();
        let mut layered = all.groups().map(|group| tuning.over(group));
        let mut groups = layered.each_mut().map(|group| group as &mut dyn Settings);
        let mut states = Vec::new();
        tuning.read(&mut groups, (params, &values), None, &mut states);
        states
            .into_iter()
            .filter(|state| state.state.is_some())
            .map(|state| state.key)
            .collect()
    }

    #[test]
    fn every_value_at_its_default_is_not_changed_and_each_given_one_is() {
        let tuning = Tuning::default();
        let mut all = All::default();
        let mut runner = runner(Speed::default());
        assert_eq!(changed_of(&tuning, &mut all, &runner), []);
        let text = "render.vsync=off,chunks.drawing=culling,frame.frame_budget=8.25,\
                    audio.volume=25%,audio.echo_level=1,test:speed=2";
        set(&tuning, text, &mut all, &mut runner).unwrap();
        assert_eq!(
            changed_of(&tuning, &mut all, &runner),
            [
                Key::Field("render", "vsync"),
                Key::Field("chunks", "drawing"),
                Key::Field("frame", "frame"),
                Key::Field("audio", "volume"),
                // Held, though the game asks for the same.
                Key::Field("audio", "echo level"),
                Key::Param(0),
            ]
        );
    }

    #[test]
    fn a_reset_of_one_or_of_a_group_leaves_the_others_as_they_are() {
        let text = "render.vsync=off,render.textures=off,physics.collision_boxes=on,\
                    audio.echo_level=2,test:speed=2";
        let vsync = Key::Field("render", "vsync");
        let textures = Key::Field("render", "textures");
        let boxes = Key::Field("physics", "collision boxes");
        let level = Key::Field("audio", "echo level");
        let speed = Key::Param(0);
        for (what, left) in [
            (Reset::One(textures), vec![vsync, boxes, level, speed]),
            (Reset::One(speed), vec![vsync, textures, boxes, level]),
            (Reset::Group("render"), vec![boxes, level, speed]),
            (
                Reset::Group(PARAMETERS),
                vec![vsync, textures, boxes, level],
            ),
            (Reset::All, vec![]),
        ] {
            let tuning = Tuning::default();
            let mut all = All::default();
            let mut runner = runner(Speed::default());
            set(&tuning, text, &mut all, &mut runner).unwrap();
            tuning.reset(what, &mut all.groups(), &mut runner);
            assert_eq!(changed_of(&tuning, &mut all, &runner), left, "{what:?}");
        }
    }

    #[test]
    fn a_microphone_that_is_on_is_changed_and_each_reset_turns_it_off() {
        let microphone = Key::Field("audio", "microphone");
        for what in [Reset::One(microphone), Reset::Group("audio"), Reset::All] {
            let tuning = Tuning::default();
            let mut all = All::default();
            let mut runner = runner(Speed::default());
            all.audio.microphone = true;
            assert_eq!(changed_of(&tuning, &mut all, &runner), [microphone]);
            tuning.reset(what, &mut all.groups(), &mut runner);
            assert!(!all.audio.microphone, "{what:?}");
            // And nothing turns it on.
            tuning.reset(what, &mut all.groups(), &mut runner);
            assert!(!all.audio.microphone, "{what:?}");
        }
    }

    #[test]
    fn a_reset_parameter_reaches_the_next_tick() {
        let game = Speed::default();
        let seen = Rc::clone(&game.seen);
        let mut runner = runner(game);
        let tuning = Tuning::default();
        let mut all = All::default();
        set(&tuning, "test:speed=7", &mut all, &mut runner).unwrap();
        runner.step();
        tuning.reset(Reset::One(Key::Param(0)), &mut all.groups(), &mut runner);
        runner.step();
        assert_eq!(*seen.borrow(), [Some(7.0), Some(1.0)]);
    }

    #[test]
    fn a_reset_in_a_large_world_writes_the_default_by_its_name() {
        let tuning = Tuning::default();
        let mut all = All::default();
        all.chunks.offer(WorldKind::Large);
        all.chunks.drawing = ChunkDrawing::CullingMesh;
        tuning.reset(Reset::All, &mut all.groups(), &mut runner(Speed::default()));
        assert_eq!(all.chunks.drawing, ChunkDrawing::GreedyMesh);
    }

    #[test]
    fn a_choice_written_that_is_no_longer_offered_gives_the_default() {
        let mut all = All::default();
        all.chunks.offer(WorldKind::Large);
        all.chunks.drawing = ChunkDrawing::CullingMesh;
        // As an undo does with a pick made while the world was small.
        Tuning::default().write(
            "chunks.drawing",
            Some(Value::Choice("naive")),
            &mut all.groups(),
            &mut runner(Speed::default()),
        );
        assert_eq!(all.chunks.drawing, ChunkDrawing::GreedyMesh);
    }

    #[test]
    fn other_fields_pass_as_they_are() {
        let tuning = Tuning::default();
        let mut group = Group::default();
        run(
            &tuning,
            &mut group,
            Script {
                other: Some(7.0),
                toggle: true,
                ..Script::default()
            },
        );
        assert_eq!(group.other.to_bits(), 7.0_f32.to_bits());
        assert!(group.on);
        assert_eq!(tuning.over(&mut group).name(), "audio");
    }

    #[test]
    fn a_value_that_is_not_finite_holds_nothing_and_one_out_of_range_is_clamped() {
        let mut tuning = Tuning::default();
        let mut group = Group::default();
        tuning.ask(Setting::EchoLevel, 0.4);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            run(&tuning, &mut group, write(bad));
            assert_eq!(group.level.to_bits(), 0.4_f32.to_bits());
            assert!(!run(&tuning, &mut group, Script::default()).2);
        }
        run(&tuning, &mut group, write(50.0));
        assert_eq!(group.level.to_bits(), 2.0_f32.to_bits());
        // What was held stays held.
        run(&tuning, &mut group, write(f32::NAN));
        assert_eq!(
            run(&tuning, &mut group, Script::default()),
            (2.0, 0.4, true)
        );
    }

    #[test]
    fn settling_gives_every_struct_the_values_in_force() {
        let mut tuning = Tuning::default();
        for setting in Setting::ALL {
            tuning.ask(setting, *setting.range().end());
        }
        let mut audio = AudioSettings::default();
        let mut save = SaveSettings::default();
        tuning.settle(&mut [&mut audio, &mut save]);
        let end = |setting: Setting| *setting.range().end();
        let expected = AudioSettings {
            game_volume: end(Setting::GameVolume),
            muffled_level: end(Setting::MuffledLevel),
            muffled_cutoff: end(Setting::MuffledCutoff),
            echo_level: end(Setting::EchoLevel),
            echo_shortest: end(Setting::EchoShortest),
            echo_per_metre: end(Setting::EchoPerMetre),
            ..AudioSettings::default()
        };
        assert_eq!(audio, expected);
        assert_eq!(
            save.interval.to_bits(),
            end(Setting::SaveInterval).to_bits()
        );
    }

    /// Every settings struct of the engine, as the loop holds them.
    #[derive(Debug, Default, PartialEq)]
    struct All {
        render: RenderSettings,
        chunks: ChunkSettings,
        frame: FrameSettings,
        physics: PhysicsSettings,
        audio: AudioSettings,
        sky: SkySettings,
        jobs: JobSettings,
        save: SaveSettings,
    }

    impl All {
        fn groups(&mut self) -> [&mut dyn Settings; 8] {
            [
                &mut self.render,
                &mut self.chunks,
                &mut self.frame,
                &mut self.physics,
                &mut self.audio,
                &mut self.sky,
                &mut self.jobs,
                &mut self.save,
            ]
        }
    }

    /// The names of the fields it visits, and every option of their choices.
    #[derive(Default)]
    struct Names {
        group: &'static str,
        listed: Vec<String>,
        options: Vec<&'static str>,
    }

    impl Names {
        fn add(&mut self, label: &str) {
            self.listed.push(field_name(self.group, label));
        }
    }

    impl SettingsVisitor for Names {
        fn toggle(&mut self, label: &'static str, _: &mut bool) {
            self.add(label);
        }

        fn quality(&mut self, label: &'static str, _: &mut Quality) {
            self.add(label);
        }

        fn budget(&mut self, metric: Metric, _: &mut Duration) {
            self.add(&budget_label(metric.name()));
        }

        fn choice(&mut self, label: &'static str, options: &'static [&'static str], _: &mut usize) {
            self.add(label);
            self.options.extend(options);
        }

        fn slider(&mut self, slider: &Slider, _: &mut f32) {
            self.add(slider.label);
        }
    }

    /// The list of all names: rewording a label breaks commands written with
    /// it, so it is not to be done unseen (ADR 0047).
    #[test]
    fn every_value_has_the_listed_name_and_no_option_breaks_the_list() {
        let mut all = All::default();
        let mut fields = Names::default();
        for group in all.groups() {
            fields.group = group.name();
            group.visit(&mut fields);
        }
        assert_eq!(
            fields.listed,
            [
                "render.vsync",
                "render.chunk_borders",
                "render.wireframe",
                "render.textures",
                "render.frustum_culling",
                "chunks.drawing",
                "chunks.remesh_every_frame",
                "frame.frame_budget",
                "physics.collision_boxes",
                "audio.volume",
                "audio.game_volume",
                "audio.reverb",
                "audio.occlusion",
                "audio.muffled_level",
                "audio.muffled_cutoff",
                "audio.echo_level",
                "audio.echo_shortest",
                "audio.echo_per_metre",
                "audio.microphone",
                "audio.microphone_gain",
                "sky.amount",
                "sky.horizon_red",
                "sky.horizon_green",
                "sky.horizon_blue",
                "sky.zenith_red",
                "sky.zenith_green",
                "sky.zenith_blue",
                "sky.cloud_cover",
                "sky.cloud_height",
                "sky.cloud_size",
                "sky.cloud_brightness",
                "sky.wind_x",
                "sky.wind_z",
                "sky.body_heading",
                "sky.body_elevation",
                "sky.body_size",
                "sky.body_red",
                "sky.body_green",
                "sky.body_blue",
                "sky.body_hole",
                "sky.body_bend",
                "jobs.web_workers",
                "save.interval",
            ]
        );
        let mut unique = fields.listed.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), fields.listed.len());
        assert!(fields.listed.iter().any(|name| name == MICROPHONE));
        for option in fields.options {
            assert!(!option.contains([',', '=', ' ']), "{option:?}");
        }
    }

    /// Declares `test:speed`, from 0 to 10 and 1 by default, and keeps what
    /// its ticks were told of it.
    #[derive(Default)]
    struct Speed {
        id: Option<ParamId>,
        seen: Rc<RefCell<Vec<Option<f32>>>>,
    }

    impl Game for Speed {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            self.id = Some(setup.param("test:speed", 0.0..=10.0, 1.0)?);
            Ok(())
        }

        fn tick(&mut self, input: &TickInput, _: &mut World) {
            let id = self.id.expect("init ran");
            self.seen.borrow_mut().push(input.param(id));
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    fn runner(game: Speed) -> Runner<Speed> {
        Runner::with_jobs(game, TickRate::DEFAULT, Jobs::inline()).unwrap()
    }

    fn set<P: Program>(
        tuning: &Tuning,
        text: &str,
        all: &mut All,
        runner: &mut Runner<P>,
    ) -> Result<(), String> {
        tuning.set(&text.parse().unwrap(), &mut all.groups(), runner)
    }

    #[test]
    fn a_value_of_each_kind_is_written_into_its_struct() {
        let mut all = All::default();
        let text = "render.vsync=off,render.wireframe=x-ray,chunks.drawing=culling,\
                    frame.frame_budget=8.25,physics.collision_boxes=on,audio.volume=25%,\
                    audio.muffled_cutoff=512.5,jobs.web_workers=off,save.interval=7";
        set(
            &Tuning::default(),
            text,
            &mut all,
            &mut runner(Speed::default()),
        )
        .unwrap();
        let mut expected = All::default();
        expected.render.vsync = false;
        expected.render.wireframe = hive_render::Wireframe::XRay;
        expected.chunks.drawing = ChunkDrawing::CullingMesh;
        expected.physics.collision_boxes = true;
        expected.audio.volume = hive_audio::Volume::Quarter;
        expected.audio.muffled_cutoff = 512.5;
        expected.jobs.web_workers = false;
        expected.save.interval = 7.0;
        set(
            &Tuning::default(),
            "frame.frame_budget=8.25",
            &mut expected,
            &mut runner(Speed::default()),
        )
        .unwrap();
        assert_eq!(all, expected);
        assert_ne!(all.frame, FrameSettings::default());
    }

    #[test]
    fn a_parameter_reaches_the_first_tick_over_the_saves() {
        let mut first = runner(Speed::default());
        let id = ParamId::new(0);
        first.input_param(id, 3.0);
        first.step();
        let files = first
            .save()
            .into_iter()
            .map(|file| (file.name, file.parts.concat()))
            .collect();

        let game = Speed::default();
        let seen = Rc::clone(&game.seen);
        let mut reopened = Runner::open(game, TickRate::DEFAULT, files).unwrap();
        let mut all = All::default();
        set(&Tuning::default(), "test:speed=7", &mut all, &mut reopened).unwrap();
        reopened.step();
        assert_eq!(*seen.borrow(), [Some(7.0)]);
        assert_eq!(all, All::default());
    }

    #[test]
    fn a_value_a_game_may_ask_for_stays_held_while_the_game_changes_it() {
        let mut tuning = Tuning::default();
        let mut all = All::default();
        let mut runner = runner(Speed::default());
        // Equal to the default, it is held all the same.
        set(
            &tuning,
            "audio.echo_level=1,save.interval=9",
            &mut all,
            &mut runner,
        )
        .unwrap();
        for asked in [0.2, 0.7] {
            tuning.ask(Setting::EchoLevel, asked);
            tuning.ask(Setting::SaveInterval, asked + 2.0);
            tuning.ask(Setting::GameVolume, asked);
            tuning.settle(&mut all.groups());
            assert_eq!(all.audio.echo_level.to_bits(), 1.0_f32.to_bits());
            assert_eq!(all.save.interval.to_bits(), 9.0_f32.to_bits());
            // One that was not given follows the game.
            assert_eq!(all.audio.game_volume.to_bits(), asked.to_bits());
        }
    }

    #[test]
    fn each_wrong_value_is_refused_by_name_and_the_microphone_too() {
        let mut runner = runner(Speed::default());
        for (text, expected) in [
            ("render.vsinc=off", "no value of that name"),
            ("test:sped=1", "no value of that name"),
            ("render.vsync=0", "on or off"),
            (
                "chunks.drawing=fast",
                "one of cubes, naive, culling, greedy",
            ),
            ("test:speed=11", "from 0 to 10"),
            ("test:speed=", "from 0 to 10"),
            ("audio.echo_level=99", "a number from"),
            ("frame.frame_budget=2000", "milliseconds"),
            ("audio.microphone=on", "switch"),
            ("audio.microphone=off", "switch"),
        ] {
            let tuning = Tuning::default();
            let mut all = All::default();
            let error = set(&tuning, text, &mut all, &mut runner).unwrap_err();
            let (name, _) = text.split_once('=').unwrap();
            assert!(error.contains(name), "{text}: {error}");
            assert!(error.contains(expected), "{text}: {error}");
            assert_eq!(all, All::default(), "{text}");
            assert!(
                tuning.held.iter().all(|held| held.get().is_none()),
                "{text}"
            );
        }
        assert_eq!(
            runner.param_value(ParamId::new(0)).to_bits(),
            1.0_f32.to_bits()
        );
    }
}
