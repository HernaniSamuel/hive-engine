//! The three coordinate spaces and the conversions between them.
//!
//! A block is named by a [`WorldPos`], a chunk by a [`ChunkPos`] and a block
//! inside its chunk by a [`LocalPos`]. Mixing them is a type error.

use glam::I64Vec3;

/// Blocks along each edge of a chunk. A power of two, so that converting a
/// block to its chunk is a shift and a mask, which floor negative positions.
pub const CHUNK_SIZE: i32 = 32;

/// `log2(CHUNK_SIZE)`: the shift from a block coordinate to its chunk's.
const CHUNK_SHIFT: u32 = 5;
/// The mask that keeps a block coordinate's place inside its chunk.
const LOCAL_MASK: i64 = CHUNK_SIZE as i64 - 1;

const _: () = assert!(1 << CHUNK_SHIFT == CHUNK_SIZE);

/// A block in the world: three `i64` coordinates, every value valid
/// (ADR 0024).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct WorldPos {
    /// East-west coordinate.
    pub x: i64,
    /// Vertical coordinate.
    pub y: i64,
    /// North-south coordinate.
    pub z: i64,
}

impl WorldPos {
    /// The block at `(x, y, z)`.
    pub const fn new(x: i64, y: i64, z: i64) -> Self {
        Self { x, y, z }
    }

    /// The chunk that holds this block. Negative positions floor: block −1 is
    /// in chunk −1.
    pub const fn chunk(self) -> ChunkPos {
        // An arithmetic shift of an `i64` lands in `ChunkPos::MIN..=MAX`.
        ChunkPos {
            x: self.x >> CHUNK_SHIFT,
            y: self.y >> CHUNK_SHIFT,
            z: self.z >> CHUNK_SHIFT,
        }
    }

    /// The place of this block inside its chunk, in `0..32` on each axis.
    pub const fn local(self) -> LocalPos {
        LocalPos {
            x: (self.x & LOCAL_MASK) as u8,
            y: (self.y & LOCAL_MASK) as u8,
            z: (self.z & LOCAL_MASK) as u8,
        }
    }
}

impl From<I64Vec3> for WorldPos {
    fn from(v: I64Vec3) -> Self {
        Self::new(v.x, v.y, v.z)
    }
}

impl From<WorldPos> for I64Vec3 {
    fn from(p: WorldPos) -> Self {
        Self::new(p.x, p.y, p.z)
    }
}

/// A chunk: a cube of [`CHUNK_SIZE`]³ blocks, named by its position in chunks.
///
/// Each coordinate is in [`ChunkPos::MIN`]`..=`[`ChunkPos::MAX`], the chunks
/// that hold an `i64` block, so [`ChunkPos::origin`] and [`ChunkPos::block`]
/// cannot overflow; the fields are private to keep it so.
///
/// Ordering is by `x`, then `y`, then `z` (the order of the fields), so a
/// `BTreeMap<ChunkPos, _>` iterates in that order on every platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChunkPos {
    x: i64,
    y: i64,
    z: i64,
}

impl ChunkPos {
    /// The lowest chunk coordinate on any axis: −2^58, the chunk of
    /// `i64::MIN`.
    pub const MIN: i64 = i64::MIN >> CHUNK_SHIFT;
    /// The highest chunk coordinate on any axis: 2^58 − 1, the chunk of
    /// `i64::MAX`.
    pub const MAX: i64 = i64::MAX >> CHUNK_SHIFT;

    /// The chunk at `(x, y, z)`, or `None` if a coordinate is outside
    /// [`ChunkPos::MIN`]`..=`[`ChunkPos::MAX`].
    pub const fn new(x: i64, y: i64, z: i64) -> Option<Self> {
        if Self::axis_ok(x) && Self::axis_ok(y) && Self::axis_ok(z) {
            Some(Self { x, y, z })
        } else {
            None
        }
    }

