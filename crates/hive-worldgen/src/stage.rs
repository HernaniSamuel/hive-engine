//! A named step of generation and what it sees of the chunk it works on
//! (ADR 0019).

use hive_world::{ChunkBlocks, ChunkPos};

use crate::seed;

/// One step of generating a chunk, such as the terrain.
///
/// A stage must write the same blocks whenever it gets the same context and
/// the same blocks, on every platform: it keeps no state between chunks that
/// changes what it writes (the engine's stages keep what they have computed, to
/// compute it once), takes randomness from the context's seeds only, and
/// follows the float and container rules of the crate's docs. The order in
/// which chunks are generated is not fixed, and several threads may generate
/// at once.
pub trait Stage: Send + Sync {
    /// The stage's `namespace:name`, unique in a generator. Its seeds come from
    /// it, so renaming a stage changes what it generates. A generator reads it
    /// once, when it is built.
    fn name(&self) -> &str;

    /// Writes this stage's blocks into `blocks`, which holds what the earlier
    /// stages wrote in this chunk (air where none did).
    fn run(&self, context: &StageContext, blocks: &mut ChunkBlocks);
}

/// What a [`Stage`] is told about the chunk it generates.
#[derive(Debug)]
pub struct StageContext {
    position: ChunkPos,
    stage_seed: u64,
}

impl StageContext {
    pub(crate) fn new(position: ChunkPos, stage_seed: u64) -> Self {
        Self {
            position,
            stage_seed,
        }
    }

    /// The chunk being generated.
    pub fn position(&self) -> ChunkPos {
        self.position
    }

    /// The stage's seed in this world, from the world's seed and the stage's
    /// name. The same for every chunk: for fields that continue across chunk
    /// borders, such as noise.
    pub fn stage_seed(&self) -> u64 {
        self.stage_seed
    }

    /// The stage's seed for this chunk, from [`StageContext::stage_seed`] and
    /// the position: for choices made inside one chunk.
    pub fn chunk_seed(&self) -> u64 {
        seed::chunk_seed(self.stage_seed, self.position)
    }
}
