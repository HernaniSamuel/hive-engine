//! A chunk's [`CHUNK_SIZE`]³ blocks: [`ChunkBlocks`], which anyone may write,
//! and [`Chunk`], the blocks a world holds with the versions of their last
//! changes, whole and per border.
//!
//! Outside this crate a [`Chunk`] is read-only; only [`World`](crate::World)
//! writes it, so it can stamp the version (ADR 0013).

use std::fmt;

use crate::coords::{CHUNK_SIZE, LocalPos};
use crate::face::Face;
use crate::registry::BlockId;

/// Blocks in a chunk.
const VOLUME: usize = (CHUNK_SIZE as usize).pow(3);

/// The blocks of one chunk, a cube of [`CHUNK_SIZE`]³, on their own: no
/// position and no version.
///
/// For code that makes a whole chunk and hands it to a world with
/// [`World::replace_chunk`](crate::World::replace_chunk), such as a generator.
/// It can be written over and reused, which keeps its allocation.
///
/// Any [`BlockId`] can be written here: a world checks the ids against its
/// registry when the blocks are handed to it.
///
/// Storage is a flat array indexed `x + 32·z + 1024·y` (64 KiB), private so
/// that it can change to a palette or a tree without touching its users
/// (contract 1).
#[derive(Clone, PartialEq, Eq)]
pub struct ChunkBlocks {
    /// Exactly [`VOLUME`] ids, a slice rather than an array so that making one
    /// never puts 64 KiB on the stack (small on the web).
    ids: Box<[BlockId]>,
}

impl ChunkBlocks {
    /// A chunk of air.
    pub fn new() -> Self {
        Self {
            ids: vec![BlockId::AIR; VOLUME].into_boxed_slice(),
        }
    }

    /// The block at `local`.
    pub fn get(&self, local: LocalPos) -> BlockId {
        self.ids[local.index()]
    }

    /// Writes `id` at `local`.
    pub fn set(&mut self, local: LocalPos, id: BlockId) {
        self.ids[local.index()] = id;
    }

    /// Writes `id` at every position.
    pub fn fill(&mut self, id: BlockId) {
        self.ids.fill(id);
    }

    /// Every block, air included: all 32 768 positions in storage order (`x`
    /// fastest, then `z`, then `y`).
    pub fn blocks(&self) -> impl Iterator<Item = (LocalPos, BlockId)> + '_ {
        self.ids
            .iter()
            .enumerate()
            .map(|(i, &id)| (LocalPos::from_index(i), id))
    }

    /// Whether every block is air.
    pub(crate) fn is_air(&self) -> bool {
        self.ids.iter().all(|&id| id == BlockId::AIR)
    }

    /// The first id, in storage order, whose index is not below `len`: one
    /// that a registry of `len` blocks did not give.
    pub(crate) fn first_id_from(&self, len: usize) -> Option<BlockId> {
        self.ids.iter().copied().find(|id| id.index() >= len)
    }

    /// Makes these blocks equal to `other`'s, in the same allocation.
    pub(crate) fn copy_from(&mut self, other: &Self) {
        self.ids.copy_from_slice(&other.ids);
    }

    fn non_air(&self) -> usize {
        self.ids.iter().filter(|&&id| id != BlockId::AIR).count()
    }
}

impl Default for ChunkBlocks {
    /// A chunk of air, as [`ChunkBlocks::new`].
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for ChunkBlocks {
    // Not the blocks: there are 32 768.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChunkBlocks")
            .field("non_air_blocks", &self.non_air())
            .finish_non_exhaustive()
    }
}

