//! The stages of generation a game writes (ADR 0055, 0056, 0057): what of them
//! belongs to a terrain, and how the jobs that make chunks run them.
//!
//! A [`Terrain`] is everything a chunk's blocks follow from: the engine's
//! definition of the land, the game's stages listed for it and the
//! [`StageSource`], where their code comes from. Two that are equal make the
//! same blocks. What a save names of it is `streaming::terrain_record`'s.
//!
//! [`Terrain::generator`] puts a [`GameStage`] among the engine's for each
//! listed stage. Each thread that runs one has a copy of the game's code of its
//! own, in a list of the thread: of a linked game its [`Stages`], and of a
//! hosted one another instance of its module. The first chunk of a generator has
//! the copy started ([`Stages::start`]), one started for another generator is
//! started again, one whose source is gone is dropped by the thread's next job
//! that makes a chunk ([`drop_unused_copies`]), and one that failed is not kept.
//! So a copy never carries over what it worked out for another terrain.
//!
//! A stage answers with bytes (`StageReply`), linked too: what it wrote is
//! checked here, id by id, before a block of it is used. Whatever goes wrong in
//! a module, as it starts or as it runs, is the error of the stage that was to
//! make the chunk.
//!
//! A reload gives the world another source ([`WorldStages`]), and a terrain
//! whose stages it declares too goes over to it ([`Terrain::moved_to`]). One
//! whose stages it does not declare keeps the old source, the only one that has
//! them (ADR 0057).
//!
//! On the web a job that makes a chunk runs in a Web Worker, in another copy of
//! the program, if its stages are those of a module. The source shares the
//! module and what its `hive_init` is given with the workers once
//! ([`SharedCode`]), and a terrain's bytes name them by number
//! ([`Terrain::encode`]). A worker makes of them a source of its own, one for
//! all the terrains that name it ([`StageSource::sent`]), whose instances run
//! inside the worker (`hive_module`). The stages of a linked game are values of
//! this copy, so the jobs that run them stay on the page's thread.

use std::cell::RefCell;
use std::fmt;
use std::mem;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use hive_api::wire::Wire;
use hive_api::{
    ChunkGround, Ground, Place, StageChunk, StageDef, StageHost, StageId, StageReply, StageStart,
    StageUse, StageWorld, Stages, StreamError,
};
use hive_jobs::{Jobs, Shared, shared};
use hive_module::WORKER_SCRIPT;
use hive_world::{BlockId, ChunkBlocks};
use hive_worldgen::{Generator, Land, LandView, Stage, StageContext, StageError, WorldGenDef};

use crate::module_game::{HostedStages, StageInstance};
use crate::{GameFault, convert};

/// The pool of a game, whose Web Workers, on the web, can run the stages of a
/// hosted one.
pub(crate) fn game_jobs() -> Jobs {
    Jobs::with_worker_script(WORKER_SCRIPT)
}

/// The code of a game's stages, which each thread that runs them copies.
///
/// Public because [`Run`](crate::program::Run) gives it, and, as that trait, in
/// a private module.
pub enum StageCode {
    /// A value of the game linked into the program. Behind a mutex because a
    /// [`Stages`] may be sent to another thread and not shared; held only while
    /// it is copied.
    Linked(Mutex<Box<dyn Stages>>),
    /// The module of a hosted game.
    Hosted(HostedStages),
}

impl fmt::Debug for StageCode {
    // The code has nothing to show.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Linked(_) => "Linked",
            Self::Hosted(_) => "Hosted",
        })
    }
}

impl From<Box<dyn Stages>> for StageCode {
    fn from(stages: Box<dyn Stages>) -> Self {
        Self::Linked(Mutex::new(stages))
    }
}

/// Where the stages of a terrain come from: the code of one game, linked or
/// hosted. A reload brings another.
///
/// Everything made with it holds it: the request, the orders owed and the jobs
/// in flight.
pub(crate) struct StageSource {
    /// Which one it is, never given twice: what a job's result says of the
    /// source it was made with, without holding it.
    number: u64,
    code: StageCode,
    /// The blocks of the world's registry: an id a stage writes is below it.
    blocks: usize,
    /// What another copy of the program makes its own source from; `None` for a
    /// linked game, and in that copy, which sends no jobs.
    shared: Option<SharedCode>,
}

