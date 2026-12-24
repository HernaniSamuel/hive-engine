//! `hive-assets`, the data layer that turns the bytes of a game's asset files
//! into what the engine draws and plays from: block textures, PNGs declared by
//! the game (ADR 0016), and sounds, WAV files (ADR 0027).
//!
//! This crate is layer 1. It depends on no HIVE crate, only on `png` and
//! `hound`, and builds for native and web alike. It implements no contract of
//! `docs/ARCHITECTURE.md`; it is data that the layers above fill and use:
//! `hive-render` uploads the textures.
//!
//! # What it does
//!
//! - [`TextureImage`]: one square, opaque, sRGB picture, decoded from PNG
//!   bytes ([`TextureImage::from_png`]) or taken as RGBA8
//!   ([`TextureImage::from_rgba8`]).
//! - [`TextureArray`]: pictures of one size as the layers of a texture array,
//!   each with its mip levels down to 1x1, averaged in linear light on the CPU.
//!   One layer can be replaced, for hot reload.
//! - [`TextureError`]: why a picture or an array was refused.
//! - [`SoundClip`]: one mono sound, decoded from the bytes of a WAV file of
//!   16-bit PCM ([`SoundClip::from_wav`]) or taken as 16-bit samples
//!   ([`SoundClip::from_pcm16`]). [`SoundError`] says why one was refused.
//!
//! # What it deliberately does not do
//!
//! - It reads no file and watches none: it is given bytes (`hive-platform`
//!   reads and watches).
//! - It knows no names, ids or blocks: a layer is a position in the list it is
//!   given (`hive-world` numbers textures, `hive` puts them in that order).
//! - It knows no GPU: `hive-render` uploads the bytes.
//! - It has no shaders: they stay in `hive-render`, beside the Rust layouts
//!   each one depends on.
//! - No transparency, mixed sizes, color profiles (a PNG is read as sRGB,
//!   whatever it names) or picture formats other than PNG.
//! - It plays no sound and resamples none: whoever mixes does (`hive-audio`,
//!   ADR 0028).
//! - No sound of more than one channel, of samples other than 16-bit PCM, or
//!   compressed.
//!
//! # Invariants
//!
//! - A [`TextureImage`] is square, its side a power of two in
//!   `1..=`[`MAX_SIDE`], and every alpha in it is 255.
//! - All layers of a [`TextureArray`] have one side, there are at most
//!   [`MAX_LAYERS`] of them, and mip level `n` of a layer holds
//!   `(side >> n)^2` RGBA8 sRGB pixels, rows top to bottom.
//! - A [`SoundClip`] has at least one sample, each in `-1.0..1.0`, and a rate
//!   in [`MIN_RATE`]`..=`[`MAX_RATE`].

mod array;
mod error;
mod image;
mod sound;

pub use array::{MAX_LAYERS, TextureArray};
pub use error::TextureError;
pub use image::{MAX_SIDE, TextureImage};
pub use sound::{MAX_RATE, MIN_RATE, SoundClip, SoundError};
