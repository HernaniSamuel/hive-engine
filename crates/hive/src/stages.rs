//! The stages of generation a game writes (ADR 0055, 0056, 0057): what of them
//! belongs to a terrain, and how the jobs that make chunks run them.
//!
//! A [`Terrain`] is everything a chunk's blocks follow from: the engine's
//! definition of the land, the game's stages listed for it and the
//! [`StageSource`], where their code comes from. Two that are equal make the
//! same blocks. What a save names of it is `streaming::terrain_record`'s.
//!
//! [`Terrain::generator`] puts a [`GameStage`] among the engine's for each
//! listed stage. Each thread that runs one has a copy of the game's [`Stages`]
//! of its own, in a list of the thread: the first chunk of a generator has the
//! copy started ([`Stages::start`]), one started for another generator is
//! started again, one whose source is gone is dropped at the thread's next
//! stage, and one that failed is not kept. So a copy never carries over what it
//! worked out for another terrain.
//!
//! A stage answers with bytes (`StageReply`), linked too: what it wrote is
//! checked here, id by id, before a block of it is used.

use std::cell::RefCell;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use hive_api::{
    ChunkGround, Ground, Place, StageChunk, StageDef, StageHost, StageId, StageReply, StageStart,
    StageUse, StageWorld, Stages, StreamError,
};
use hive_world::{BlockId, ChunkBlocks};
use hive_worldgen::{Generator, Land, Stage, StageContext, StageError, WorldGenDef};

use crate::convert;

/// Where the code of a game's stages comes from: a value of the game linked
/// into the program, which each thread copies.
///
/// Everything made with it holds it: the request, the orders owed and the jobs
/// in flight.
pub(crate) struct StageSource {
    /// Behind a mutex because a [`Stages`] may be sent to another thread and not
    /// shared; held only while it is copied.
    linked: Mutex<Box<dyn Stages>>,
    /// The blocks of the world's registry: an id a stage writes is below it.
    blocks: usize,
}

impl fmt::Debug for StageSource {
    // The code has nothing to show.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StageSource")
            .field("blocks", &self.blocks)
            .finish_non_exhaustive()
    }
}

impl StageSource {
    /// Another copy of the code, not yet started.
    fn copy(&self) -> Box<dyn Stages> {
        // A panic of `copy` leaves the value as it was: it takes `&self`.
        self.linked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .copy()
    }
}

/// The stages a world's game declared, and their code.
#[derive(Debug)]
pub(crate) struct WorldStages {
    /// By [`StageId`].
    declared: Vec<StageDef>,
    source: Arc<StageSource>,
}

impl WorldStages {
    /// The stages `declared`, whose code is `linked`, for a world whose registry
    /// has `blocks` blocks.
    pub(crate) fn new(declared: Vec<StageDef>, linked: Box<dyn Stages>, blocks: usize) -> Self {
        Self {
            declared,
            source: Arc::new(StageSource {
                linked: Mutex::new(linked),
                blocks,
            }),
        }
    }

    /// The stage `used`, by the names of its declaration; `None` if it is not
    /// declared or its values do not fit.
    fn listed(&self, used: &StageUse) -> Option<ListedStage> {
        let StageUse {
            stage,
            place,
            values,
        } = used;
        let declared = self.declared.get(stage.index())?;
        if values.len() != declared.values.len() || !values.iter().all(|value| value.is_finite()) {
            return None;
        }
        let names = declared.values.iter().cloned();
        Some(ListedStage {
            id: *stage,
            name: declared.name.clone(),
            version: declared.version,
            place: *place,
            values: names.zip(values.iter().copied()).collect(),
        })
    }
}

/// A stage of the game's, as a terrain has it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ListedStage {
    /// Its number in the source, which no save holds.
    id: StageId,
    pub(crate) name: String,
    pub(crate) version: u32,
    pub(crate) place: Place,
    /// Each after its name.
    pub(crate) values: Vec<(String, f32)>,
}

/// What the chunks of a world are made from.
#[derive(Clone, Debug)]
pub(crate) struct Terrain {
    /// The seed and the land.
    pub(crate) world: WorldGenDef,
    /// In the order listed; shared, since each job has a terrain.
    stages: Arc<[ListedStage]>,
    /// Where the code of `stages` is; `None` exactly when there are none, so
    /// that a world without stages is the same whatever the game declares.
    source: Option<Arc<StageSource>>,
}

