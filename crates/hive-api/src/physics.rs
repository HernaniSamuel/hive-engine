//! Rays and boxes: what a game asks the engine about the blocks around it
//! (ADR 0022, 0026). The engine computes the answers.

use glam::Vec3;

use crate::WorldPos;

/// A half line through the world, in blocks, up to a length.
///
/// A block holds the points from its [`WorldPos`] up to, not including, one
/// more on each axis. So a ray whose origin lies on the plane between two
/// blocks starts in the one on the positive side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    /// Where the ray starts, in world coordinates.
    pub origin: Vec3,
    /// Where it goes. Only the direction matters, not the length.
    pub direction: Vec3,
    /// How far it goes, in blocks, at most 1024: a longer reach is cut to it.
    pub reach: f32,
}

/// The first block a [`Ray`] meets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayHit {
    /// The block hit: one that is not air.
    pub block: WorldPos,
    /// The block the ray crossed just before, which shares a face with
    /// [`block`](Self::block): where a block placed against it goes. `None` if
    /// the ray starts inside `block`.
    pub before: Option<WorldPos>,
    /// How far along the ray `block` begins, in blocks; 0 if the ray starts
    /// inside it.
    pub distance: f32,
}

/// A move of an upright box: where it is, how large, and how far to move it.
///
/// The box holds the space between its edges. Touching a block is not
/// overlapping it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxMove {
    /// The middle of the base of the box, in world coordinates, each axis
    /// within ±2^45.
    pub position: Vec3,
    /// The full extents of the box, in blocks, each from 1/16 to 16.
    pub size: Vec3,
    /// How far to move it. Each axis is cut to ±1024.
    pub motion: Vec3,
}

/// Where a [`BoxMove`] ended.
#[derive(Debug, Clone, Copy, PartialEq)]
// One flag per axis and one for the ground, as ADR 0026 gives the result.
#[allow(clippy::struct_excessive_bools)]
pub struct Moved {
    /// The middle of the base of the box after the move; as given if the box
    /// did not [start](Self::start) free.
    pub position: Vec3,
    /// A block, or a chunk that is not loaded, stopped the box on x.
    pub stopped_x: bool,
    /// The same on y: a floor or a ceiling.
    pub stopped_y: bool,
    /// The same on z.
    pub stopped_z: bool,
    /// The box stands on a block: the motion was not upwards, its base is
    /// exactly on top of a block and not on a chunk that is not loaded alone.
    pub on_ground: bool,
    /// How the box was before moving. Only a [`MoveStart::Free`] box moves.
    pub start: MoveStart,
}

/// How a box was where a [`BoxMove`] found it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveStart {
    /// It overlapped no block and only loaded chunks: it moved.
    Free,
    /// It overlapped a block that is not air.
    InsideBlock,
    /// It overlapped a chunk that is not loaded, whatever else it overlapped.
    NotLoaded,
    /// The position, size or motion was not finite, or the position or size
    /// was out of range.
    Invalid,
}
