//! `hive-audio`, the sounds a player hears: our own mixer (ADR 0028), which
//! places each sound around a listener and fills buffers of samples for
//! whoever owns the sound device.
//!
//! This crate is layer 2: it depends on `hive-assets` (the [`SoundClip`]s it
//! plays), `hive-diagnostics` (settings and metric names) and `glam`. It is
//! the presentation side of the sounds games ask for (ADR 0027); no contract of
//! `docs/ARCHITECTURE.md` is its own, and it follows contracts 4 (settings) and
//! 5 (metrics).
//!
//! [`SoundClip`]: hive_assets::SoundClip
//!
//! # What it does
//!
//! [`channel`] gives the two halves of a mixer:
//!
//! - [`Voices`] stays on the main thread: [`Voices::play`] starts a sound at a
//!   position, and [`Voices::update`], once a frame, says again how each sound
//!   under way is heard from where the listener is now.
//! - [`Mixer`] goes to the device's thread: [`Mixer::render`] fills
//!   interleaved samples, resampling, panning, muffling, summing and adding
//!   the reverb, a feedback delay network.
//!
//! The player's voice (ADR 0029) comes in through a ring that neither side
//! waits on: [`Voices::microphone`] gives a [`MicrophoneJack`], which makes,
//! once the capture's rate is known, the [`MicrophoneFeed`] that the capture's
//! thread writes to. The mixer reads it at a speed corrected by at most 0.5 %,
//! so that the two devices' clocks stay together, and gives it to the reverb
//! alone. [`Voices::take_loudness`] says how loud it was.
//!
//! [`Room`] turns the distances to the blocks around the listener, which the
//! caller casts for it, into the [`RoomSound`] that [`Voices::update`] takes,
//! as strong and long as [`AudioSettings`] says.
//!
//! [`AudioSettings`] is what can be changed while it runs: the player's volume
//! and a second one that only lowers it, how a sound behind blocks is muffled,
//! the echo and the microphone.
//!
//! # What it deliberately does not do
//!
//! - It opens no device, reads no clock and has no `cfg`: the same code runs on
//!   native and web, and tests render sound with no sound card.
//! - It captures nothing, and never plays, keeps beyond its ring or hands out
//!   the microphone's samples.
//! - It casts no ray: the caller says whether a position is behind blocks.
//! - No sound that loops, stops or moves (ADR 0027), no delay between the ears
//!   and no Doppler. Blocks do not differ in how much sound they absorb.
//!
//! # Invariants
//!
//! - At most 64 sounds at once; one more is not played. Heard up to 48 m.
//! - [`Mixer::render`] neither allocates, locks, waits nor panics. It frees no
//!   clip as long as the caller keeps the clips it plays.
//! - Every sample rendered is in `-1.0..=1.0`.
//! - [`MicrophoneFeed::write`] neither allocates, locks, waits nor panics.
//! - The voice fades out and in again where the ring runs dry, holds too much
//!   or gets a new feed: it never clicks.
//! - Nothing jumps while a sound plays: gains, cutoffs and the volume approach
//!   their targets over some 10 ms, the reverb's wet level and decay over some
//!   100 ms.
//! - The reverb is stable at any [`RoomSound`], and reaches exact silence once
//!   nothing feeds it.

mod metrics;
mod microphone;
mod mixer;
mod reverb;
mod room;
mod settings;
mod shared;
mod voices;

pub use metrics::{AUDIO, AUDIO_MIX, AUDIO_VOICE, AUDIO_VOICES};
pub use microphone::{MicrophoneFeed, MicrophoneJack};
pub use mixer::Mixer;
pub use room::Room;
pub use settings::{AudioSettings, MicrophoneGain, Volume};
pub use voices::{Hearing, RoomSound, Voices, channel};
