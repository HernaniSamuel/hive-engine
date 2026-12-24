//! The settings of sound (contract 4): what the debug panel can change.

use std::ops::RangeInclusive;

use hive_diagnostics::{Settings, SettingsVisitor};

use crate::room::{MAX_DECAY, MAX_WET, MIN_DECAY};

/// The ranges of the echo's settings and, below, their defaults: the plan of
/// M10b. The defaults are the milder of the proposals of issue #35, to be
/// replaced by what the owner picks by ear.
const LEVEL_RANGE: RangeInclusive<f32> = 0.0..=MAX_WET;
const SHORTEST_RANGE: RangeInclusive<f32> = MIN_DECAY..=MAX_DECAY;
const PER_METRE_RANGE: RangeInclusive<f32> = 0.0..=1.0;
const LEVEL: f32 = 1.0;
const SHORTEST: f32 = 0.8;
const PER_METRE: f32 = 0.3;

/// The settings of [`Voices`](crate::Voices), passed to each call. It
/// implements [`Settings`] under the name `audio`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioSettings {
    /// How loud everything is.
    pub volume: Volume,
    /// The echo of the surroundings.
    pub reverb: bool,
    /// Muffle the sounds that are behind blocks.
    pub occlusion: bool,
    /// The wet level of the echo in a closed room, 0 to 2.
    pub echo_level: f32,
    /// The shortest time the echo takes to die, in seconds, 0.1 to 3.
    pub echo_shortest: f32,
    /// The seconds the echo lasts per metre of mean distance to the blocks
    /// around, 0 to 1.
    pub echo_per_metre: f32,
    /// Whether the player lets the microphone be captured and echoed
    /// (ADR 0029). Only whoever opens the device reads it.
    pub microphone: bool,
    /// What the microphone's samples are multiplied by.
    pub microphone_gain: MicrophoneGain,
}

impl Default for AudioSettings {
    /// Every sound on, at full volume, with the echo of issue #35's milder
    /// proposal, and the microphone off at 100 % of gain.
    fn default() -> Self {
        Self {
            volume: Volume::Full,
            reverb: true,
            occlusion: true,
            echo_level: LEVEL,
            echo_shortest: SHORTEST,
            echo_per_metre: PER_METRE,
            microphone: false,
            microphone_gain: MicrophoneGain::Full,
        }
    }
}

/// The echo's settings within their ranges.
pub(crate) struct Echo {
    pub(crate) level: f32,
    pub(crate) shortest: f32,
    pub(crate) per_metre: f32,
}

impl AudioSettings {
    /// The echo as it is used: the fields are public and a visitor may write
    /// any number, so each is clamped to its range, and one that is not finite
    /// is taken as the default.
    pub(crate) fn echo(&self) -> Echo {
        let within = |value: f32, range: RangeInclusive<f32>, default: f32| {
            if value.is_finite() {
                value.clamp(*range.start(), *range.end())
            } else {
                default
            }
        };
        Echo {
            level: within(self.echo_level, LEVEL_RANGE, LEVEL),
            shortest: within(self.echo_shortest, SHORTEST_RANGE, SHORTEST),
            per_metre: within(self.echo_per_metre, PER_METRE_RANGE, PER_METRE),
        }
    }
}

impl Settings for AudioSettings {
    fn name(&self) -> &'static str {
        "audio"
    }

    fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
        let mut selected = self.volume.index();
        visitor.choice("volume", Volume::NAMES, &mut selected);
        self.volume = Volume::from_index(selected);
        visitor.toggle("reverb", &mut self.reverb);
        visitor.toggle("occlusion", &mut self.occlusion);
        visitor.slider("echo level", LEVEL_RANGE, LEVEL, &mut self.echo_level);
        visitor.slider(
            "echo shortest (s)",
            SHORTEST_RANGE,
            SHORTEST,
            &mut self.echo_shortest,
        );
        visitor.slider(
            "echo per metre (s)",
            PER_METRE_RANGE,
            PER_METRE,
            &mut self.echo_per_metre,
        );
        let echo = self.echo();
        self.echo_level = echo.level;
        self.echo_shortest = echo.shortest;
        self.echo_per_metre = echo.per_metre;
        visitor.toggle("microphone", &mut self.microphone);
        let mut selected = self.microphone_gain.index();
        visitor.choice("microphone gain", MicrophoneGain::NAMES, &mut selected);
        self.microphone_gain = MicrophoneGain::from_index(selected);
    }
}

/// The volume of everything, as a fraction of the sum of the sounds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Volume {
    /// Silence.
    Off,
    /// 25 %.
    Quarter,
    /// 50 %.
    Half,
    /// 75 %.
    ThreeQuarters,
    /// 100 %.
    #[default]
    Full,
}

impl Volume {
    /// The names the panel lists, in the order of [`Volume::index`].
    const NAMES: &'static [&'static str] = &["off", "25%", "50%", "75%", "100%"];

    /// What the sum of the sounds is multiplied by.
    pub const fn factor(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Quarter => 0.25,
            Self::Half => 0.5,
            Self::ThreeQuarters => 0.75,
            Self::Full => 1.0,
        }
    }

    /// The position in [`Volume::NAMES`].
    const fn index(self) -> usize {
        match self {
            Self::Off => 0,
            Self::Quarter => 1,
            Self::Half => 2,
            Self::ThreeQuarters => 3,
            Self::Full => 4,
        }
    }

    /// The choice at `index` of [`Volume::NAMES`], or the default for an index
    /// out of range: a visitor may write any `usize` (contract 4).
    fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Off,
            1 => Self::Quarter,
            2 => Self::Half,
            3 => Self::ThreeQuarters,
            _ => Self::Full,
        }
    }
}

