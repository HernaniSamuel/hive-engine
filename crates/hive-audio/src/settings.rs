//! The settings of sound (contract 4): what the debug panel can change.

use hive_diagnostics::{Settings, SettingsVisitor};

/// The settings of [`Voices`](crate::Voices), passed to each call. It
/// implements [`Settings`] under the name `audio`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioSettings {
    /// How loud everything is.
    pub volume: Volume,
    /// The echo of the surroundings.
    pub reverb: bool,
    /// Muffle the sounds that are behind blocks.
    pub occlusion: bool,
}

impl Default for AudioSettings {
    /// Everything on, at full volume.
    fn default() -> Self {
        Self {
            volume: Volume::Full,
            reverb: true,
            occlusion: true,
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

#[cfg(test)]
mod tests {
    use std::ops::RangeInclusive;
    use std::time::Duration;

    use hive_diagnostics::{Metric, Quality};

    use super::*;

    /// Records what it is shown and, if told to, writes into the choice.
    #[derive(Default)]
    struct Fields {
        write: Option<usize>,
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

        fn slider(&mut self, label: &'static str, _: RangeInclusive<f32>, _: f32, _: &mut f32) {
            self.seen.push(label.to_owned());
        }
    }

    #[test]
    fn the_group_is_audio_and_lists_volume_reverb_and_occlusion() {
        let mut settings = AudioSettings::default();
        assert_eq!(settings.name(), "audio");
        let mut fields = Fields::default();
        settings.visit(&mut fields);
        assert_eq!(
            fields.seen,
            ["volume 100%", "reverb true", "occlusion true"]
        );
        assert_eq!(settings, AudioSettings::default());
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
