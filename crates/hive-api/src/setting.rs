//! The engine's values a game may ask for while it runs (ADR 0038): which they
//! are, their names, ranges and defaults, and why one is refused.
//!
//! A game asks in `tick`, with [`World::set_setting`](crate::World::set_setting)
//! or [`World::set_settings`](crate::World::set_settings). The values are what
//! shapes how the game looks, sounds and feels, and how often it is saved; what
//! is the player's alone (the microphone, the player's volume, vsync, time
//! budgets, debug views) has no [`Setting`].

use std::fmt;
use std::ops::RangeInclusive;

/// A value of the engine that a game may ask for.
///
/// It crosses the module boundary as one byte, its position in [`ALL`](Self::ALL),
/// so a new one goes at the end (ADR 0038).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Setting {
    /// How loud the echo of the surroundings is, as a factor of the engine's
    /// estimate.
    EchoLevel,
    /// The shortest the echo rings, in seconds.
    EchoShortest,
    /// The seconds the echo rings longer for each metre of the place's size.
    EchoPerMetre,
    /// How loud a sound behind blocks is, as a factor of a clear one.
    MuffledLevel,
    /// The frequency above which a sound behind blocks is cut, in hertz.
    MuffledCutoff,
    /// The game's volume, which multiplies the player's and so never raises it.
    GameVolume,
    /// The seconds between two saves the engine makes by itself (ADR 0032).
    SaveInterval,
}

/// [`Setting::ALL`] from a list of the variants of [`Setting`], and a `match`
/// over the same list with no other arm: a variant left out of it does not
/// compile.
macro_rules! settings {
    ($($setting:ident),* $(,)?) => {
        impl Setting {
            /// Every setting, in the order of the variants, which is that of the
            /// numbers on the wire.
            pub const ALL: [Self; 7] = [$(Self::$setting),*];
        }

        const _: fn(Setting) = |setting| match setting {
            $(Setting::$setting => {})*
        };
    };
}

settings![
    EchoLevel,
    EchoShortest,
    EchoPerMetre,
    MuffledLevel,
    MuffledCutoff,
    GameVolume,
    SaveInterval,
];

impl Setting {
    /// The setting's name, for messages: `echo_level`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::EchoLevel => "echo_level",
            Self::EchoShortest => "echo_shortest",
            Self::EchoPerMetre => "echo_per_metre",
            Self::MuffledLevel => "muffled_level",
            Self::MuffledCutoff => "muffled_cutoff",
            Self::GameVolume => "game_volume",
            Self::SaveInterval => "save_interval",
        }
    }

    /// The values the setting can have, both ends included. A finite value
    /// outside it is clamped to it.
    pub const fn range(self) -> RangeInclusive<f32> {
        // Those of the sliders of the debug panel, which show the same values.
        match self {
            Self::EchoLevel => 0.0..=2.0,
            Self::EchoShortest => 0.1..=3.0,
            Self::EchoPerMetre | Self::MuffledLevel | Self::GameVolume => 0.0..=1.0,
            Self::MuffledCutoff => 100.0..=20_000.0,
            Self::SaveInterval => 1.0..=60.0,
        }
    }

    /// The value when no game asks for another.
    pub const fn default_value(self) -> f32 {
        // What the engine does with no game asking: `hive-audio`'s and the
        // save's own defaults.
        match self {
            Self::EchoLevel | Self::GameVolume => 1.0,
            Self::EchoShortest => 0.8,
            Self::EchoPerMetre => 0.3,
            Self::MuffledLevel => 0.4,
            Self::MuffledCutoff => 800.0,
            Self::SaveInterval => 5.0,
        }
    }
}

/// Why [`World::set_setting`](crate::World::set_setting) or
/// [`World::set_settings`](crate::World::set_settings) refused a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingError {
    /// The value asked for this setting is NaN or infinite.
    NotFinite(Setting),
}

impl fmt::Display for SettingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFinite(setting) => {
                write!(f, "the value for {} is not finite", setting.name())
            }
        }
    }
}

impl std::error::Error for SettingError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_has_a_name_of_its_own_and_a_default_in_its_range() {
        for (number, setting) in Setting::ALL.into_iter().enumerate() {
            // What the wire relies on: the number is the place in `ALL`.
            assert_eq!(setting as usize, number);
            assert!(
                setting.range().contains(&setting.default_value()),
                "{setting:?}"
            );
            let same = Setting::ALL.iter().filter(|s| s.name() == setting.name());
            assert_eq!(same.count(), 1, "{setting:?}");
        }
    }
}
