//! The quality-settings pattern (contract 4): what a crate's settings struct
//! says about itself, without knowing who draws it.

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
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHADOWS: Metric = Metric::new("render.shadows");

    /// A fixed list of two, as a settings struct would map from an enum.
    const MODES: &[&str] = &["fast", "fine"];

    /// One field of each kind, in an order that is not alphabetical.
    struct TestSettings {
        enabled: bool,
        quality: Quality,
        mode: usize,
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
            visitor.budget(SHADOWS, &mut self.budget);
        }
    }

    #[derive(Debug, PartialEq)]
    enum Seen {
        Toggle(&'static str, bool),
        Quality(&'static str, Quality),
        Choice(&'static str, &'static [&'static str], usize),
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
    }

    fn settings() -> TestSettings {
        TestSettings {
            enabled: false,
            quality: Quality::Low,
            mode: 0,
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
        assert_eq!(settings.budget, Duration::from_millis(4));
    }

    #[test]
    fn an_index_out_of_range_reads_as_the_default() {
        let mut settings = settings();
        settings.mode = usize::MAX;
        assert_eq!(settings.mode(), "fast");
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