/// The code of a hosted game's stages as the jobs of a pool find it. The bytes
/// are forgotten with the source, which each job holds until its result is taken.
struct SharedCode {
    /// The bytes of the module.
    wasm: Shared,
    /// The request of its `hive_init`.
    init: Shared,
}

impl SharedCode {
    fn new(stages: &HostedStages, jobs: &Jobs) -> Self {
        let (wasm, init) = stages.bytes();
        Self {
            wasm: jobs.share(Arc::clone(wasm)),
            init: jobs.share(Arc::clone(init)),
        }
    }
}

/// A source as the bytes of a job name it: its number, its blocks and the numbers
/// of its [`SharedCode`], the module first.
type SentSource = ((u64, u32), (u32, u32));

/// A [`ListedStage`] in those bytes, its fields in their order.
type SentStage = (StageId, (String, (u32, (Place, Vec<(String, f32)>))));

thread_local! {
    /// The sources made from the bytes of jobs on this thread. Weak: the
    /// generator kept for the next job holds the one in use
    /// (`streaming::decoded_generator`).
    static SENT: RefCell<Vec<Weak<StageSource>>> = const { RefCell::new(Vec::new()) };
}

impl fmt::Debug for StageSource {
    // The code has nothing to show.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StageSource")
            .field("number", &self.number)
            .field("blocks", &self.blocks)
            .finish_non_exhaustive()
    }
}

impl StageSource {
    /// Another copy of the code, not yet started.
    ///
    /// # Errors
    ///
    /// Why a module did not give another instance of itself.
    fn copy(&self) -> Result<CodeCopy, GameFault> {
        match &self.code {
            // A panic of `copy` leaves the value as it was: it takes `&self`.
            StageCode::Linked(stages) => Ok(CodeCopy::Linked(
                stages.lock().unwrap_or_else(PoisonError::into_inner).copy(),
            )),
            StageCode::Hosted(module) => module.instance().map(CodeCopy::Hosted),
        }
    }

    /// The source that a job's bytes name, in the copy of the program that the
    /// job was sent to: one for all its jobs, so that they share its instances.
    fn sent(((number, blocks), (wasm, init)): SentSource) -> Arc<Self> {
        SENT.with_borrow_mut(|sent| {
            sent.retain(|source| source.strong_count() > 0);
            let held = sent.iter().filter_map(Weak::upgrade);
            if let Some(source) = held.into_iter().find(|source| source.number == number) {
                return source;
            }
            let bytes =
                |number| shared(number).expect("the job's sender shares them until it ends");
            let code = HostedStages::sent(bytes(wasm), bytes(init));
            let source = Arc::new(Self {
                number,
                code: StageCode::Hosted(code),
                blocks: blocks as usize,
                shared: None,
            });
            sent.push(Arc::downgrade(&source));
            source
        })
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
    /// The stages `declared`, whose code is `code`, for a world whose registry
    /// has `blocks` blocks and whose chunks jobs of `jobs` make.
    pub(crate) fn new(
        declared: Vec<StageDef>,
        code: StageCode,
        blocks: usize,
        jobs: &Jobs,
    ) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let shared = match &code {
            StageCode::Linked(_) => None,
            StageCode::Hosted(stages) => Some(SharedCode::new(stages, jobs)),
        };
        Self {
            declared,
            source: Arc::new(StageSource {
                number: NEXT.fetch_add(1, Ordering::Relaxed),
                code,
                blocks,
                shared,
            }),
        }
    }

    /// The number of the source, as [`Terrain::source`] gives it.
    pub(crate) fn source(&self) -> u64 {
        self.source.number
    }

