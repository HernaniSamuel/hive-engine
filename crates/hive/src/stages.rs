//! The stages of generation a game writes (ADR 0055, 0056, 0057, 0059, 0060):
//! what of them belongs to a terrain, and how the jobs that make chunks run
//! them.
//!
//! A [`Terrain`] is everything a chunk's blocks follow from: the engine's
//! definition of the land, the game's stages listed for it and the
//! [`StageSource`], where their code comes from. Two that are equal make the
//! same blocks. What a save names of it is `streaming::terrain_record`'s.
//!
//! [`Terrain::generator`] puts a [`GameStage`] among the engine's for each
//! listed stage. Each thread that runs one has copies of the game's code of its
//! own, mostly one, in a list of the thread: of a linked game its [`Stages`],
//! and of a hosted one another instance of its module. The first chunk of a
//! generator has the copy started ([`Stages::start`]), one started for another
//! generator is started again, one whose source is gone is dropped by the
//! thread's next job that makes a chunk ([`drop_unused_copies`]), and one that
//! failed is not kept. So a copy never carries over what it worked out for
//! another terrain.
//!
//! A copy writes chunks, plans the regions of a stage's map and shapes the
//! ground, and what it works on is lent to it: a [`LentChunk`], a [`LentRegion`]
//! or a [`LentColumn`], which the imports of a module answer from ([`Lent`]). A
//! question to one of them may need what a stage has not
//! made yet, such as the ground of a far column. This thread then makes it
//! inside the question, and since the copy that asks is out of the list, with a
//! second copy, which stays in the list after. Writing may ask for a shape and
//! that for a region, which asks for nothing of a stage: so there are three at
//! most.
//!
//! A stage answers with plain data ([`StageReply`], [`ShapeReply`]), linked too:
//! what it wrote is checked here, id by id, before a block of it is used.
//! Whatever goes wrong in a module, as it starts or as it runs, is the error of
//! the stage that was to answer. If that was inside the question of another, the
//! one that asks is told `None`, and what was lent to it keeps the error
//! ([`Kept`]), which is the chunk's whatever that stage then does.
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

use std::cell::{OnceCell, RefCell};
use std::fmt;
use std::mem;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use hive_api::wire::Wire;
use hive_api::{
    ChunkGround, Grid, Ground, MapHost, MapPart, MapRegion, Place, ShapeColumn, ShapeHost,
    ShapeReply, StageChunk, StageDef, StageHost, StageId, StageReply, StageStart, StageUse,
    StageWork, StageWorld, Stages, StreamError,
};
use hive_jobs::{Jobs, Shared, shared};
use hive_module::WORKER_SCRIPT;
use hive_world::{BlockId, ChunkBlocks};
use hive_worldgen::{
    Generator, Land, LandView, MapContext, MapLand, Shape, ShapeContext, ShapeLand, Stage,
    StageContext, StageError, WorldGenDef,
};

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
type SentStage = (StageId, (String, (u32, (Place, (SentValues, SentLimits)))));
type SentValues = Vec<(String, f32)>;
/// The side of its map and the limit of its ground.
type SentLimits = (Option<u16>, Option<u16>);

