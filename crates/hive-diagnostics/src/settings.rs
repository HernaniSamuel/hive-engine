//! The quality-settings pattern (contract 4): what a crate's settings struct
//! says about itself, without knowing who draws it.

use std::ops::RangeInclusive;
use std::time::Duration;

use crate::Metric;

/// A quality level of one feature, from switched off to the best the engine
/// offers. What each level means is up to the feature that exposes it.
///
/// Levels are ordered: `Off < Low < Medium < High < Ultra`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Quality {
    /// The feature is not drawn or computed.
    Off,
    /// The cheapest version.
    Low,
    /// The balanced version.
    Medium,
    /// The expensive version.
    High,
    /// The most expensive version, for machines with time to spare.
    Ultra,
}

impl Quality {
    /// Every level, in increasing order: the choices a panel offers.
    pub const ALL: [Quality; 5] = [
        Quality::Off,
        Quality::Low,
        Quality::Medium,
        Quality::High,
        Quality::Ultra,
    ];

    /// The level's name in lowercase (`"off"`, `"low"`, ...), for display.
    pub const fn name(self) -> &'static str {
        match self {
            Quality::Off => "off",
            Quality::Low => "low",
            Quality::Medium => "medium",
            Quality::High => "high",
            Quality::Ultra => "ultra",
        }
    }
}

/// The settings of one crate, as one struct.
///
/// A crate has one such struct (`RenderSettings`, ...); `hive` gathers them.
/// The struct does not know the UI: it only lists its fields to a
/// [`SettingsVisitor`], which whoever draws the settings implements. A new
/// kind of field is a new method of the visitor, not a change in every crate.
pub trait Settings {
    /// The group's name, such as `"render"`. Lowercase, one word, stable.
    fn name(&self) -> &'static str;

    /// Shows each field to `visitor`, in the order a panel should list them.
    /// The visitor may change a value through the reference it is given; the
    /// change lands in the struct.
    fn visit(&mut self, visitor: &mut dyn SettingsVisitor);

    /// Writes the default of each slider ([`Slider::default`]) and leaves
    /// every other field as it is. It is a visit, so a struct does with what
    /// is written what it does with any visitor's.
    fn reset(&mut self) {
        self.visit(&mut ResetSliders);
    }
}

/// A number that is picked from a range, as a [`Settings`] struct describes it
/// to a [`SettingsVisitor`].
#[derive(Clone, Debug, PartialEq)]
pub struct Slider {
    /// The field's name, unique among the sliders of its group.
    pub label: &'static str,
    /// The values the field may hold.
    pub range: RangeInclusive<f32>,
    /// What a reset gives: the value the struct starts with, or, for a value
    /// that a game asks for, the game's.
    pub default: f32,
    /// Whether each decade of the range takes the same length of the track,
    /// for a range whose low end matters most, such as a frequency.
    pub logarithmic: bool,
    /// Whether the player holds the value: it stays as set while what a game
    /// asks for changes, until a reset, and a panel marks it. A struct leaves
    /// it false; whoever lays a game's values over the struct sets it.
    pub held: bool,
}

impl Slider {
    /// A linear slider. For a logarithmic one:
    /// `Slider { logarithmic: true, ..Slider::new(label, range, default) }`.
    pub const fn new(label: &'static str, range: RangeInclusive<f32>, default: f32) -> Self {
        Self {
            label,
            range,
            default,
            logarithmic: false,
            held: false,
        }
    }
}

