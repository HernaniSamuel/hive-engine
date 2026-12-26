//! The settings of sound (contract 4): what the debug panel can change.

use std::ops::RangeInclusive;

use hive_diagnostics::{Settings, SettingsVisitor, Slider};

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

/// The range and default of the game's volume (the plan of M12c): a fraction
/// of the player's, so that a game can never be louder than the player chose.
const GAME_VOLUME_RANGE: RangeInclusive<f32> = 0.0..=1.0;
const GAME_VOLUME: f32 = 1.0;

/// The ranges and defaults of what a sound behind blocks keeps of its gain and
/// of the cutoff of its low-pass, in Hz (the plan of M12c). The defaults are
/// the starting points of the plan of M10a, tuned by ear; the highest cutoff
/// is that of a sound in the open, above what is heard.
const MUFFLED_LEVEL_RANGE: RangeInclusive<f32> = 0.0..=1.0;
const MUFFLED_CUTOFF_RANGE: RangeInclusive<f32> = 100.0..=20_000.0;
const MUFFLED_LEVEL: f32 = 0.4;
const MUFFLED_CUTOFF: f32 = 800.0;

/// The settings of [`Voices`](crate::Voices), passed to each call. It
/// implements [`Settings`] under the name `audio`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioSettings {
    /// How loud everything is: the player's choice.
    pub volume: Volume,
    /// A second volume, 0 to 1, multiplied with [`volume`](Self::volume), so
    /// that whoever sets it cannot go above the player's choice.
    pub game_volume: f32,
    /// The echo of the surroundings.
    pub reverb: bool,
    /// Muffle the sounds that are behind blocks.
    pub occlusion: bool,
    /// What a sound behind blocks keeps of its gain, 0 to 1.
    pub muffled_level: f32,
    /// The cutoff of the low-pass of a sound behind blocks, in Hz, 100 to
    /// 20 000.
    pub muffled_cutoff: f32,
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
            game_volume: GAME_VOLUME,
            reverb: true,
            occlusion: true,
            muffled_level: MUFFLED_LEVEL,
            muffled_cutoff: MUFFLED_CUTOFF,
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

/// How a sound behind blocks is muffled, within the ranges.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Muffling {
    pub(crate) level: f32,
    pub(crate) cutoff: f32,
}

/// `value` as it is used: the fields are public and a visitor may write any
/// number, so it is clamped to `range`, and one that is not finite is taken as
/// `default`.
fn within(value: f32, range: RangeInclusive<f32>, default: f32) -> f32 {
    if value.is_finite() {
        value.clamp(*range.start(), *range.end())
    } else {
        default
    }
}

impl AudioSettings {
    /// What the sum of the sounds, echoes included, is multiplied by: the
    /// player's volume times the game's, so never above the player's.
    pub(crate) fn master_volume(&self) -> f32 {
        self.volume.factor() * within(self.game_volume, GAME_VOLUME_RANGE, GAME_VOLUME)
    }

    /// The muffling as it is used, whether or not `occlusion` is on.
    pub(crate) fn muffling(&self) -> Muffling {
        Muffling {
            level: within(self.muffled_level, MUFFLED_LEVEL_RANGE, MUFFLED_LEVEL),
            cutoff: within(self.muffled_cutoff, MUFFLED_CUTOFF_RANGE, MUFFLED_CUTOFF),
        }
    }