thread_local! {
    /// The sources made from the bytes of jobs on this thread. Weak: the
    /// generators kept for the next jobs hold those in use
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
    /// name, with the same version and names of values. `None` if it does not. Its
    /// map and its ground are those declared now, for which the version speaks
    /// (ADRs 0059 and 0060).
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
            name: declared.name.clone(),
            version: declared.version,
            place: old.place,
            values,
            map: declared.map,
            ground: declared.ground,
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
            map: declared.map,
            ground: declared.ground,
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
    /// [`StageDef::map`], which no save holds either.
    map: Option<u16>,
    /// [`StageDef::ground`], as `map`.
    ground: Option<u16>,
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
                        map: stage.map,
                        ground: stage.ground,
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
                    let limits = (stage.map, stage.ground);
                    let of_place = (stage.place, (stage.values, limits));
                    (stage.id, (stage.name, (stage.version, of_place)))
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
        let listed = |(id, (name, (version, (place, (values, limits))))): SentStage| {
            let (map, ground) = limits;
            ListedStage {
                id,
                name,
                version,
                place,
                values,
                map,
                ground,
            }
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

    /// [`Stages::run`] of `stage` on `chunk`: what it made of it, or what it
    /// failed with, as [`start`](Self::start) does; and the chunk back, which
    /// knows what failed in its questions ([`LentChunk::failed`]).
    fn run(
        &mut self,
        stage: StageId,
        chunk: LentChunk,
    ) -> (Result<StageReply, GameFault>, LentChunk) {
        match self {
            Self::Linked(stages) => {
                let mut view = StageChunk::new(&chunk, chunk.position, chunk.seed, chunk.uniform());
                stages.run(stage, &mut view);
                let reply = view.into_reply();
                (Ok(reply), chunk)
            }
            Self::Hosted(instance) => instance.run(stage, chunk),
        }
    }

    /// [`Stages::map`] of `stage` for `region`, which is not given back: no
    /// question to it can fail.
    ///
    /// # Errors
    ///
    /// As [`start`](Self::start).
    fn map(&mut self, stage: StageId, region: LentRegion) -> Result<Vec<u8>, GameFault> {
        match self {
            Self::Linked(stages) => {
                let view = MapRegion::new(&region, region.position, region.side);
                Ok(stages.map(stage, &view))
            }
            Self::Hosted(instance) => instance.map(stage, region),
        }
    }

    /// [`Stages::shape`] of `stage` on `column`, as [`run`](Self::run) gives it.
    fn shape(
        &mut self,
        stage: StageId,
        column: LentColumn,
    ) -> (Result<ShapeReply, GameFault>, LentColumn) {
        match self {
            Self::Linked(stages) => {
                let mut view = ShapeColumn::new(&column, column.position);
                stages.shape(stage, &mut view);
                let reply = view.into_reply();
                (Ok(reply), column)
            }
            Self::Hosted(instance) => instance.shape(stage, column),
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
    /// The copies this thread made and none of its calls has: one a source, or
    /// more if a stage ran inside the question of another.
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
            // The last one put back: of several that were in use one inside the
            // other, the outermost, so that each goes on with what it has kept.
            let index = copies.iter().rposition(of_source)?;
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

    /// Keeps the copy for the thread's next question.
    fn put_back(self) {
        COPIES.with_borrow_mut(|copies| copies.push(self));
    }
}

/// One of a game's stages among the engine's.
struct GameStage {
    id: StageId,
    name: String,
    /// As [`ListedStage`] has them.
    map: Option<u16>,
    ground: Option<u16>,
    source: Arc<StageSource>,
    /// Shared by the stages of one generator, which a copy is started for once.
    world: Arc<StageWorld>,
}

impl GameStage {
    /// This thread's copy of the code: see [`ThreadCopy::take`].
    fn copy(&self) -> Result<ThreadCopy, GameFault> {
        ThreadCopy::take(&self.source, &self.world)
    }
}

/// Why the block `id`, which a stage gave, fails it.
fn undeclared(id: usize) -> String {
    format!("it wrote block id {id}, which is not one the game declared")
}

impl Stage for GameStage {
    fn name(&self) -> &str {
        &self.name
    }

    fn run(&self, context: &StageContext<'_>, blocks: &mut ChunkBlocks) -> Result<(), StageError> {
        let failed = |fault: GameFault| context.error(fault.to_string());
        let mut copy = self.copy().map_err(failed)?;
        let chunk = LentChunk {
            position: convert::api_chunk(context.position()),
            seed: context.chunk_seed(),
            blocks: mem::take(blocks),
            land: context.land(),
            failed: Kept::default(),
        };
        let (reply, chunk) = copy.code.run(self.id, chunk);
        // First, and the copy goes too: it may have kept the `None` it was told.
        chunk.failed.check()?;
        let reply = reply.map_err(failed)?;
        *blocks = chunk.blocks;
        write(reply, self.source.blocks, blocks).map_err(|id| context.error(undeclared(id)))?;
        copy.put_back();
        Ok(())
    }

    fn map_side(&self) -> Option<u16> {
        self.map
    }

    fn map(&self, context: &MapContext<'_>) -> Result<Vec<u8>, StageError> {
        let failed = |fault: GameFault| context.error(fault.to_string());
        let mut copy = self.copy().map_err(failed)?;
        let region = LentRegion {
            position: context.position(),
            side: self.map.expect("asked only of a stage with a map"),
            land: context.land(),
        };
        let bytes = copy.code.map(self.id, region).map_err(failed)?;
        copy.put_back();
        Ok(bytes)
    }

    fn shapes(&self) -> Option<u16> {
        self.ground
    }

    fn shape(&self, context: &ShapeContext<'_>) -> Result<Option<Shape>, StageError> {
        let failed = |fault: GameFault| context.error(fault.to_string());
        let mut copy = self.copy().map_err(failed)?;
        let column = LentColumn {
            position: context.position(),
            land: context.land(),
            failed: Kept::default(),
        };
        let (reply, column) = copy.code.shape(self.id, column);
        // As in `run`.
        column.failed.check()?;
        let reply = reply.map_err(failed)?;
        let shape =
            shaped(&reply, self.source.blocks).map_err(|id| context.error(undeclared(id)))?;
        copy.put_back();
        Ok(shape)
    }
}

/// The engine's id of `id`, or its index back if it is not one of the `known`
/// blocks.
fn known_block(id: hive_api::BlockId, known: usize) -> Result<BlockId, usize> {
    let index = id.index();
    let bits = u16::try_from(index).ok().filter(|_| index < known);
    bits.map(BlockId::from_bits).ok_or(index)
}

/// What a stage replied as the engine's shape, `None` if it set nothing, or the
/// first id of it that is not one of the `known` blocks.
fn shaped(reply: &ShapeReply, known: usize) -> Result<Option<Shape>, usize> {
    let mut shape = None;
    for ([x, z], height, surface) in reply.set() {
        let surface = surface.map(|id| known_block(id, known)).transpose()?;
        let shape = shape.get_or_insert_with(Shape::new);
        shape.set(x, z, height.into(), surface);
    }
    Ok(shape)
}

/// Makes `blocks` what a stage replied, or gives the first id of it that is not
/// one of the `known` blocks.
fn write(reply: StageReply, known: usize, blocks: &mut ChunkBlocks) -> Result<(), usize> {
    match reply {
        StageReply::Untouched => {}
        StageReply::Filled(id) => blocks.fill(known_block(id, known)?),
        StageReply::Blocks(bytes) => {
            *blocks = ChunkBlocks::from_ids(&bytes, known).map_err(BlockId::index)?;
        }
    }
    Ok(())
}

/// The error of a stage that was to answer the question of another, which is told
/// `None`: kept for the engine to report in place of whatever that one then does.
#[derive(Default)]
struct Kept(OnceCell<StageError>);

impl Kept {
    /// What the stage that asked is told of `answer`.
    fn told<T>(&self, answer: Result<Option<T>, StageError>) -> Option<T> {
        answer.unwrap_or_else(|error| {
            // The first one stays: what came after may follow from it.
            self.0.get_or_init(|| error);
            None
        })
    }

    /// The error, if a question failed.
    fn check(&self) -> Result<(), StageError> {
        self.0.get().cloned().map_or(Ok(()), Err)
    }
}

/// What a copy works on, as the imports of a module have it: one of the three,
/// during the one call it is lent for.
pub(crate) enum Lent {
    Chunk(LentChunk),
    Region(LentRegion),
    Column(LentColumn),
}

impl Lent {
    /// The host that answers.
    pub(crate) fn work(&self) -> StageWork<'_> {
        match self {
            Self::Chunk(chunk) => StageWork::Chunk(chunk),
            Self::Region(region) => StageWork::Region(region),
            Self::Column(column) => StageWork::Column(column),
        }
    }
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
    failed: Kept,
}

impl LentChunk {
    /// The one block it is made of, if it is.
    pub(crate) fn uniform(&self) -> Option<hive_api::BlockId> {
        self.blocks.uniform().map(convert::api_block)
    }
}

impl StageHost for LentChunk {
    fn blocks(&self, out: &mut Vec<u8>) {
        self.blocks.write_ids(out);
    }

    fn ground(&self, x: i64, z: i64) -> Option<Ground> {
        let ground = self.failed.told(self.land.ground(x, z));
        ground.map(convert::api_ground)
    }

    fn chunk_ground(&self, cx: i64, cz: i64) -> Option<ChunkGround> {
        let ground = self.failed.told(self.land.chunk_ground(cx, cz))?;
        Some(convert::api_chunk_ground(&ground))
    }

    fn map(&self, dx: i32, dz: i32, from: u32) -> Option<MapPart> {
        let region = self.failed.told(self.land.map(dx, dz))?;
        Some(MapPart::new(&region, from))
    }
}

/// The region of its map a stage plans, and the land: what its [`MapRegion`]
/// asks. Nothing it asks for can fail.
pub(crate) struct LentRegion {
    pub(crate) position: [i64; 2],
    /// In chunks.
    side: u16,
    land: MapLand,
}

impl MapHost for LentRegion {
    fn grounds(&self, grid: &Grid) -> Option<Vec<Ground>> {
        let ground = |[x, z]: [i64; 2]| self.land.ground(x, z).map(convert::api_ground);
        grid.positions().map(ground).collect()
    }
}

/// The chunk column whose ground a stage shapes, as the stages before it left
/// it, and the stage's map: what its [`ShapeColumn`] asks.
pub(crate) struct LentColumn {
    pub(crate) position: [i64; 2],
    land: ShapeLand,
    failed: Kept,
}

impl ShapeHost for LentColumn {
    fn given(&self) -> ChunkGround {
        convert::api_chunk_ground(&self.land.given())
    }

    fn map(&self, dx: i32, dz: i32, from: u32) -> Option<MapPart> {
        let region = self.failed.told(self.land.map(dx, dz))?;
        Some(MapPart::new(&region, from))
    }
}

#[cfg(test)]
mod tests;
