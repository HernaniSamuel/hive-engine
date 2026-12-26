//! What a game says of the terrain it wants generated (ADR 0018, 0025).

use crate::BlockId;

/// The seed of a world and the settings of the engine's stages of generation.
///
/// Two definitions that differ only in settings brought to the same value by
/// their ranges generate the same world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldGenDef {
    /// The world's seed: every stage's seeds come from it.
    pub seed: u64,
    /// The settings of the stage `hive:terrain`.
    pub terrain: TerrainDef,
}

/// The settings of the terrain stage: hills of one height per column.
///
/// The height of the column at `(x, z)` is
/// `floor(base_height + amplitude * noise)`, with the noise in -1..=1, so it
/// stays within `amplitude` of `base_height`, rounded down. The block at that
/// height is `surface`, the `soil_depth` blocks under it are `soil`, and every
/// block below is `rock`, without end. Above it the stage writes nothing.
///
/// A setting outside its range is clamped to it, and a NaN becomes the
/// minimum: the engine brings them in when the terrain is asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainDef {
    /// The height the hills rise from and fall below, in blocks,
    /// -65 536..=65 536.
    pub base_height: f32,
    /// How far a height can be from `base_height`, in blocks, 0..=4096.
    pub amplitude: f32,
    /// The width of the largest hills, in blocks, 1..=65 536: the wavelength
    /// of the first octave of the noise.
    pub wavelength: f32,
    /// Layers of noise, 1..=8, each with half the wavelength of the last.
    pub octaves: u8,
    /// Each octave's strength over the last's, 0..=1: how much fine detail.
    pub roughness: f32,
    /// Blocks of `soil` under the surface, 0..=32.
    pub soil_depth: u8,
    /// The top block of each column.
    pub surface: BlockId,
    /// The blocks just under the surface.
    pub soil: BlockId,
    /// Everything deeper.
    pub rock: BlockId,
}
