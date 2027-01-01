//! What a game says of the terrain it wants generated (ADR 0018, 0025).

use crate::{BlockId, SeaDef, StageUse};

/// The seed of a world, what its land is made of and which of the game's stages
/// write on it.
///
/// Two definitions that differ only in settings brought to the same value by
/// their ranges generate the same world.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldGenDef {
    /// The world's seed: every stage's seeds come from it.
    pub seed: u64,
    /// What the land is made of.
    pub land: Land,
    /// The stages of the game's that run ([`Setup::stage`](crate::Setup::stage)),
    /// each at most once: those before the trees and then those after them, each
    /// in the order listed. Which ones, their versions, order, places and
    /// values are part of the terrain: a change of any shows another one, with
    /// its own edits (ADR 0057). One not listed does not exist for the world.
    pub stages: Vec<StageUse>,
}

/// What the land of a world is made of (ADR 0049), which picks the engine's
/// stage of generation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Land {
    /// Hills of one kind everywhere, from these settings.
    Hills(TerrainDef),
    /// Every biome the game declared
    /// ([`Setup::biome`](crate::Setup::biome)), placed at this scale. A game
    /// that declared none gets
    /// [`StreamError::NoBiomes`](crate::StreamError::NoBiomes).
    Biomes(BiomeLayout),
    /// Nothing, for a world made by the game's stages alone (ADR 0055): air, and
    /// no ground to ask for.
    Empty,
}

/// The scale of the climate's zones, of the blend between biomes and of the
/// trees, and the sea, which can change in any tick. A setting outside its
/// range is clamped to it, and a NaN becomes the minimum, but for the sea's
/// share ([`SeaDef::share`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiomeLayout {
    /// The width of the largest zones of climate, in blocks, 64..=65 536: the
    /// wavelength of the first octave of its noise.
    pub size: f32,
    /// How far in climate beyond the nearest biome another still shapes the
    /// ground, in units of climate, 0.01..=1.
    pub blend: f32,
    /// A factor on the density of every tree
    /// ([`Setup::tree`](crate::Setup::tree)), 0..=4: 1 is as declared, 0 is a
    /// land without trees, which is also what a game that declared none has.
    pub trees: f32,
    /// The sea, if the land has one (ADR 0054). There is one sea and one
    /// level, and only a land of biomes has it.
    pub sea: Option<SeaDef>,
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
