//! A named step of generation and what it may ask about the chunk it works on,
//! the land, the map it plans larger things on and the ground it shapes (ADRs
//! 0019, 0055, 0059 and 0060).

use std::fmt;
use std::sync::Arc;

use hive_world::{ChunkBlocks, ChunkPos};

use crate::atlas::{Atlas, Placed};
use crate::land::{ChunkGround, Ground, Shape, Shaped, Survey};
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

    /// The side of the square regions of this stage's map, in chunks: a power
    /// of two up to 256, so that regions end where the world does. `None`, as
    /// by default, for a stage without a map. A generator reads it once, when
    /// it is built.
    ///
    /// A map is for what cannot be decided one chunk at a time, such as a road
    /// between two villages (ADR 0059): the stage plans a whole region once and
    /// reads the plan in each chunk, with [`StageContext::map`].
    fn map_side(&self) -> Option<u16> {
        None
    }

    /// Makes one region of this stage's map: bytes that only this stage reads,
    /// at most 1 MiB. Not called without a [`map_side`](Self::map_side).
    ///
    /// They must depend on what `region` says alone, as the blocks of
    /// [`run`](Self::run) on its context: a region may be made again, by any
    /// thread. `region` tells the engine's land, never a block or another map.
    ///
    /// # Errors
    ///
    /// Whatever keeps the stage from making it, by [`MapContext::error`]; more
    /// than 1 MiB is an error too. Every chunk of the region then fails with
    /// it, and so does [`StageContext::map`] for who asks from elsewhere.
    fn map(&self, region: &MapContext<'_>) -> Result<Vec<u8>, StageError> {
        let _ = region;
        Ok(Vec::new())
    }

    /// The most blocks this stage moves the ground by, up or down, 0 to 256.
    /// `None`, as by default, for a stage that does not shape it. A generator
    /// reads it once, when it is built: what it says widens the heights in which
    /// every chunk must be looked at.
    fn shapes(&self) -> Option<u16> {
        None
    }

    /// Shapes the ground of one chunk column before the land is laid on it (ADR
    /// 0060): what it is to be, or `None` to leave it all as it was given, which
    /// costs the least. Not called without [`shapes`](Self::shapes), nor with
    /// [`Land::Empty`](crate::Land::Empty), which has no ground.
    ///
    /// The engine then lays its land on the last stage's ground, and every
    /// question about the ground is answered with it, so a stage that only moves
    /// it writes no block. All shaping comes before all blocks, in running order.
    ///
    /// It must depend on what `column` says alone, as the blocks of
    /// [`run`](Self::run) on its context: a column may be shaped again, by any
    /// thread.
    ///
    /// # Errors
    ///
    /// Whatever keeps the stage from shaping it, by [`ShapeContext::error`].
    /// Every chunk of the column then fails with it, and so does whoever asks
    /// for its ground.
    fn shape(&self, column: &ShapeContext<'_>) -> Result<Option<Shape>, StageError> {
        let _ = column;
        Ok(None)
    }
}

impl Placed {
    /// The error of this stage, for the reason `why`.
    fn error(&self, why: impl Into<String>) -> StageError {
        StageError {
            stage: self.name.clone(),
            why: why.into(),
        }
    }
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
/// asks about the land and its own map: the engine's trees ask here too (ADR
/// 0055).
pub struct StageContext<'a> {
    /// Answers every question, for this to be the same door.
    land: &'a LandView,
}

impl fmt::Debug for StageContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StageContext")
            .field("position", &self.position())
            .field("stage", &self.land.placed().name)
            .field("stage_seed", &self.stage_seed())
            .finish_non_exhaustive()
    }
}

impl<'a> StageContext<'a> {
    pub(crate) fn new(land: &'a LandView) -> Self {
        Self { land }
    }

    /// The chunk being generated.
    pub fn position(&self) -> ChunkPos {
        self.land.position
    }

    /// The stage's seed in this world, from the world's seed and the stage's
    /// name. The same for every chunk: for fields that continue across chunk
    /// borders, such as noise.
    pub fn stage_seed(&self) -> u64 {
        self.land.placed().seed
    }

    /// The stage's seed for this chunk, from [`StageContext::stage_seed`] and
    /// the position: for choices made inside one chunk.
    pub fn chunk_seed(&self) -> u64 {
        seed::chunk_seed(self.stage_seed(), self.position())
    }

    /// The ground of the block column `(x, z)`, in blocks, anywhere in the
    /// world: what the engine's land is there, as every stage that shapes the
    /// ground left it ([`Stage::shape`]), this one and those after it included,
    /// without the blocks any stage wrote on it. `None` with
    /// [`Land::Empty`](crate::Land::Empty), which has none.
    ///
    /// The first question about the chunk's own column works all of it out,
    /// and the generator keeps it for the chunks above and below. One about
    /// another chunk column has the stages shape all of that, once.
    ///
    /// # Errors
    ///
    /// That of the stage that failed to shape the column, by its name.
    pub fn ground(&self, x: i64, z: i64) -> Result<Option<Ground>, StageError> {
        self.land.ground(x, z)
    }