/// Receives the fields of a [`Settings`] struct, one call per field.
pub trait SettingsVisitor {
    /// An on/off field, such as `vsync`.
    fn toggle(&mut self, label: &'static str, value: &mut bool);

    /// A field with the five [`Quality`] levels.
    fn quality(&mut self, label: &'static str, value: &mut Quality);

    /// A time budget for `metric`: the most the feature should take per
    /// frame. A panel shows the metric as over budget when its mean exceeds
    /// `value`. The budget is keyed by the metric it limits, so it needs no
    /// label of its own.
    fn budget(&mut self, metric: Metric, value: &mut Duration);

    /// One of a fixed list: `selected` is the index into `options`.
    ///
    /// A settings struct maps its enum to the index and back. A visitor may
    /// write any `usize`, so the struct must map an index out of range to its
    /// default instead of indexing with it. A panel never writes one, but it
    /// may be handed one (a value set in code), and then shows no option as
    /// selected. The labels of a group's choices are unique: a panel keys the
    /// list's widget by group and label.
    fn choice(
        &mut self,
        label: &'static str,
        options: &'static [&'static str],
        selected: &mut usize,
    );

    /// A number that is picked from a range, such as a level or a time, as
    /// `slider` describes it. [`Settings::reset`] writes its default back.
    ///
    /// A visitor may write any `f32`, so the struct must clamp it to the range
    /// and take a number that is not finite (NaN or infinite) as the default. A
    /// panel writes only what its user edits, so it may be handed a value
    /// outside the range (set in code) and leaves it as it is.
    fn slider(&mut self, slider: &Slider, value: &mut f32);
}

/// Writes its default into each slider and leaves every other field as it is:
/// the visitor of [`Settings::reset`].
struct ResetSliders;

impl SettingsVisitor for ResetSliders {
    fn toggle(&mut self, _: &'static str, _: &mut bool) {}

    fn quality(&mut self, _: &'static str, _: &mut Quality) {}

    fn budget(&mut self, _: Metric, _: &mut Duration) {}

    fn choice(&mut self, _: &'static str, _: &'static [&'static str], _: &mut usize) {}

    fn slider(&mut self, slider: &Slider, value: &mut f32) {
        *value = slider.default;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHADOWS: Metric = Metric::new("render.shadows");

    /// A fixed list of two, as a settings struct would map from an enum.
    const MODES: &[&str] = &["fast", "fine"];

    const GAIN_RANGE: RangeInclusive<f32> = 0.0..=2.0;
    const GAIN_DEFAULT: f32 = 1.0;
    const GAIN: Slider = Slider::new("gain", GAIN_RANGE, GAIN_DEFAULT);

    /// One field of each kind, in an order that is not alphabetical.
    struct TestSettings {
        enabled: bool,
        quality: Quality,
        mode: usize,
        gain: f32,
        budget: Duration,
    }

    impl TestSettings {
        /// The mode the index names, or the default (the first) for an index
        /// out of range: what the contract asks of a struct with a choice.
        fn mode(&self) -> &'static str {
            MODES.get(self.mode).copied().unwrap_or(MODES[0])
        }
    }

    impl Settings for TestSettings {
        fn name(&self) -> &'static str {
            "test"
        }

        fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
            visitor.toggle("enabled", &mut self.enabled);
            visitor.quality("quality", &mut self.quality);
            visitor.choice("mode", MODES, &mut self.mode);
            visitor.slider(&GAIN, &mut self.gain);
            // What the contract asks of a struct with a slider.
            self.gain = if self.gain.is_finite() {
                self.gain.clamp(*GAIN_RANGE.start(), *GAIN_RANGE.end())
            } else {
                GAIN_DEFAULT
            };
            visitor.budget(SHADOWS, &mut self.budget);
        }
    }

    #[derive(Debug, PartialEq)]
    enum Seen {
        Toggle(&'static str, bool),
        Quality(&'static str, Quality),
        Choice(&'static str, &'static [&'static str], usize),
        Slider(Slider, f32),
        Budget(Metric, Duration),
    }

    /// Records every call, then changes each value it was given.
    #[derive(Default)]
    struct Recorder {
        seen: Vec<Seen>,
    }

    impl SettingsVisitor for Recorder {
        fn toggle(&mut self, label: &'static str, value: &mut bool) {
            self.seen.push(Seen::Toggle(label, *value));
            *value = !*value;
        }

        fn quality(&mut self, label: &'static str, value: &mut Quality) {
            self.seen.push(Seen::Quality(label, *value));
            *value = Quality::Ultra;
        }

        fn choice(
            &mut self,
            label: &'static str,
            options: &'static [&'static str],
            selected: &mut usize,
        ) {
            self.seen.push(Seen::Choice(label, options, *selected));
            *selected = options.len() - 1;
        }

        fn budget(&mut self, metric: Metric, value: &mut Duration) {
            self.seen.push(Seen::Budget(metric, *value));
            *value *= 2;
        }

        fn slider(&mut self, slider: &Slider, value: &mut f32) {
            self.seen.push(Seen::Slider(slider.clone(), *value));
            *value = *slider.range.end();
        }
    }

    fn settings() -> TestSettings {
        TestSettings {
            enabled: false,
            quality: Quality::Low,
            mode: 0,
            gain: 0.5,
            budget: Duration::from_millis(2),
        }
    }

    #[test]
    fn visit_lists_labels_and_values_in_order() {
        let mut settings = settings();
        let mut recorder = Recorder::default();
        settings.visit(&mut recorder);
        assert_eq!(
            recorder.seen,
            [
                Seen::Toggle("enabled", false),
                Seen::Quality("quality", Quality::Low),
                Seen::Choice("mode", MODES, 0),
                Seen::Slider(GAIN, 0.5),
                Seen::Budget(SHADOWS, Duration::from_millis(2)),
            ]
        );
        assert_eq!(settings.name(), "test");
    }

    #[test]
    fn a_change_made_by_the_visitor_lands_in_the_struct() {
        let mut settings = settings();
        settings.visit(&mut Recorder::default());
        assert!(settings.enabled);
        assert_eq!(settings.quality, Quality::Ultra);
        assert_eq!(settings.mode, 1);
        assert_eq!(settings.mode(), "fine");
        assert_eq!(settings.gain.to_bits(), 2.0_f32.to_bits());
        assert_eq!(settings.budget, Duration::from_millis(4));
    }

    #[test]
    fn an_index_out_of_range_reads_as_the_default() {
        let mut settings = settings();
        settings.mode = usize::MAX;
        assert_eq!(settings.mode(), "fast");
    }

    /// Writes `.0` to every slider, as a visitor may.
    struct Wild(f32);

    impl SettingsVisitor for Wild {
        fn toggle(&mut self, _: &'static str, _: &mut bool) {}
        fn quality(&mut self, _: &'static str, _: &mut Quality) {}
        fn budget(&mut self, _: Metric, _: &mut Duration) {}
        fn choice(&mut self, _: &'static str, _: &'static [&'static str], _: &mut usize) {}
        fn slider(&mut self, _: &Slider, value: &mut f32) {
            *value = self.0;
        }
    }

    #[test]
    fn a_wild_number_is_clamped_and_one_not_finite_reads_as_the_default() {
        for (written, kept) in [
            (7.0, 2.0),
            (-7.0, 0.0),
            (f32::NAN, GAIN_DEFAULT),
            (f32::INFINITY, GAIN_DEFAULT),
            (f32::NEG_INFINITY, GAIN_DEFAULT),
        ] {
            let mut settings = settings();
            settings.visit(&mut Wild(written));
            assert_eq!(settings.gain.to_bits(), kept.to_bits(), "{written}");
        }
    }

    #[test]
    fn reset_writes_the_default_of_each_slider_and_nothing_else() {
        let mut settings = TestSettings {
            enabled: true,
            mode: 1,
            ..settings()
        };
        settings.reset();
        assert_eq!(settings.gain.to_bits(), GAIN_DEFAULT.to_bits());
        assert!(settings.enabled);
        assert_eq!(settings.quality, Quality::Low);
        assert_eq!(settings.mode, 1);
        assert_eq!(settings.budget, Duration::from_millis(2));
    }

    #[test]
    fn a_second_visit_sees_the_changes_of_the_first() {
        let mut settings = settings();
        settings.visit(&mut Recorder::default());
        let mut second = Recorder::default();
        settings.visit(&mut second);
        assert_eq!(
            second.seen,
            [
                Seen::Toggle("enabled", true),
                Seen::Quality("quality", Quality::Ultra),
                Seen::Choice("mode", MODES, 1),
                Seen::Slider(GAIN, 2.0),
                Seen::Budget(SHADOWS, Duration::from_millis(4)),
            ]
        );
    }

    #[test]
    fn quality_all_is_in_order() {
        assert_eq!(
            Quality::ALL,
            [
                Quality::Off,
                Quality::Low,
                Quality::Medium,
                Quality::High,
                Quality::Ultra
            ]
        );
        assert!(Quality::ALL.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn quality_names_are_lowercase_and_distinct() {
        let names: Vec<_> = Quality::ALL.iter().map(|q| q.name()).collect();
        assert_eq!(names, ["off", "low", "medium", "high", "ultra"]);
    }
}
