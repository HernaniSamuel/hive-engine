//! What a game declares of a biome (ADR 0049), with
//! [`Setup::biome`](crate::Setup::biome): its climate, the shape and blocks of
//! its land and, optionally, other blocks above a height. A world is made of
//! them when its terrain asks for [`Land::Biomes`](crate::Land::Biomes).

use crate::{BlockId, Color, TerrainDef};

/// Where a biome stands in climate. The engine gives each column of a world the
/// biome whose climate is nearest to the column's (ADR 0050).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Climate {
    /// How hot, 0..=1.
    pub temperature: f32,
    /// How wet, 0..=1.
    pub humidity: f32,
}

/// The blocks of a biome's columns that reach a height, such as snow on the
/// top of mountains.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HighGround {
    /// The height, in blocks, -65 536..=65 536: a column at least this high
    /// uses these blocks instead of its biome's surface and soil.
    pub from: f32,
    /// The top block of such a column.
    pub surface: BlockId,
    /// The blocks just under it, `soil_depth` of them.
    pub soil: BlockId,
}

/// A biome as declared. Every block it names must be `hive:air` or a block
/// declared before it, in the same `init`.
///
/// The settings out of their ranges are brought into them as the biome is used,
/// as those of a [`TerrainDef`] are. Two biomes of one climate are allowed: both
/// shape the height, in equal parts, and only the one of the first name gives
/// its blocks.
#[derive(Clone, Debug, PartialEq)]
pub struct BiomeDef {
    /// The name, `namespace:name`; the `hive` namespace is the engine's. It
    /// orders the biomes and seeds its hills, so renaming one changes them.
    pub name: String,
    /// The color of the biome on the engine's debug map, linear RGB. It changes
    /// no block.
    pub color: Color,
    /// Where the biome stands in climate.
    pub climate: Climate,
    /// The shape of its hills and the blocks of its land.
    pub land: TerrainDef,
    /// Other blocks above a height.
    pub high: Option<HighGround>,
}
