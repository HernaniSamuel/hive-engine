//! What a game declares of a tree (ADRs 0051 and 0052), with
//! [`Setup::tree`](crate::Setup::tree): its trunk, its crown, how far it keeps
//! from other trees, what it stands on and the biomes it grows in. The engine
//! places the trees of a world of [`Land::Biomes`](crate::Land::Biomes) from
//! them; hills have none.

use crate::BlockId;

/// A tree as declared. Every block it names must be a block declared before it,
/// in the same `init`; `hive:air` is refused.
///
/// The numbers out of their ranges are brought into them as the tree is used,
/// as those of a [`TerrainDef`](crate::TerrainDef) are: a highest height below
/// the lowest is the lowest.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeDef {
    /// The name, `namespace:name`; the `hive` namespace is the engine's. It
    /// orders the trees and seeds their places, so renaming one moves it.
    pub name: String,
    /// The block of the trunk.
    pub trunk: BlockId,
    /// The lowest and highest trunk, in blocks, 1..=64. The engine draws the
    /// height of each tree between them.
    pub height: [u8; 2],
    /// The leaves around the top, if any.
    pub crown: Option<Crown>,
    /// The blocks to any other trunk, 1..=32: no other tree's trunk is nearer,
    /// horizontally, than the larger of the two spacings.
    pub spacing: u8,
    /// The surface blocks the tree stands on, at most 16; empty: any but air.
    pub on: Vec<BlockId>,
    /// The biomes it grows in, at most 64. A biome that no module declared is
    /// no error: the engine warns in the log and leaves it out.
    pub grows: Vec<Growth>,
}

/// The leaves of a [`TreeDef`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crown {
    /// The block of the leaves.
    pub leaves: BlockId,
    /// Their shape.
    pub shape: CrownShape,
}

/// The shape of a [`Crown`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrownShape {
    /// A ball centred on the trunk's top block.
    Ball {
        /// Its radius in blocks, 1..=16.
        radius: u8,
    },
    /// A cone that ends one block above the trunk, its layers narrower
    /// upwards.
    Cone {
        /// The radius its layers widen to downwards, in blocks, 1..=16. Layer
        /// `k`, counted down from 0 just above the trunk to `height`, has
        /// radius `radius * k / height`, rounded down, and one block less where
        /// `k` is even and that is above 1. So with an even `height` and a
        /// `radius` above 1, the widest layer is `radius - 1`.
        radius: u8,
        /// The blocks from its lowest layer up to the one above the trunk,
        /// 1..=64.
        height: u8,
    },
}

/// A biome a [`TreeDef`] grows in.
#[derive(Clone, Debug, PartialEq)]
pub struct Growth {
    /// The name of the biome, which any module may declare.
    pub biome: String,
    /// The places tried for the tree in the ground of a chunk, 32 × 32
    /// columns, 0..=64. The distance between trees takes some away. A biome
    /// named twice adds up.
    pub density: f32,
}