/// How much louder or quieter the microphone is taken, as microphones differ a
/// lot: it scales the echo and the loudness alike.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MicrophoneGain {
    /// 50 %.
    Half,
    /// 100 %.
    #[default]
    Full,
    /// 200 %.
    Double,
    /// 400 %.
    Quadruple,
}

impl MicrophoneGain {
    /// The names the panel lists, in the order of [`MicrophoneGain::index`].
    const NAMES: &'static [&'static str] = &["50%", "100%", "200%", "400%"];

    /// What the microphone's samples are multiplied by.
    pub const fn factor(self) -> f32 {
        match self {
            Self::Half => 0.5,
            Self::Full => 1.0,
            Self::Double => 2.0,
            Self::Quadruple => 4.0,
        }
    }

    /// The position in [`MicrophoneGain::NAMES`].
    const fn index(self) -> usize {
        match self {
            Self::Half => 0,
            Self::Full => 1,
            Self::Double => 2,
            Self::Quadruple => 3,
        }
    }

    /// The choice at `index` of [`MicrophoneGain::NAMES`], or the default for
    /// an index out of range: a visitor may write any `usize` (contract 4).
    fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Half,
            2 => Self::Double,
            3 => Self::Quadruple,
            _ => Self::Full,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use hive_diagnostics::{Metric, Quality};

    use super::*;

    /// Records what it is shown and, if told to, writes into the choice.
    #[derive(Default)]
    struct Fields {
        write: Option<usize>,
        /// Written into every slider.
        slide: Option<f32>,
        seen: Vec<String>,
    }

    impl SettingsVisitor for Fields {
        fn toggle(&mut self, label: &'static str, value: &mut bool) {
            self.seen.push(format!("{label} {value}"));
        }

        fn quality(&mut self, label: &'static str, _: &mut Quality) {
            self.seen.push(label.to_owned());
        }

        fn budget(&mut self, metric: Metric, _: &mut Duration) {
            self.seen.push(metric.name().to_owned());
        }

        fn choice(
            &mut self,
            label: &'static str,
            options: &'static [&'static str],
            selected: &mut usize,
        ) {
            self.seen.push(format!("{label} {}", options[*selected]));
            *selected = self.write.unwrap_or(*selected);
        }

        fn slider(
            &mut self,
            label: &'static str,
            range: RangeInclusive<f32>,
            default: f32,
            value: &mut f32,
        ) {
            let (low, high) = (range.start(), range.end());
            self.seen
                .push(format!("{label} {value} in {low}..{high} ({default})"));
            *value = self.slide.unwrap_or(*value);
        }
    }

    #[test]
    fn the_group_is_audio_and_lists_its_fields() {
        let mut settings = AudioSettings::default();
        assert_eq!(settings.name(), "audio");
        let mut fields = Fields::default();
        settings.visit(&mut fields);
        assert_eq!(
            fields.seen,
            [
                "volume 100%",
                "reverb true",
                "occlusion true",
                "echo level 1 in 0..2 (1)",
                "echo shortest (s) 0.8 in 0.1..3 (0.8)",
                "echo per metre (s) 0.3 in 0..1 (0.3)",
                "microphone false",
                "microphone gain 100%",
            ]
        );
        assert_eq!(settings, AudioSettings::default());
    }

    #[test]
    fn a_slid_value_lands_and_a_wild_one_is_clamped() {
        for (written, level, shortest, per_metre) in [
            (0.5, 0.5, 0.5, 0.5),
            (9.0, 2.0, 3.0, 1.0),
            (-9.0, 0.0, 0.1, 0.0),
            (f32::NAN, 1.0, 0.8, 0.3),
            (f32::INFINITY, 1.0, 0.8, 0.3),
        ] {
            let mut settings = AudioSettings::default();
            settings.visit(&mut Fields {
                slide: Some(written),
                ..Fields::default()
            });
            let expected = AudioSettings {
                echo_level: level,
                echo_shortest: shortest,
                echo_per_metre: per_metre,
                ..AudioSettings::default()
            };
            assert_eq!(settings, expected, "{written}");
        }
    }

    #[test]
    fn a_chosen_gain_lands_and_a_wild_index_is_full() {
        for (index, factor) in [(0, 0.5), (1, 1.0), (2, 2.0), (3, 4.0), (99, 1.0)] {
            let mut settings = AudioSettings::default();
            settings.visit(&mut Fields {
                write: Some(index),
                ..Fields::default()
            });
            assert!((settings.microphone_gain.factor() - factor).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn a_chosen_volume_lands_and_a_wild_index_is_full() {
        for (index, factor) in [
            (0, 0.0),
            (1, 0.25),
            (2, 0.5),
            (3, 0.75),
            (4, 1.0),
            (99, 1.0),
        ] {
            let mut settings = AudioSettings::default();
            settings.visit(&mut Fields {
                write: Some(index),
                ..Fields::default()
            });
            assert!((settings.volume.factor() - factor).abs() < f32::EPSILON);
        }
    }
}