    const fn axis_ok(c: i64) -> bool {
        c >= Self::MIN && c <= Self::MAX
    }

    /// The chunk's `x` coordinate, in chunks.
    pub const fn x(self) -> i64 {
        self.x
    }

    /// The chunk's `y` coordinate, in chunks.
    pub const fn y(self) -> i64 {
        self.y
    }

    /// The chunk's `z` coordinate, in chunks.
    pub const fn z(self) -> i64 {
        self.z
    }

    /// The block of this chunk with the lowest coordinates.
    pub const fn origin(self) -> WorldPos {
        // In range by the invariant: `MIN * 32` is `i64::MIN`.
        WorldPos {
            x: self.x << CHUNK_SHIFT,
            y: self.y << CHUNK_SHIFT,
            z: self.z << CHUNK_SHIFT,
        }
    }

    /// The block at `local` inside this chunk.
    pub const fn block(self, local: LocalPos) -> WorldPos {
        let origin = self.origin();
        // `MAX * 32 + 31` is `i64::MAX`: no sum leaves the `i64` range.
        WorldPos {
            x: origin.x + local.x as i64,
            y: origin.y + local.y as i64,
            z: origin.z + local.z as i64,
        }
    }
}

/// A block inside its chunk: each coordinate in `0..32`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LocalPos {
    x: u8,
    y: u8,
    z: u8,
}

impl LocalPos {
    /// The block at `(x, y, z)` of a chunk, or `None` if a coordinate is 32 or
    /// more.
    pub const fn new(x: u8, y: u8, z: u8) -> Option<Self> {
        const SIZE: u8 = CHUNK_SIZE as u8;
        if x < SIZE && y < SIZE && z < SIZE {
            Some(Self { x, y, z })
        } else {
            None
        }
    }

    /// The `x` coordinate, in `0..32`.
    pub const fn x(self) -> u8 {
        self.x
    }

    /// The `y` coordinate, in `0..32`.
    pub const fn y(self) -> u8 {
        self.y
    }

    /// The `z` coordinate, in `0..32`.
    pub const fn z(self) -> u8 {
        self.z
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(x: i64, y: i64, z: i64) -> ChunkPos {
        ChunkPos::new(x, y, z).expect("in range")
    }

    fn local(x: u8, y: u8, z: u8) -> LocalPos {
        LocalPos::new(x, y, z).expect("in range")
    }

    #[test]
    fn positions_split_into_chunk_and_local_flooring_below_zero() {
        let p = WorldPos::new(33, 64, 95);
        assert_eq!(p.chunk(), chunk(1, 2, 2));
        assert_eq!(p.local(), local(1, 0, 31));
        let p = WorldPos::new(-1, -32, -33);
        assert_eq!(p.chunk(), chunk(-1, -1, -2));
        assert_eq!(p.local(), local(31, 0, 31));
    }

    #[test]
    fn a_chunk_and_a_local_give_back_the_position_at_the_ends_of_i64() {
        for at in [i64::MIN, i64::MIN + 33, -1, 0, i64::MAX - 31, i64::MAX] {
            let p = WorldPos::new(at, at, at);
            assert_eq!(p.chunk().block(p.local()), p, "{at}");
        }
        assert_eq!(ChunkPos::MIN, -(1 << 58));
        assert_eq!(ChunkPos::MAX, (1 << 58) - 1);
        assert_eq!(chunk(ChunkPos::MIN, 0, 0).origin().x, i64::MIN);
    }

    #[test]
    fn chunks_and_locals_out_of_range_are_refused() {
        assert_eq!(ChunkPos::new(ChunkPos::MAX + 1, 0, 0), None);
        assert_eq!(ChunkPos::new(0, ChunkPos::MIN - 1, 0), None);
        assert_eq!(ChunkPos::new(0, 0, i64::MAX), None);
        assert_eq!(LocalPos::new(32, 0, 0), None);
        assert_eq!(LocalPos::new(0, 0, 32), None);
    }
}