    /// The echo as it is used.
    pub(crate) fn echo(&self) -> Echo {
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
        visitor.slider(
            &Slider::new("game volume", GAME_VOLUME_RANGE, GAME_VOLUME),
            &mut self.game_volume,
        );
        self.game_volume = within(self.game_volume, GAME_VOLUME_RANGE, GAME_VOLUME);
        visitor.toggle("reverb", &mut self.reverb);
        visitor.toggle("occlusion", &mut self.occlusion);
        visitor.slider(
            &Slider::new("muffled level", MUFFLED_LEVEL_RANGE, MUFFLED_LEVEL),
            &mut self.muffled_level,
        );
        // On a linear scale the cutoffs that matter, under 2 000 Hz, would be
        // a tenth of the track.
        visitor.slider(
            &Slider {
                logarithmic: true,
                ..Slider::new("muffled cutoff (Hz)", MUFFLED_CUTOFF_RANGE, MUFFLED_CUTOFF)
            },
            &mut self.muffled_cutoff,
        );
        let muffling = self.muffling();
        self.muffled_level = muffling.level;
        self.muffled_cutoff = muffling.cutoff;
        visitor.slider(
            &Slider::new("echo level", LEVEL_RANGE, LEVEL),
            &mut self.echo_level,
        );
        visitor.slider(
            &Slider::new("echo shortest (s)", SHORTEST_RANGE, SHORTEST),
            &mut self.echo_shortest,
        );
        visitor.slider(
            &Slider::new("echo per metre (s)", PER_METRE_RANGE, PER_METRE),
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
        /// The sliders shown as logarithmic.
        logarithmic: Vec<&'static str>,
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

        fn slider(&mut self, slider: &Slider, value: &mut f32) {
            let Slider { label, default, .. } = slider;
            if slider.logarithmic {
                self.logarithmic.push(label);
            }
            let (low, high) = (slider.range.start(), slider.range.end());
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
                "game volume 1 in 0..1 (1)",
                "reverb true",
                "occlusion true",
                "muffled level 0.4 in 0..1 (0.4)",
                "muffled cutoff (Hz) 800 in 100..20000 (800)",
                "echo level 1 in 0..2 (1)",
                "echo shortest (s) 0.8 in 0.1..3 (0.8)",
                "echo per metre (s) 0.3 in 0..1 (0.3)",
                "microphone false",
                "microphone gain 100%",
            ]
        );
        assert_eq!(fields.logarithmic, ["muffled cutoff (Hz)"]);
        assert_eq!(settings, AudioSettings::default());
    }

    #[test]
    fn a_slid_value_lands_and_a_wild_one_is_clamped() {
        // Written into every slider; then the echo's level, shortest and per
        // metre, the game's volume and the muffled level and cutoff.
        for (written, [level, shortest, per_metre, game, muffled, cutoff]) in [
            (0.5, [0.5, 0.5, 0.5, 0.5, 0.5, 100.0]),
            (9.0, [2.0, 3.0, 1.0, 1.0, 1.0, 100.0]),
            (30_000.0, [2.0, 3.0, 1.0, 1.0, 1.0, 20_000.0]),
            (-9.0, [0.0, 0.1, 0.0, 0.0, 0.0, 100.0]),
            (f32::NAN, [1.0, 0.8, 0.3, 1.0, 0.4, 800.0]),
            (f32::INFINITY, [1.0, 0.8, 0.3, 1.0, 0.4, 800.0]),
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
                game_volume: game,
                muffled_level: muffled,
                muffled_cutoff: cutoff,
                ..AudioSettings::default()
            };
            assert_eq!(settings, expected, "{written}");
        }
    }

    #[test]
    #[allow(clippy::float_cmp)] // a clamp or a fallback gives the constant itself
    fn a_wild_field_is_guarded_where_it_is_used() {
        // Written past any visitor, as the fields are public.
        for (written, game, level, cutoff) in [
            (-9.0, 0.0, 0.0, 100.0),
            (30_000.0, 1.0, 1.0, 20_000.0),
            (f32::NAN, 1.0, 0.4, 800.0),
            (f32::NEG_INFINITY, 1.0, 0.4, 800.0),
        ] {
            let settings = AudioSettings {
                game_volume: written,
                muffled_level: written,
                muffled_cutoff: written,
                ..AudioSettings::default()
            };
            let muffling = settings.muffling();
            assert_eq!(
                [settings.master_volume(), muffling.level, muffling.cutoff],
                [game, level, cutoff],
                "{written}"
            );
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