    /// The ground of the chunk column `(cx, cz)`, in chunks, as
    /// [`ground`](Self::ground) gives it: cheaper for more than a few block
    /// columns. `None` with [`Land::Empty`](crate::Land::Empty), and for a
    /// chunk column outside the world ([`ChunkPos::MIN`]..=[`ChunkPos::MAX`]).
    ///
    /// # Errors
    ///
    /// As [`ground`](Self::ground).
    pub fn chunk_ground(&self, cx: i64, cz: i64) -> Result<Option<ChunkGround>, StageError> {
        self.land.chunk_ground(cx, cz)
    }

    /// What the stages made of the ground of the chunk's own column, for those
    /// that lay the land on it.
    pub(crate) fn shape(&self) -> Shaped {
        self.land.shape()
    }

    /// The region of this stage's map that is `dx` and `dz` regions away from
    /// the one the chunk is in, as [`Stage::map`] made it. `None` if the stage
    /// has no map ([`Stage::map_side`]), and outside the world.
    ///
    /// The generator keeps the last 4096 regions of all its stages, up to
    /// 64 MiB of them. One it does not have is made by the first thread that
    /// asks, while the others that need it wait. The region of the chunk itself
    /// was made before the stage runs.
    ///
    /// # Errors
    ///
    /// That of [`Stage::map`] for that region, for everyone who asks for it.
    pub fn map(&self, dx: i32, dz: i32) -> Result<Option<Arc<[u8]>>, StageError> {
        self.land.map(dx, dz)
    }

    /// The land and the map as this stage may ask about them, as a value of its
    /// own.
    pub fn land(&self) -> LandView {
        self.land.clone()
    }

    /// The error of this stage, for the reason `why`.
    pub fn error(&self, why: impl Into<String>) -> StageError {
        self.land.placed().error(why)
    }
}

/// What a [`StageContext`] answers about the land and the stage's map, without
/// its borrows ([`StageContext::land`]): for a stage whose code runs where no
/// borrow reaches, as in a WebAssembly module, whose imports own what they
/// answer with.
///
/// It keeps alive all that the generator keeps, its stages too: for a stage to
/// use while it runs, not to hold after.
#[derive(Clone)]
pub struct LandView {
    /// The chunk of the stage that asks.
    position: ChunkPos,
    /// The index of that stage in `atlas`.
    stage: usize,
    atlas: Arc<Atlas>,
}

impl fmt::Debug for LandView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LandView")
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}

impl LandView {
    /// For the stage at index `stage` of `atlas`, at work on the chunk
    /// `position`.
    pub(crate) fn new(atlas: Arc<Atlas>, position: ChunkPos, stage: usize) -> Self {
        Self {
            position,
            stage,
            atlas,
        }
    }

    /// The same for another stage.
    pub(crate) fn of_stage(&mut self, stage: usize) -> &Self {
        self.stage = stage;
        self
    }

    /// [`StageContext::ground`].
    ///
    /// # Errors
    ///
    /// As there.
    pub fn ground(&self, x: i64, z: i64) -> Result<Option<Ground>, StageError> {
        let Some(land) = self.atlas.land() else {
            return Ok(None);
        };
        let shape = |chunk| self.atlas.shape(chunk);
        land.ground_from(self.position, x, z, shape).map(Some)
    }

    /// [`StageContext::chunk_ground`].
    ///
    /// # Errors
    ///
    /// As there.
    pub fn chunk_ground(&self, cx: i64, cz: i64) -> Result<Option<ChunkGround>, StageError> {
        let Some(land) = self.atlas.land() else {
            return Ok(None);
        };
        land.chunk_ground(self.position, [cx, cz], |chunk| self.atlas.shape(chunk))
    }

    /// [`StageContext::map`].
    ///
    /// # Errors
    ///
    /// As there.
    pub fn map(&self, dx: i32, dz: i32) -> Result<Option<Arc<[u8]>>, StageError> {
        self.atlas.region(self.stage, self.column(), [dx, dz])
    }

    /// [`StageContext::shape`].
    pub(crate) fn shape(&self) -> Shaped {
        self.atlas.shape(self.column())
    }

    /// The chunk column of the chunk.
    fn column(&self) -> [i64; 2] {
        [self.position.x(), self.position.z()]
    }

    fn placed(&self) -> &Placed {
        &self.atlas.stages()[self.stage]
    }
}

/// What a [`Stage`] is told about the region of its map that it makes
/// ([`Stage::map`]), and the one way it asks about the land there.
pub struct MapContext<'a> {
    position: [i64; 2],
    stage: &'a Placed,
    /// `None` without a land of the engine's.
    land: Option<&'a Arc<Survey>>,
}

impl fmt::Debug for MapContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MapContext")
            .field("position", &self.position)
            .field("stage", &self.stage.name)
            .field("stage_seed", &self.stage.seed)
            .finish_non_exhaustive()
    }
}

