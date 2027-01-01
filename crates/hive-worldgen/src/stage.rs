//! A named step of generation and what it may ask about the chunk it works on
//! and the land (ADRs 0019 and 0055).

use std::fmt;
use std::sync::Arc;

use hive_world::{ChunkBlocks, ChunkPos};

use crate::land::{ChunkGround, Ground, Survey};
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
    ///
    /// # Errors
    ///
    /// Whatever keeps the stage from making its part of the chunk, by
    /// [`StageContext::error`]. No later stage runs, and the chunk is not to be
    /// used. The engine's own stages give none.
    fn run(&self, context: &StageContext<'_>, blocks: &mut ChunkBlocks) -> Result<(), StageError>;
}

/// Why a chunk could not be generated: a [`Stage`] failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageError {
    /// The name of the stage.
    pub stage: String,
    /// What it says went wrong.
    pub why: String,
}

impl fmt::Display for StageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the stage {:?} failed: {}", self.stage, self.why)
    }
}

impl std::error::Error for StageError {}

/// What a [`Stage`] is told about the chunk it generates, and the one way it
/// asks about the land: the engine's trees ask here too (ADR 0055).
pub struct StageContext<'a> {
    position: ChunkPos,
    /// The stage's name.
    stage: &'a str,
    stage_seed: u64,
    /// `None` without a land of the engine's.
    land: Option<&'a Arc<Survey>>,
}

impl fmt::Debug for StageContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StageContext")
            .field("position", &self.position)
            .field("stage", &self.stage)
            .field("stage_seed", &self.stage_seed)
            .finish_non_exhaustive()
    }
}

impl<'a> StageContext<'a> {
    pub(crate) fn new(
        position: ChunkPos,
        stage: &'a str,
        stage_seed: u64,
        land: Option<&'a Arc<Survey>>,
    ) -> Self {
        Self {
            position,
            stage,
            stage_seed,
            land,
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

    /// The ground of the block column `(x, z)`, in blocks, anywhere in the
    /// world: the land alone, without what any stage wrote on it. `None` with
    /// [`Land::Empty`](crate::Land::Empty), which has none.
    ///
    /// The first question about the chunk's own column works all of it out,
    /// and the generator keeps it for the chunks above and below.
    pub fn ground(&self, x: i64, z: i64) -> Option<Ground> {
        self.land.map(|land| land.ground_from(self.position, x, z))
    }

    /// The ground of the chunk column `(cx, cz)`, in chunks, as
    /// [`ground`](Self::ground) gives it: cheaper for more than a few block
    /// columns. `None` with [`Land::Empty`](crate::Land::Empty), and for a
    /// chunk column outside the world ([`ChunkPos::MIN`]..=[`ChunkPos::MAX`]).
    pub fn chunk_ground(&self, cx: i64, cz: i64) -> Option<ChunkGround> {
        self.land?.chunk_ground(self.position, [cx, cz])
    }

    /// The land as this stage may ask about it, as a value of its own.
    pub fn land(&self) -> LandView {
        LandView {
            position: self.position,
            land: self.land.cloned(),
        }
    }

    /// The error of this stage, for the reason `why`.
    pub fn error(&self, why: impl Into<String>) -> StageError {
        StageError {
            stage: self.stage.to_owned(),
            why: why.into(),
        }
    }
}

/// What a [`StageContext`] answers about the land, without its borrows
/// ([`StageContext::land`]): for a stage whose code runs where no borrow
/// reaches, as in a WebAssembly module, whose imports own what they answer with.
#[derive(Clone)]
pub struct LandView {
    /// The chunk of the stage that asks.
    position: ChunkPos,
    land: Option<Arc<Survey>>,
}

impl fmt::Debug for LandView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LandView")
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}

impl LandView {
    /// [`StageContext::ground`].
    pub fn ground(&self, x: i64, z: i64) -> Option<Ground> {
        let land = self.land.as_ref()?;
        Some(land.ground_from(self.position, x, z))
    }

    /// [`StageContext::chunk_ground`].
    pub fn chunk_ground(&self, cx: i64, cz: i64) -> Option<ChunkGround> {
        self.land.as_ref()?.chunk_ground(self.position, [cx, cz])
    }
}

/// A stage for tests, which runs a function.
#[cfg(test)]
pub(crate) struct Scripted<F>(pub(crate) &'static str, pub(crate) F);

#[cfg(test)]
impl<F> Stage for Scripted<F>
where
    F: Fn(&StageContext<'_>, &mut ChunkBlocks) -> Result<(), StageError> + Send + Sync,
{
    fn name(&self) -> &str {
        self.0
    }

    fn run(&self, context: &StageContext<'_>, blocks: &mut ChunkBlocks) -> Result<(), StageError> {
        (self.1)(context, blocks)
    }
}
