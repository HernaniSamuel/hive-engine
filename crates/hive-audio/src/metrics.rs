//! The names of the metrics of sound (contract 5). Whoever drives the two
//! halves of the mixer records them: this crate reads no clock.

use hive_diagnostics::Metric;

/// The time the main thread spent on sound in a frame.
pub const AUDIO: Metric = Metric::new("audio");

/// The longest [`Mixer::render`](crate::Mixer::render) since the last frame,
/// on the device's thread.
pub const AUDIO_MIX: Metric = Metric::new("audio.mix");

/// How many sounds are under way, as [`Voices::playing`](crate::Voices::playing)
/// counts them.
pub const AUDIO_VOICES: Metric = Metric::new("audio.voices");

/// The loudness of the player's voice, in percent: a gauge.
pub const AUDIO_VOICE: Metric = Metric::new("audio.voice");