impl PartialEq for Terrain {
    fn eq(&self, other: &Self) -> bool {
        let same_source = match (&self.source, &other.source) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        same_source && self.world == other.world && self.stages == other.stages
    }
}

/// The terrain of a land alone.
impl From<WorldGenDef> for Terrain {
    fn from(world: WorldGenDef) -> Self {
        Self {
            world,
            stages: Arc::default(),
            source: None,
        }
    }
}

impl Terrain {
    /// The land `world` with the stages `uses` of a game that declared
    /// `declared`.
    ///
    /// # Errors
    ///
    /// [`StreamError::Stage`] with the first of `uses` that is not declared, is
    /// listed before, or has another number of values than declared or one that
    /// is not finite.
    pub(crate) fn new(
        world: WorldGenDef,
        declared: Option<&WorldStages>,
        uses: &[StageUse],
    ) -> Result<Self, StreamError> {
        let mut stages: Vec<ListedStage> = Vec::with_capacity(uses.len());
        for used in uses {
            let listed = declared
                .filter(|_| stages.iter().all(|stage| stage.id != used.stage))
                .and_then(|declared| declared.listed(used))
                .ok_or(StreamError::Stage(used.stage))?;
            stages.push(listed);
        }
        Ok(Self {
            world,
            source: declared
                .filter(|_| !stages.is_empty())
                .map(|declared| Arc::clone(&declared.source)),
            stages: stages.into(),
        })
    }

    /// This terrain with every setting of the land in its range
    /// ([`WorldGenDef::clamped`]) and its stages in the order they run, those
    /// before the trees first. A `-0.0` becomes `0.0`, and where there are no
    /// trees every stage is after them, so that terrains that make the same
    /// blocks are equal.
    #[must_use]
    pub(crate) fn clamped(self) -> Self {
        let world = self.world.clamped();
        let has_trees =
            matches!(&world.land, Land::Biomes { trees, .. } if !trees.as_slice().is_empty());
        let mut stages = self.stages.to_vec();
        // Stable: those of one place keep their order.
        stages.sort_by_key(|stage| stage.place == Place::AfterTrees);
        for stage in &mut stages {
            if !has_trees {
                stage.place = Place::AfterTrees;
            }
            for (_, value) in &mut stage.values {
                // Adding `0.0` turns a `-0.0` into `0.0`.
                *value += 0.0;
            }
        }
        Self {
            world,
            stages: stages.into(),
            ..self
        }
    }

    /// The game's stages, in the order listed.
    pub(crate) fn stages(&self) -> &[ListedStage] {
        &self.stages
    }

    /// A generator of this terrain, which must be [`clamped`](Self::clamped) if
    /// it has stages.
    pub(crate) fn generator(&self) -> Generator {
        let Some(source) = &self.source else {
            return Generator::new(&self.world);
        };
        let world = Arc::new(self.stage_world());
        let at = |place| {
            self.stages
                .iter()
                .filter(|stage| stage.place == place)
                .map(|stage| {
                    Box::new(GameStage {
                        id: stage.id,
                        name: stage.name.clone(),
                        source: Arc::clone(source),
                        world: Arc::clone(&world),
                    }) as Box<dyn Stage>
                })
                .collect()
        };
        Generator::with_game_stages(&self.world, at(Place::BeforeTrees), at(Place::AfterTrees))
    }

    /// What a copy of the code is told of this terrain.
    fn stage_world(&self) -> StageWorld {
        let biomes = match &self.world.land {
            Land::Biomes { biomes, .. } => biomes
                .as_slice()
                .iter()
                .map(|biome| biome.name.clone())
                .collect(),
            Land::Hills(_) | Land::Empty => Vec::new(),
        };
        let stages = self
            .stages
            .iter()
            .map(|stage| StageStart {
                stage: stage.id,
                seed: self.world.stage_seed(&stage.name),
                values: stage.values.iter().map(|&(_, value)| value).collect(),
            })
            .collect();
        StageWorld {
            seed: self.world.seed,
            biomes,
            stages,
        }
    }

    /// Appends the land to `out`, for another copy of the program (ADR 0043).
    /// The stages do not go along: a linked game's are a value of this one, so
    /// a job that runs them is never sent, and the map of the biomes, whose jobs
    /// are, asks for the ground alone.
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        self.world.encode(out);
    }

    /// The land that [`encode`](Self::encode) wrote at the start of `bytes`,
    /// which moves past it.
    pub(crate) fn decode(bytes: &mut &[u8]) -> Self {
        WorldGenDef::decode(bytes).into()
    }
}