impl<'a> MapContext<'a> {
    pub(crate) fn new(
        position: [i64; 2],
        stage: &'a Placed,
        land: Option<&'a Arc<Survey>>,
    ) -> Self {
        Self {
            position,
            stage,
            land,
        }
    }

    /// The region's x and z, in regions: its first chunk is at this times
    /// [`Stage::map_side`].
    pub fn position(&self) -> [i64; 2] {
        self.position
    }

    /// [`StageContext::stage_seed`]: the same for every region.
    pub fn stage_seed(&self) -> u64 {
        self.stage.seed
    }

    /// The ground of the engine's land at the block column `(x, z)`, anywhere
    /// in the world and not only in the region. `None` with
    /// [`Land::Empty`](crate::Land::Empty), which has none.
    ///
    /// Each column is worked out alone: no kept one is read or filled.
    pub fn ground(&self, x: i64, z: i64) -> Option<Ground> {
        self.land.map(|land| land.at(x, z))
    }

    /// The land as a value of its own, as [`StageContext::land`] is.
    pub fn land(&self) -> MapLand {
        MapLand(self.land.cloned())
    }

    /// The error of this stage, for the reason `why`.
    pub fn error(&self, why: impl Into<String>) -> StageError {
        self.stage.error(why)
    }
}

/// What a [`MapContext`] answers about the land, without its borrows
/// ([`MapContext::land`]): what [`LandView`] is for a stage that runs.
#[derive(Clone)]
pub struct MapLand(Option<Arc<Survey>>);

impl fmt::Debug for MapLand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("MapLand").finish_non_exhaustive()
    }
}

impl MapLand {
    /// [`MapContext::ground`].
    pub fn ground(&self, x: i64, z: i64) -> Option<Ground> {
        self.0.as_ref().map(|land| land.at(x, z))
    }
}

/// What a [`Stage`] is told about the chunk column whose ground it shapes
/// ([`Stage::shape`]): its ground as the stages before left it, and the stage's
/// map. No other column and no block.
pub struct ShapeContext<'a> {
    /// Answers every question, as the [`LandView`] of a [`StageContext`].
    land: &'a ShapeLand,
}

impl fmt::Debug for ShapeContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShapeContext")
            .field("position", &self.position())
            .field("stage", &self.land.placed().name)
            .field("stage_seed", &self.stage_seed())
            .finish_non_exhaustive()
    }
}

impl<'a> ShapeContext<'a> {
    pub(crate) fn new(land: &'a ShapeLand) -> Self {
        Self { land }
    }

    /// The chunk column's x and z, in chunks.
    pub fn position(&self) -> [i64; 2] {
        self.land.position
    }

    /// [`StageContext::stage_seed`]: the same for every column.
    pub fn stage_seed(&self) -> u64 {
        self.land.placed().seed
    }

    /// The ground of the column as the stages before this one left it, or as the
    /// land has it. Worked out as it is read, each block column once: a stage
    /// that reads none, or few, costs little.
    pub fn given(&self) -> ChunkGround {
        self.land.given()
    }

    /// The region of this stage's map that is `dx` and `dz` regions away from
    /// the one the column is in, as [`StageContext::map`] gives it. That of the
    /// column itself was made before the stage shapes it.
    ///
    /// # Errors
    ///
    /// As there.
    pub fn map(&self, dx: i32, dz: i32) -> Result<Option<Arc<[u8]>>, StageError> {
        self.land.map(dx, dz)
    }

    /// The ground given and the map as a value of its own, as
    /// [`StageContext::land`] is.
    pub fn land(&self) -> ShapeLand {
        self.land.clone()
    }

    /// The error of this stage, for the reason `why`.
    pub fn error(&self, why: impl Into<String>) -> StageError {
        self.land.placed().error(why)
    }
}

/// What a [`ShapeContext`] answers about the ground given and the stage's map,
/// without its borrows ([`ShapeContext::land`]): what [`LandView`] is for a
/// stage that runs, and like it not to be held after.
#[derive(Clone)]
pub struct ShapeLand {
    /// The chunk column that is shaped.
    position: [i64; 2],
    /// The index of the stage that asks in `atlas`.
    stage: usize,
    atlas: Arc<Atlas>,
    given: ChunkGround,
}

impl fmt::Debug for ShapeLand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShapeLand")
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}

impl ShapeLand {
    /// For the stage at index `stage` of `atlas`, which shapes the chunk column
    /// `position` and is given `given`.
    pub(crate) fn new(
        atlas: Arc<Atlas>,
        position: [i64; 2],
        stage: usize,
        given: ChunkGround,
    ) -> Self {
        Self {
            position,
            stage,
            atlas,
            given,
        }
    }

    /// [`ShapeContext::given`].
    pub fn given(&self) -> ChunkGround {
        self.given.clone()
    }

    /// [`ShapeContext::map`].
    ///
    /// # Errors
    ///
    /// As there.
    pub fn map(&self, dx: i32, dz: i32) -> Result<Option<Arc<[u8]>>, StageError> {
        self.atlas.region(self.stage, self.position, [dx, dz])
    }

    fn placed(&self) -> &Placed {
        &self.atlas.stages()[self.stage]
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
