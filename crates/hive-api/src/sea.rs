//! What a game says of the sea of a world of biomes (ADR 0053, 0054).

use crate::BlockId;

/// A sea of a land of biomes ([`BiomeLayout::sea`](crate::BiomeLayout::sea)),
/// which can change in any tick. It is a field of its own: below 0 is sea, the
/// land near the shore is pulled to the level, and water stands over any ground
/// below the level, so low land inland is a lake.
///
/// A setting outside its range is clamped to it, and a NaN becomes the
/// minimum, except for `share`. Every setting that changes the terrain makes
/// another terrain, with its own edits (ADR 0031); without a sea the terrain
/// is the one from before there was one.
///
/// The three blocks must be ones the game declared, or [`BlockId::AIR`],
/// whatever the share: see [`World::stream`](crate::World::stream).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeaDef {
    /// The height of the top block of the water, rounded down,
    /// -65 536..=65 536.
    pub level: f32,
    /// About how much of the world is sea, 0.05..=0.95. 0, a negative number
    /// or a NaN means no sea.
    pub share: f32,
    /// How large seas and continents are: the wavelength of the first octave
    /// of the sea's noise, in blocks, 64..=65 536.
    pub size: f32,
    /// The blocks from the shore to land at its full height, 1..=4096.
    pub coast: f32,
    /// How deep the open sea is, in blocks, 1..=4096.
    pub depth: f32,
    /// The blocks above the level that can be beach, 0..=32.
    pub beach_height: u8,
    /// The block of the water; air leaves the sea's bed dry.
    pub water: BlockId,
    /// The top blocks of ground under water.
    pub floor: BlockId,
    /// The top blocks of the beach.
    pub beach: BlockId,
}