    /// The stage `old` of another source as this one declares it: under its
    /// name, with the same version and names of values. `None` if it does not.
    fn same(&self, old: &ListedStage) -> Option<ListedStage> {
        let (id, declared) = (0..)
            .zip(&self.declared)
            .find(|(_, declared)| declared.name == old.name)?;
        if declared.version != old.version || declared.values.len() != old.values.len() {
            return None;
        }
        // By name: the order they are declared in may be another.
        let values = declared
            .values
            .iter()
            .map(|name| old.values.iter().find(|(held, _)| held == name).cloned())
            .collect::<Option<_>>()?;
        Some(ListedStage {
            id: StageId::new(id),
            values,
            ..old.clone()
        })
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
        self.source() == other.source() && self.world == other.world && self.stages == other.stages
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

    /// The number of the source of its stages; `None` exactly when it has none.
    pub(crate) fn source(&self) -> Option<u64> {
        self.source.as_ref().map(|source| source.number)
    }

    /// This terrain with the code of `new`, which makes another of it although a
    /// save calls both the same. `None` if `new` does not declare each of its
    /// stages with the same version and values, or if it has no stage, and so is
    /// of no source.
    pub(crate) fn moved_to(&self, new: &WorldStages) -> Option<Self> {
        self.source.as_ref()?;
        let stages: Option<Arc<[ListedStage]>> =
            self.stages.iter().map(|stage| new.same(stage)).collect();
        Some(Self {
            world: self.world.clone(),
            stages: stages?,
            source: Some(Arc::clone(&new.source)),
        })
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

    /// Whether a job that runs the stages can be sent to another copy of the
    /// program: there are none, or they are a module's.
    pub(crate) fn travels(&self) -> bool {
        let code = self.source.as_ref().map(|source| &source.code);
        !matches!(code, Some(StageCode::Linked(_)))
    }

    /// Appends the terrain to `out`, for another copy of the program (ADR 0043,
    /// 0056). One that does not [travel](Self::travels) goes without its stages:
    /// only the map of the biomes sends it, which asks for the ground alone.
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        self.world.encode(out);
        let mut sent = Vec::new();
        if let Some(source) = &self.source
            && let Some(SharedCode { wasm, init }) = &source.shared
        {
            // At most 65 536 blocks: an id has 16 bits.
            let blocks = (source.number, source.blocks as u32);
            let source: SentSource = (blocks, (wasm.number(), init.number()));
            let stages: Vec<SentStage> = self
                .stages
                .iter()
                .cloned()
                .map(|stage| {
                    let of_values = (stage.version, (stage.place, stage.values));
                    (stage.id, (stage.name, of_values))
                })
                .collect();
            (source, stages).encode(&mut sent);
        }
        // Some kilobytes at most: the limits of `Setup::stage`.
        (sent.len() as u32).encode(out);
        out.extend_from_slice(&sent);
    }

    /// The terrain that [`encode`](Self::encode) wrote at the start of `bytes`,
    /// which moves past it.
    ///
    /// # Panics
    ///
    /// May panic on other bytes, or if the pool of the job does not hold what its
    /// source shared.
    pub(crate) fn decode(bytes: &mut &[u8]) -> Self {
        const WRITTEN: &str = "bytes that `encode` wrote";
        let world = WorldGenDef::decode(bytes);
        let (&len, rest) = bytes.split_first_chunk().expect(WRITTEN);
        let (sent, rest) = rest.split_at(u32::from_le_bytes(len) as usize);
        *bytes = rest;
        if sent.is_empty() {
            return world.into();
        }
        let (source, stages): (SentSource, Vec<SentStage>) = Wire::decode(sent).expect(WRITTEN);
        let listed = |(id, (name, (version, (place, values)))): SentStage| ListedStage {
            id,
            name,
            version,
            place,
            values,
        };
        Self {
            world,
            stages: stages.into_iter().map(listed).collect(),
            source: Some(StageSource::sent(source)),
        }
    }
}

/// A copy of the code of a game's stages.
enum CodeCopy {
    Linked(Box<dyn Stages>),
    Hosted(StageInstance),
}

impl CodeCopy {
    /// [`Stages::start`].
    ///
    /// # Errors
    ///
    /// What the module of a hosted game failed with.
    fn start(&mut self, world: &StageWorld) -> Result<(), GameFault> {
        match self {
            Self::Linked(stages) => {
                stages.start(world);
                Ok(())
            }
            Self::Hosted(instance) => instance.start(world),
        }
    }

