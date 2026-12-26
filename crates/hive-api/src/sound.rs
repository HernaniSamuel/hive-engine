//! Sounds in the Game API (ADR 0027): how a game declares them and asks for
//! one to be played. Nothing here plays or decodes anything.

use std::fmt;

use glam::Vec3;

/// The most sounds a game declares (the plan of M10a); far below what a
/// [`SoundId`] could number.
pub const MAX_SOUNDS: usize = 1024;

/// A sound as declared: its name and the bytes of its file (ADR 0027).
///
/// [`sound!`](crate::sound!) builds one from a file of the game's crate.
///
/// [`Setup::sound`](crate::Setup::sound) checks the name and the number of
/// sounds, not the file, and a headless build never looks at it. A sound that
/// can be played is a WAV file of 16-bit PCM with one channel, at 8000 to
/// 96 000 Hz, holding at least one sample.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoundDef {
    /// The name, `namespace:name`; the `hive` namespace is the engine's.
    pub name: String,
    /// The bytes of a WAV file.
    pub wav: Vec<u8>,
}

/// A declared sound, as [`Setup::sound`](crate::Setup::sound) numbers them:
/// from 0, in declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SoundId(u16);

impl SoundId {
    /// The handle of the sound at position `index` of the declarations. One
    /// can be made from any number; [`World::play_sound`](crate::World::play_sound) refuses an id past the
    /// declared sounds.
    pub const fn new(index: u16) -> Self {
        Self(index)
    }

    /// The id as an index, for tables a game or a system keeps per sound, and
    /// into the engine's list of the game's sounds.
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// A request to play a sound once, made with
/// [`World::play_sound`](crate::World::play_sound).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoundPlay {
    /// The sound.
    pub sound: SoundId,
    /// Where it comes from, in world space.
    pub position: Vec3,
    /// What the samples of the file are multiplied by, clamped to 0..=4.
    pub volume: f32,
    /// How fast the file is played, clamped to 0.25..=4: 2 is an octave up
    /// and half as long.
    pub pitch: f32,
}

/// Why [`World::play_sound`](crate::World::play_sound) refused a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayError {
    /// The id is past the sounds this game declared.
    UnknownSound(SoundId),
    /// The position, the volume or the pitch is NaN or infinite.
    NotFinite,
}

impl fmt::Display for PlayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownSound(id) => {
                write!(f, "sound id {} is not one the game declared", id.index())
            }
            Self::NotFinite => write!(f, "the position, volume or pitch is not finite"),
        }
    }
}

impl std::error::Error for PlayError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_play_errors_say_what_is_wrong() {
        assert_eq!(
            PlayError::UnknownSound(SoundId::new(7)).to_string(),
            "sound id 7 is not one the game declared"
        );
        assert_eq!(
            PlayError::NotFinite.to_string(),
            "the position, volume or pitch is not finite"
        );
    }

    #[test]
    fn the_sound_macro_embeds_the_file() {
        // Any file of this crate will do: the macro does not read it as a WAV.
        let def = crate::sound!("game:manifest", "Cargo.toml");
        assert_eq!(def.name, "game:manifest");
        assert_eq!(def.wav, include_bytes!("../Cargo.toml"));
    }
}
