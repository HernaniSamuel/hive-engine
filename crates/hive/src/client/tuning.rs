//! The values of the engine's settings in the window and in screenshots: what
//! the game asks for and, over it, what the player holds (ADR 0038).
//!
//! The crates' settings structs know neither: [`Tuning::over`] wraps one in a
//! [`Layered`], itself a [`Settings`], that lays both over its sliders as they
//! are visited. The panel is given those, and [`Tuning::settle`] visits them
//! when there is no panel.

use std::cell::Cell;

use hive_diagnostics::{Metric, Quality, Settings, SettingsVisitor, Slider};

use crate::{Setting, WorldState};

/// The group and the label of the slider that shows `setting`: all a new
/// setting needs here.
const fn place(setting: Setting) -> (&'static str, &'static str) {
    match setting {
        Setting::EchoLevel => ("audio", "echo level"),
        Setting::EchoShortest => ("audio", "echo shortest (s)"),
        Setting::EchoPerMetre => ("audio", "echo per metre (s)"),
        Setting::MuffledLevel => ("audio", "muffled level"),
        Setting::MuffledCutoff => ("audio", "muffled cutoff (Hz)"),
        Setting::GameVolume => ("audio", "game volume"),
        Setting::SaveInterval => ("save", "interval (s)"),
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
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            game: Setting::ALL.map(Setting::default_value),
            held: Default::default(),
        }
    }
}

impl Tuning {
    /// Takes what the game asked for in the latest tick of `world`.
    pub(super) fn follow(&mut self, world: &WorldState) {
        self.game = Setting::ALL.map(|setting| world.setting(setting));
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

    /// As [`follow`](Self::follow), of one setting and without a world.
    #[cfg(test)]
    pub(super) fn ask(&mut self, setting: Setting, value: f32) {
        self.game[setting as usize] = value;
    }
}

/// A settings struct under a [`Tuning`].
///
/// A slider that has a [`Setting`] shows the value the player holds, marked so
/// ([`Slider::held`]), or else the game's, and resets to the game's; what a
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

    /// Lets go of the values the player holds in this group, which gives back
    /// the game's, and resets the other sliders.
    fn reset(&mut self) {
        let name = self.group.name();
        for setting in Setting::ALL {
            if place(setting).0 == name {
                self.tuning.held[setting as usize].set(None);
            }
        }
        self.group.reset();
        // The struct's reset wrote its own defaults over the game's values.
        self.visit(&mut Unchanged);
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

    fn budget(&mut self, metric: Metric, value: &mut std::time::Duration) {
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

/// A visitor that changes nothing.
struct Unchanged;

impl SettingsVisitor for Unchanged {
    fn toggle(&mut self, _: &'static str, _: &mut bool) {}

    fn quality(&mut self, _: &'static str, _: &mut Quality) {}

    fn budget(&mut self, _: Metric, _: &mut std::time::Duration) {}

    fn choice(&mut self, _: &'static str, _: &'static [&'static str], _: &mut usize) {}

    fn slider(&mut self, _: &Slider, _: &mut f32) {}
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use hive_audio::AudioSettings;
    use hive_render::RenderSettings;

    use super::super::bodies::PhysicsSettings;
    use super::super::drawing::ChunkSettings;
    use super::super::history::FrameSettings;
    use super::super::saving::SaveSettings;
    use super::*;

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
        let mut groups: [&mut dyn Settings; 6] = [
            &mut RenderSettings::default(),
            &mut ChunkSettings::default(),
            &mut FrameSettings::default(),
            &mut PhysicsSettings::default(),
            &mut AudioSettings::default(),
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

    #[test]
    fn a_reset_lets_go_and_resets_the_sliders_without_a_setting() {
        // Also when the game's value is the held one.
        for game in [0.4, 1.5] {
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
            group.on = true;
            tuning.over(&mut group).reset();
            assert_eq!(
                group,
                Group {
                    level: game,
                    other: OTHER,
                    on: true,
                }
            );
            let seen = run(&tuning, &mut group, Script::default());
            assert_eq!(seen, (game, game, false));
        }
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
}