    /// [`Stages::run`] of `stage` on `chunk`: what it made of it, and the chunk
    /// back.
    ///
    /// # Errors
    ///
    /// As [`start`](Self::start). The chunk is then gone.
    fn run(
        &mut self,
        stage: StageId,
        chunk: LentChunk,
    ) -> Result<(StageReply, LentChunk), GameFault> {
        match self {
            Self::Linked(stages) => {
                let mut view = StageChunk::new(&chunk, chunk.position, chunk.seed, chunk.uniform());
                stages.run(stage, &mut view);
                let reply = view.into_reply();
                Ok((reply, chunk))
            }
            Self::Hosted(instance) => instance.run(stage, chunk),
        }
    }
}

/// A copy of the code of a game's stages, of one thread.
struct ThreadCopy {
    /// Weak, so that a thread with nothing to do keeps no game's code alive.
    source: Weak<StageSource>,
    /// What it was started with. Held, so that its address is of no other.
    world: Arc<StageWorld>,
    code: CodeCopy,
}

thread_local! {
    /// The copies this thread made, one a source.
    static COPIES: RefCell<Vec<ThreadCopy>> = const { RefCell::new(Vec::new()) };
}

/// Drops this thread's copies of the code of games that are gone, as the module
/// a reload replaced. Every job that makes a chunk calls it, also one that runs
/// no stage: the game may have no more of them, and an instance of a module has
/// some megabytes of memory.
pub(crate) fn drop_unused_copies() {
    COPIES.with_borrow_mut(|copies| copies.retain(|copy| copy.source.strong_count() > 0));
}

impl ThreadCopy {
    /// Takes this thread's copy of `source` out of its list, or a new one,
    /// started for `world`. Out of the list, so that one that panics, or that
    /// is not put back because it failed, is gone.
    ///
    /// # Errors
    ///
    /// Why the module of a hosted game gave no copy, or why that did not start.
    fn take(source: &Arc<StageSource>, world: &Arc<StageWorld>) -> Result<Self, GameFault> {
        let held = COPIES.with_borrow_mut(|copies| {
            let of_source = |copy: &Self| std::ptr::eq(copy.source.as_ptr(), Arc::as_ptr(source));
            let index = copies.iter().position(of_source)?;
            Some(copies.swap_remove(index))
        });
        match held {
            // By address: another generator may have another land and the same
            // stages, and a copy may have kept what it asked of the first.
            Some(copy) if Arc::ptr_eq(&copy.world, world) => Ok(copy),
            held => {
                let mut code = match held {
                    Some(copy) => copy.code,
                    None => source.copy()?,
                };
                code.start(world)?;
                Ok(Self {
                    source: Arc::downgrade(source),
                    world: Arc::clone(world),
                    code,
                })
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
        let failed = |fault: GameFault| context.error(fault.to_string());
        let mut copy = ThreadCopy::take(&self.source, &self.world).map_err(failed)?;
        let chunk = LentChunk {
            position: convert::api_chunk(context.position()),
            seed: context.chunk_seed(),
            blocks: mem::take(blocks),
            land: context.land(),
        };
        let (reply, chunk) = copy.code.run(self.id, chunk).map_err(failed)?;
        *blocks = chunk.blocks;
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

/// The chunk a stage works on, as the stages before it left it, and the land:
/// what its [`StageChunk`] asks. Lent whole, as the world is to a hosted tick
/// (ADR 0033), since the imports of a module must own what they answer with.
pub(crate) struct LentChunk {
    pub(crate) position: hive_api::ChunkPos,
    /// The stage's seed there.
    pub(crate) seed: u64,
    blocks: ChunkBlocks,
    land: LandView,
}

impl LentChunk {
    /// The one block it is made of, if it is.
    pub(crate) fn uniform(&self) -> Option<hive_api::BlockId> {
        self.blocks.uniform().map(convert::api_block)
    }
}

/// What the land answers with, of which only a stage that shapes the ground can
/// make an error, and no game declares one yet (step 4 of the plan of M23b).
const SHAPED: &str = "no stage of a game shapes the ground";

impl StageHost for LentChunk {
    fn blocks(&self, out: &mut Vec<u8>) {
        self.blocks.write_ids(out);
    }

    fn ground(&self, x: i64, z: i64) -> Option<Ground> {
        let ground = self.land.ground(x, z).expect(SHAPED);
        ground.map(convert::api_ground)
    }

    fn chunk_ground(&self, cx: i64, cz: i64) -> Option<ChunkGround> {
        let ground = self.land.chunk_ground(cx, cz).expect(SHAPED)?;
        Some(ChunkGround::new(|x, z| {
            convert::api_ground(ground.at(x, z))
        }))
    }
}

#[cfg(test)]
mod tests;