/// A copy of the code of a game's stages, of one thread.
struct ThreadCopy {
    /// Weak, so that a thread with nothing to do keeps no game's code alive.
    source: Weak<StageSource>,
    /// What it was started with. Held, so that its address is of no other.
    world: Arc<StageWorld>,
    stages: Box<dyn Stages>,
}

thread_local! {
    /// The copies this thread made, one a source.
    static COPIES: RefCell<Vec<ThreadCopy>> = const { RefCell::new(Vec::new()) };
}

impl ThreadCopy {
    /// Takes this thread's copy of `source` out of its list, or a new one,
    /// started for `world`. Out of the list, so that one that panics, or that
    /// is not put back because it failed, is gone.
    fn take(source: &Arc<StageSource>, world: &Arc<StageWorld>) -> Self {
        let held = COPIES.with_borrow_mut(|copies| {
            copies.retain(|copy| copy.source.strong_count() > 0);
            let of_source = |copy: &Self| std::ptr::eq(copy.source.as_ptr(), Arc::as_ptr(source));
            let index = copies.iter().position(of_source)?;
            Some(copies.swap_remove(index))
        });
        match held {
            // By address: another generator may have another land and the same
            // stages, and a copy may have kept what it asked of the first.
            Some(copy) if Arc::ptr_eq(&copy.world, world) => copy,
            held => {
                let mut stages = held.map_or_else(|| source.copy(), |copy| copy.stages);
                stages.start(world);
                Self {
                    source: Arc::downgrade(source),
                    world: Arc::clone(world),
                    stages,
                }
            }
        }
    }

    /// Keeps the copy for the thread's next chunk.
    fn put_back(self) {
        COPIES.with_borrow_mut(|copies| copies.push(self));
    }
}

/// One of a game's stages among the engine's.
struct GameStage {
    id: StageId,
    name: String,
    source: Arc<StageSource>,
    /// Shared by the stages of one generator, which a copy is started for once.
    world: Arc<StageWorld>,
}

impl Stage for GameStage {
    fn name(&self) -> &str {
        &self.name
    }

    fn run(&self, context: &StageContext<'_>, blocks: &mut ChunkBlocks) -> Result<(), StageError> {
        let mut copy = ThreadCopy::take(&self.source, &self.world);
        let reply = {
            let host = ChunkHost { context, blocks };
            let mut chunk = StageChunk::new(
                &host,
                convert::api_chunk(context.position()),
                context.chunk_seed(),
                blocks.uniform().map(convert::api_block),
            );
            copy.stages.run(self.id, &mut chunk);
            chunk.into_reply()
        };
        write(reply, self.source.blocks, blocks).map_err(|id| {
            let why = format!("it wrote block id {id}, which is not one the game declared");
            context.error(why)
        })?;
        copy.put_back();
        Ok(())
    }
}

/// Makes `blocks` what a stage replied, or gives the first id of it that is not
/// one of the `known` blocks.
fn write(reply: StageReply, known: usize, blocks: &mut ChunkBlocks) -> Result<(), usize> {
    match reply {
        StageReply::Untouched => {}
        StageReply::Filled(id) => {
            let index = id.index();
            let bits = u16::try_from(index).ok().filter(|_| index < known);
            blocks.fill(BlockId::from_bits(bits.ok_or(index)?));
        }
        StageReply::Blocks(bytes) => {
            *blocks = ChunkBlocks::from_ids(&bytes, known).map_err(BlockId::index)?;
        }
    }
    Ok(())
}

/// What a stage's [`StageChunk`] asks: the chunk as the stages before it left
/// it, and the land.
struct ChunkHost<'a> {
    context: &'a StageContext<'a>,
    blocks: &'a ChunkBlocks,
}

impl StageHost for ChunkHost<'_> {
    fn blocks(&self, out: &mut Vec<u8>) {
        self.blocks.write_ids(out);
    }

    fn ground(&self, x: i64, z: i64) -> Option<Ground> {
        self.context.ground(x, z).map(convert::api_ground)
    }

    fn chunk_ground(&self, cx: i64, cz: i64) -> Option<ChunkGround> {
        let ground = self.context.chunk_ground(cx, cz)?;
        Some(ChunkGround::new(|x, z| {
            convert::api_ground(ground.at(x, z))
        }))
    }
}

#[cfg(test)]
mod tests;
