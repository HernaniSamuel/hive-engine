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
    /// How much of the sky covers the frame's clear color: 0 is no sky at all,
    /// 1 the sky alone (ADR 0048, as are all that follow). While it is over 0
    /// the light on the blocks goes towards the body in the same measure.
    ///
    /// The settings of the sky, from this one to the last, are glided by the
    /// engine between two ticks. A color is three settings, its sRGB
    /// channels.
    SkyAmount,
    /// The red of the color level with the camera, and below it.
    HorizonRed,
    /// The green of the horizon.
    HorizonGreen,
    /// The blue of the horizon.
    HorizonBlue,
    /// The red of the color straight up.
    ZenithRed,
    /// The green of the zenith.
    ZenithGreen,
    /// The blue of the zenith.
    ZenithBlue,
    /// How much of the layer of clouds is cloud: 0 none, 1 no gap.
    CloudCover,
    /// The altitude of the layer of clouds in the world, in metres.
    CloudHeight,
    /// The size of a cell of the clouds' pattern, in metres.
    CloudSize,
    /// The grey of a cloud, an sRGB value.
    CloudBrightness,
    /// The wind that moves the clouds along x, in metres per second.
    WindX,
    /// The wind along z, in metres per second.
    WindZ,
    /// The heading of the sun or black hole, in degrees: 0 is towards -Z and
    /// positive turns left.
    BodyHeading,
    /// The elevation of the body, in degrees. It goes all the way round, past
    /// the zenith and down the other side, so that an orbit is one growing
    /// number: wrap it, since a value out of range is clamped.
    BodyElevation,
    /// The radius of the body's disc, as an angle in degrees; 0 is no body.
    BodySize,
    /// The red of the sun's disc and glow, or of the hole's ring.
    BodyRed,
    /// The green of the body's color.
    BodyGreen,
    /// The blue of the body's color.
    BodyBlue,
    /// What the body is: 0 a sun, 1 a black hole, between them a mix.
    BodyHole,
    /// How far the sky bends around the body, in radii of the disc; 0 not at
    /// all.
    BodyBend,
}

/// [`Setting::ALL`] from a list of the variants of [`Setting`], and a `match`
/// over the same list with no other arm: a variant left out of it does not
/// compile.
macro_rules! settings {
    ($($setting:ident),* $(,)?) => {
        impl Setting {
            /// Every setting, in the order of the variants, which is that of the
            /// numbers on the wire.
            pub const ALL: [Self; 28] = [$(Self::$setting),*];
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
    SkyAmount,
    HorizonRed,
    HorizonGreen,
    HorizonBlue,
    ZenithRed,
    ZenithGreen,
    ZenithBlue,
    CloudCover,
    CloudHeight,
    CloudSize,
    CloudBrightness,
    WindX,
    WindZ,
    BodyHeading,
    BodyElevation,
    BodySize,
    BodyRed,
    BodyGreen,
    BodyBlue,
    BodyHole,
    BodyBend,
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
            Self::SkyAmount => "sky_amount",
            Self::HorizonRed => "horizon_red",
            Self::HorizonGreen => "horizon_green",
            Self::HorizonBlue => "horizon_blue",
            Self::ZenithRed => "zenith_red",
            Self::ZenithGreen => "zenith_green",
            Self::ZenithBlue => "zenith_blue",
            Self::CloudCover => "cloud_cover",
            Self::CloudHeight => "cloud_height",
            Self::CloudSize => "cloud_size",
            Self::CloudBrightness => "cloud_brightness",
            Self::WindX => "wind_x",
            Self::WindZ => "wind_z",
            Self::BodyHeading => "body_heading",
            Self::BodyElevation => "body_elevation",
            Self::BodySize => "body_size",
            Self::BodyRed => "body_red",
            Self::BodyGreen => "body_green",
            Self::BodyBlue => "body_blue",
            Self::BodyHole => "body_hole",
            Self::BodyBend => "body_bend",
        }
    }

    /// The values the setting can have, both ends included. A finite value
    /// outside it is clamped to it.
    pub const fn range(self) -> RangeInclusive<f32> {
        // Those of the sliders of the debug panel, which show the same values.
        match self {
            Self::EchoLevel => 0.0..=2.0,
            Self::EchoShortest => 0.1..=3.0,
            Self::EchoPerMetre
            | Self::MuffledLevel
            | Self::GameVolume
            | Self::SkyAmount
            | Self::HorizonRed
            | Self::HorizonGreen
            | Self::HorizonBlue
            | Self::ZenithRed
            | Self::ZenithGreen
            | Self::ZenithBlue
            | Self::CloudCover
            | Self::CloudBrightness
            | Self::BodyRed
            | Self::BodyGreen
            | Self::BodyBlue
            | Self::BodyHole => 0.0..=1.0,
            Self::MuffledCutoff => 100.0..=20_000.0,
            Self::SaveInterval => 1.0..=60.0,
            Self::CloudHeight => 0.0..=4096.0,
            Self::CloudSize => 50.0..=2000.0,
            Self::WindX | Self::WindZ => -100.0..=100.0,
            Self::BodyHeading | Self::BodyElevation => -180.0..=180.0,
            Self::BodySize => 0.0..=30.0,
            Self::BodyBend => 0.0..=4.0,
        }
    }

    /// The value when no game asks for another.
    #[expect(
        clippy::match_same_arms,
        reason = "two values that happen to be equal are not one value"
    )]
    pub const fn default_value(self) -> f32 {
        // What the engine does with no game asking: `hive-audio`'s and the
        // save's own defaults. The sky's are those of the M19 plan; the two
        // of the body's place are the direction of the engine's fixed light,
        // (0.3, 1, 0.5), so that a game that asks for the sky alone keeps its
        // light.
        match self {
            Self::EchoLevel | Self::GameVolume => 1.0,
            Self::EchoShortest => 0.8,
            Self::EchoPerMetre => 0.3,
            Self::MuffledLevel => 0.4,
            Self::MuffledCutoff => 800.0,
            Self::SaveInterval => 5.0,
            Self::SkyAmount | Self::WindX | Self::WindZ | Self::BodyHole | Self::BodyBend => 0.0,
            Self::HorizonRed => 0.72,
            Self::HorizonGreen => 0.84,
            Self::HorizonBlue | Self::CloudBrightness => 0.95,
            Self::ZenithRed => 0.16,
            Self::ZenithGreen => 0.36,
            Self::ZenithBlue => 0.72,
            Self::CloudCover => 0.4,
            Self::CloudHeight => 800.0,
            Self::CloudSize => 400.0,
            Self::BodyHeading => -149.04,
            Self::BodyElevation => 59.75,
            Self::BodySize => 2.0,
            Self::BodyRed => 1.0,
            Self::BodyGreen => 0.85,
            Self::BodyBlue => 0.6,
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
