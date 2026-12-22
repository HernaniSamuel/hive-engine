//! A chunk: [`CHUNK_SIZE`]³ blocks and the version of its last change.
//!
//! Outside this crate a chunk is read-only; only [`World`](crate::World)
//! writes it, so it can stamp the version (ADR 0013).

use std::fmt;

use crate::coords::{CHUNK_SIZE, LocalPos};
use crate::registry::BlockId;

/// Blocks in a chunk.
const VOLUME: usize = (CHUNK_SIZE as usize).pow(3);

/// A cube of [`CHUNK_SIZE`]³ blocks.
///
/// Storage is a flat array indexed `x + 32·z + 1024·y` (64 KiB), private so
/// that it can change to a palette or a tree without touching its readers
/// (contract 1). A chunk is only read outside the crate: [`get`], [`blocks`]
/// and [`version`].
///
/// [`get`]: Chunk::get
/// [`blocks`]: Chunk::blocks
/// [`version`]: Chunk::version
pub struct Chunk {
    /// Exactly [`VOLUME`] ids, a slice rather than an array so that making one
    /// never puts 64 KiB on the stack (small on the web).
    blocks: Box<[BlockId]>,
    version: u64,
}

impl Chunk {
    /// A chunk of air, at version 0: the world stamps it when it first changes
    /// a block.
    pub(crate) fn new() -> Self {
        Self {
            blocks: vec![BlockId::AIR; VOLUME].into_boxed_slice(),
            version: 0,
        }
    }

    /// The block at `local`.
    pub fn get(&self, local: LocalPos) -> BlockId {
        self.blocks[local.index()]
    }

    /// Every block of the chunk, air included: all 32 768 positions in storage
    /// order (`x` fastest, then `z`, then `y`).
    pub fn blocks(&self) -> impl Iterator<Item = (LocalPos, BlockId)> + '_ {
        self.blocks
            .iter()
            .enumerate()
            .map(|(i, &id)| (LocalPos::from_index(i), id))
    }

    /// The version of the last change to this chunk, taken from the world's
    /// counter (ADR 0013): it grows with every change, and no two changes of
    /// one world share a value, so a reader that kept the version it saw knows
    /// whether the chunk changed since. Never 0 for a chunk a world holds.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Writes `id` at `local` and says whether the block changed. The version
    /// is the caller's to stamp.
    pub(crate) fn set(&mut self, local: LocalPos, id: BlockId) -> bool {
        let slot = &mut self.blocks[local.index()];
        let changed = *slot != id;
        *slot = id;
        changed
    }

    pub(crate) fn set_version(&mut self, version: u64) {
        self.version = version;
    }
}

impl fmt::Debug for Chunk {
    // Not the blocks: there are 32 768.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let solid = self.blocks.iter().filter(|&&id| id != BlockId::AIR).count();
        f.debug_struct("Chunk")
            .field("version", &self.version)
            .field("non_air_blocks", &solid)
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
