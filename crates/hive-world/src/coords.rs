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

    /// The column this chunk is part of.
    pub const fn column(self) -> ColumnPos {
        ColumnPos {
            x: self.x,
            z: self.z,
        }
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

/// A column of chunks: those that share an `x` and a `z`, at every height.
///
/// Its coordinates are chunk coordinates, in the same range as a
/// [`ChunkPos`]'s, so every column holds chunks; the fields are private to keep
/// it so. Ordering is by `x`, then `z`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ColumnPos {
    x: i64,
    z: i64,
}

impl ColumnPos {
    /// The column at `(x, z)`, or `None` if a coordinate is outside
    /// [`ChunkPos::MIN`]`..=`[`ChunkPos::MAX`].
    pub const fn new(x: i64, z: i64) -> Option<Self> {
        if ChunkPos::axis_ok(x) && ChunkPos::axis_ok(z) {
            Some(Self { x, z })
        } else {
            None
        }
    }

    /// The column's `x` coordinate, in chunks.
    pub const fn x(self) -> i64 {
        self.x
    }

    /// The column's `z` coordinate, in chunks.
    pub const fn z(self) -> i64 {
        self.z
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

    /// The place of this block in a chunk's flat storage: `x + 32·z + 1024·y`
    /// (`y` is the slowest axis, so a horizontal layer is contiguous).
    pub(crate) const fn index(self) -> usize {
        self.x as usize | (self.z as usize) << CHUNK_SHIFT | (self.y as usize) << (2 * CHUNK_SHIFT)
    }

    /// The inverse of [`LocalPos::index`]. Bits above the 15 of an index are
    /// ignored by the masks, so every `usize` gives a valid position.
    pub(crate) const fn from_index(index: usize) -> Self {
        const MASK: usize = LOCAL_MASK as usize;
        Self {
            x: (index & MASK) as u8,
            z: ((index >> CHUNK_SHIFT) & MASK) as u8,
            y: ((index >> (2 * CHUNK_SHIFT)) & MASK) as u8,
        }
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
    fn positive_positions_split_into_chunk_and_local() {
        let p = WorldPos::new(0, 31, 32);
        assert_eq!(p.chunk(), chunk(0, 0, 1));
        assert_eq!(p.local(), local(0, 31, 0));
        let p = WorldPos::new(33, 64, 95);
        assert_eq!(p.chunk(), chunk(1, 2, 2));
        assert_eq!(p.local(), local(1, 0, 31));
    }

    #[test]
    fn negative_positions_floor() {
        let p = WorldPos::new(-1, -32, -33);
        assert_eq!(p.chunk(), chunk(-1, -1, -2));
        assert_eq!(p.local(), local(31, 0, 31));
    }

    #[test]
    fn extreme_positions_land_in_the_extreme_chunks() {
        let min = WorldPos::new(i64::MIN, i64::MIN, i64::MIN);
        assert_eq!(
            min.chunk(),
            chunk(ChunkPos::MIN, ChunkPos::MIN, ChunkPos::MIN)
        );
        assert_eq!(min.local(), local(0, 0, 0));
        let max = WorldPos::new(i64::MAX, i64::MAX, i64::MAX);
        assert_eq!(
            max.chunk(),
            chunk(ChunkPos::MAX, ChunkPos::MAX, ChunkPos::MAX)
        );
        assert_eq!(max.local(), local(31, 31, 31));
    }

    #[test]
    fn positions_beyond_i32_split_into_chunk_and_local() {
        let p = WorldPos::new(1 << 40, -(1 << 40) - 1, (1 << 62) + 33);
        assert_eq!(p.chunk(), chunk(1 << 35, -(1 << 35) - 1, (1 << 57) + 1));
        assert_eq!(p.local(), local(0, 31, 1));
    }

    #[test]
    fn a_local_position_and_its_storage_index_give_each_other_back() {
        assert_eq!(local(0, 0, 0).index(), 0);
        assert_eq!(local(1, 0, 0).index(), 1);
        assert_eq!(local(0, 0, 1).index(), 32);
        assert_eq!(local(0, 1, 0).index(), 1024);
        assert_eq!(local(31, 31, 31).index(), 32_767);
        for i in 0..32_768 {
            assert_eq!(LocalPos::from_index(i).index(), i);
        }
    }

    #[test]
    fn the_chunk_range_is_the_one_that_holds_an_i64_block() {
        assert_eq!(ChunkPos::MIN, -(1 << 58));
        assert_eq!(ChunkPos::MAX, (1 << 58) - 1);
    }

    #[test]
    fn a_chunk_and_a_local_give_back_the_position() {
        let samples = [
            0,
            1,
            31,
            32,
            33,
            -1,
            -31,
            -32,
            -33,
            1_000_003,
            -1_000_003,
            // Both sides of the range of `i32`, which is not the world's.
            i64::from(i32::MAX),
            i64::from(i32::MAX) + 1,
            i64::from(i32::MIN) - 1,
            i64::MAX,
            i64::MAX - 31,
            i64::MIN,
            i64::MIN + 31,
        ];
        for &x in &samples {
            for &y in &samples {
                for &z in &samples {
                    let p = WorldPos::new(x, y, z);
                    assert_eq!(p.chunk().block(p.local()), p, "{p:?}");
                }
            }
        }
    }

    #[test]
    fn a_chunks_origin_is_its_block_zero() {
        assert_eq!(chunk(0, 0, 0).origin(), WorldPos::new(0, 0, 0));
        assert_eq!(chunk(1, -1, 2).origin(), WorldPos::new(32, -32, 64));
        assert_eq!(
            chunk(1, -1, 2).block(local(3, 4, 5)),
            WorldPos::new(35, -28, 69)
        );
        let lowest = chunk(ChunkPos::MIN, ChunkPos::MIN, ChunkPos::MIN);
        assert_eq!(lowest.origin(), WorldPos::new(i64::MIN, i64::MIN, i64::MIN));
    }

    #[test]
    fn chunk_pos_accepts_its_limits_and_refuses_one_past() {
        let (min, max) = (ChunkPos::MIN, ChunkPos::MAX);
        assert!(ChunkPos::new(min, min, min).is_some());
        assert!(ChunkPos::new(max, max, max).is_some());
        assert_eq!(ChunkPos::new(min - 1, 0, 0), None);
        assert_eq!(ChunkPos::new(0, min - 1, 0), None);
        assert_eq!(ChunkPos::new(0, 0, min - 1), None);
        assert_eq!(ChunkPos::new(max + 1, 0, 0), None);
        assert_eq!(ChunkPos::new(0, max + 1, 0), None);
        assert_eq!(ChunkPos::new(0, 0, max + 1), None);
        assert_eq!(ChunkPos::new(i64::MIN, 0, 0), None);
        assert_eq!(ChunkPos::new(i64::MAX, 0, 0), None);
    }

    #[test]
    fn the_last_block_of_the_last_chunk_is_i64_max() {
        let last = chunk(ChunkPos::MAX, ChunkPos::MAX, ChunkPos::MAX);
        assert_eq!(
            last.block(local(31, 31, 31)),
            WorldPos::new(i64::MAX, i64::MAX, i64::MAX)
        );
    }

    #[test]
    fn chunk_pos_gives_back_its_coordinates() {
        let c = chunk(-3, 4, -5);
        assert_eq!((c.x(), c.y(), c.z()), (-3, 4, -5));
    }

    #[test]
    fn local_pos_accepts_0_to_31_and_refuses_32() {
        assert!(LocalPos::new(0, 0, 0).is_some());
        assert!(LocalPos::new(31, 31, 31).is_some());
        assert_eq!(LocalPos::new(32, 0, 0), None);
        assert_eq!(LocalPos::new(0, 32, 0), None);
        assert_eq!(LocalPos::new(0, 0, 32), None);
        assert_eq!(LocalPos::new(255, 255, 255), None);
        let l = local(1, 2, 3);
        assert_eq!((l.x(), l.y(), l.z()), (1, 2, 3));
    }

    #[test]
    fn i64vec3_round_trips() {
        for v in [
            I64Vec3::new(0, 0, 0),
            I64Vec3::new(-1, 2, -3),
            I64Vec3::new(i64::MIN, i64::MAX, 0),
        ] {
            let p = WorldPos::from(v);
            assert_eq!((p.x, p.y, p.z), (v.x, v.y, v.z));
            assert_eq!(I64Vec3::from(p), v);
        }
    }

    #[test]
    fn chunks_sort_by_x_then_y_then_z() {
        let mut chunks = vec![
            chunk(1, 0, 0),
            chunk(0, 1, 0),
            chunk(0, 0, 1),
            chunk(0, 0, 0),
            chunk(-1, 5, 5),
            chunk(0, 0, -1),
            chunk(0, -1, 9),
        ];
        chunks.sort();
        assert_eq!(
            chunks,
            vec![
                chunk(-1, 5, 5),
                chunk(0, -1, 9),
                chunk(0, 0, -1),
                chunk(0, 0, 0),
                chunk(0, 0, 1),
                chunk(0, 1, 0),
                chunk(1, 0, 0),
            ]
        );
    }

    #[test]
    fn a_negative_position_gives_the_column_of_its_chunk() {
        let column = |x, z| ColumnPos::new(x, z).expect("in range");
        assert_eq!(WorldPos::new(-1, -40, -33).chunk().column(), column(-1, -2));
        assert_eq!(WorldPos::new(-32, 100, 31).chunk().column(), column(-1, 0));
        // Every height is the same column.
        assert_eq!(chunk(-3, -5, -7).column(), chunk(-3, 9, -7).column());
        let c = chunk(-3, 4, -7).column();
        assert_eq!((c.x(), c.z()), (-3, -7));
    }

    #[test]
    fn a_column_has_the_range_of_a_chunk() {
        let (min, max) = (ChunkPos::MIN, ChunkPos::MAX);
        assert!(ColumnPos::new(min, max).is_some());
        assert_eq!(ColumnPos::new(min - 1, 0), None);
        assert_eq!(ColumnPos::new(max + 1, 0), None);
        assert_eq!(ColumnPos::new(0, min - 1), None);
        assert_eq!(ColumnPos::new(0, max + 1), None);
    }

    #[test]
    fn columns_sort_by_x_then_z() {
        let column = |x, z| ColumnPos::new(x, z).expect("in range");
        let mut columns = vec![column(1, -5), column(0, 1), column(-1, 9), column(0, -1)];
        columns.sort();
        assert_eq!(
            columns,
            [column(-1, 9), column(0, -1), column(0, 1), column(1, -5)]
        );
    }
}