/// A chunk of a world: [`CHUNK_SIZE`]³ blocks, the version of their last
/// change and one of the last change to each border.
///
/// It is only read outside the crate: [`get`], [`blocks`], [`version`] and
/// [`border_version`]. The
/// storage is private (contract 1), as [`ChunkBlocks`]'s is.
///
/// A clone copies the 64 KiB and keeps the versions: it is the same content.
/// [`World::share_chunk`](crate::World::share_chunk) shares one without
/// copying.
///
/// [`get`]: Chunk::get
/// [`blocks`]: Chunk::blocks
/// [`version`]: Chunk::version
/// [`border_version`]: Chunk::border_version
#[derive(Clone)]
pub struct Chunk {
    blocks: ChunkBlocks,
    version: u64,
    /// The version of the last change to each border, indexed by
    /// [`Face::index`].
    borders: [u64; 6],
}

impl Chunk {
    /// A chunk of air, at version 0: the world stamps it when it first changes
    /// a block.
    pub(crate) fn new() -> Self {
        Self {
            blocks: ChunkBlocks::new(),
            version: 0,
            borders: [0; 6],
        }
    }

    /// A chunk holding a copy of `blocks`, without filling it with air first.
    pub(crate) fn with_blocks(blocks: &ChunkBlocks, version: u64) -> Self {
        Self {
            blocks: blocks.clone(),
            version,
            borders: [version; 6],
        }
    }

    /// The block at `local`.
    pub fn get(&self, local: LocalPos) -> BlockId {
        self.blocks.get(local)
    }

    /// Every block of the chunk, air included: all 32 768 positions in storage
    /// order (`x` fastest, then `z`, then `y`).
    pub fn blocks(&self) -> impl Iterator<Item = (LocalPos, BlockId)> + '_ {
        self.blocks.blocks()
    }

    /// The version of the last change to this chunk, taken from the world's
    /// counter (ADR 0013): it grows with every change, and no two changes of
    /// one world share a value, so a reader that kept the version it saw knows
    /// whether the chunk changed since. Never 0 for a chunk a world holds.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The version of the last change to the border on `face`: the layer of
    /// 32 × 32 blocks touching that face of the chunk, which is all of this
    /// chunk that the mesh of the neighbour across `face` reads (ADR 0023).
    ///
    /// It is 0 while that layer has only ever been air, as for a missing
    /// neighbour, and rightly: the neighbour's mesh is the same either way. A
    /// chunk replaced or restored whole takes its new version on all six,
    /// changed or not.
    pub fn border_version(&self, face: Face) -> u64 {
        self.borders[face.index() as usize]
    }

    /// Writes `id` at `local` and says whether the block changed. The versions
    /// are the caller's to stamp.
    pub(crate) fn set(&mut self, local: LocalPos, id: BlockId) -> bool {
        let changed = self.blocks.get(local) != id;
        self.blocks.set(local, id);
        changed
    }

    /// All the blocks, to compare with others.
    pub(crate) fn content(&self) -> &ChunkBlocks {
        &self.blocks
    }

    /// Copies `blocks` over the chunk's. The versions are the caller's to
    /// stamp.
    pub(crate) fn replace(&mut self, blocks: &ChunkBlocks) {
        self.blocks.copy_from(blocks);
    }

    /// Stamps the chunk's version, and no border's.
    pub(crate) fn set_version(&mut self, version: u64) {
        self.version = version;
    }

    /// Stamps the borders that hold the block at `local`: none for a block
    /// inside, up to three for a corner.
    pub(crate) fn stamp_borders(&mut self, local: LocalPos, version: u64) {
        let at = [local.x(), local.y(), local.z()];
        for face in Face::ALL {
            let layer = if face.is_positive() {
                CHUNK_SIZE - 1
            } else {
                0
            };
            if i32::from(at[face.axis()]) == layer {
                self.borders[face.index() as usize] = version;
            }
        }
    }

    /// Stamps the chunk and all six borders, for a chunk written whole.
    pub(crate) fn stamp_whole(&mut self, version: u64) {
        self.version = version;
        self.borders = [version; 6];
    }
}

impl fmt::Debug for Chunk {
    // Not the blocks: there are 32 768.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Chunk")
            .field("version", &self.version)
            .field("non_air_blocks", &self.blocks.non_air())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u16) -> BlockId {
        // Ids are made by registries only; the tests of this module need not
        // care which.
        let mut builder = crate::RegistryBuilder::new();
        let mut last = BlockId::AIR;
        for i in 0..n {
            last = builder
                .register(
                    &format!("game:b{i}"),
                    crate::BlockProperties {
                        color: [1.0; 3],
                        opaque: true,
                        textures: None,
                    },
                )
                .unwrap();
        }
        last
    }

    #[test]
    fn a_new_chunk_is_air_at_version_zero() {
        let chunk = Chunk::new();
        assert_eq!(chunk.version(), 0);
        assert!(Face::ALL.iter().all(|&f| chunk.border_version(f) == 0));
        assert!(chunk.blocks().all(|(_, b)| b == BlockId::AIR));
    }

    #[test]
    fn blocks_visits_every_position_in_index_order() {
        let mut chunk = Chunk::new();
        let stone = id(1);
        chunk.set(LocalPos::new(3, 2, 1).unwrap(), stone);
        let all: Vec<_> = chunk.blocks().collect();
        assert_eq!(all.len(), 32_768);
        for (i, (pos, _)) in all.iter().enumerate() {
            assert_eq!(pos.index(), i);
        }
        // x is the fastest axis, then z, then y.
        assert_eq!(all[1].0, LocalPos::new(1, 0, 0).unwrap());
        assert_eq!(all[32].0, LocalPos::new(0, 0, 1).unwrap());
        assert_eq!(all[1024].0, LocalPos::new(0, 1, 0).unwrap());
        assert_eq!(all[32_767].0, LocalPos::new(31, 31, 31).unwrap());
        let solid: Vec<_> = all.iter().filter(|(_, b)| *b != BlockId::AIR).collect();
        assert_eq!(solid.len(), 1);
        assert_eq!(solid[0].0, LocalPos::new(3, 2, 1).unwrap());
    }

    #[test]
    fn set_says_whether_the_block_changed() {
        let mut chunk = Chunk::new();
        let stone = id(1);
        let at = LocalPos::new(0, 0, 0).unwrap();
        assert!(!chunk.set(at, BlockId::AIR));
        assert!(chunk.set(at, stone));
        assert!(!chunk.set(at, stone));
        assert_eq!(chunk.get(at), stone);
    }

    #[test]
    fn chunk_blocks_are_air_until_written_and_read_back() {
        let mut blocks = ChunkBlocks::default();
        assert!(blocks == ChunkBlocks::new());
        assert!(blocks.is_air());
        assert_eq!(blocks.blocks().count(), 32_768);

        let stone = id(1);
        let at = LocalPos::new(3, 2, 1).unwrap();
        blocks.set(at, stone);
        assert_eq!(blocks.get(at), stone);
        assert!(!blocks.is_air());
        let solid: Vec<_> = blocks
            .blocks()
            .filter(|&(_, b)| b != BlockId::AIR)
            .collect();
        assert_eq!(solid, [(at, stone)]);

        blocks.fill(stone);
        assert!(blocks.blocks().all(|(_, b)| b == stone));
        assert!(format!("{blocks:?}").contains("non_air_blocks: 32768"));
        blocks.fill(BlockId::AIR);
        assert!(blocks.is_air());
    }

    #[test]
    fn debug_of_a_full_chunk_is_short() {
        let mut chunk = Chunk::new();
        let stone = id(1);
        for i in 0..32_768 {
            chunk.set(LocalPos::from_index(i), stone);
        }
        chunk.set_version(7);
        let text = format!("{chunk:?}");
        assert!(text.contains("version: 7"), "{text}");
        assert!(text.contains("non_air_blocks: 32768"), "{text}");
        assert!(text.len() < 100, "{text}");
    }
}
