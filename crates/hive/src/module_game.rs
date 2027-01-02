//! A game that runs as a WebAssembly module (ADR 0033, 0035): `hive` encodes
//! the calls of its entry points, answers its imports with the [`WorldState`],
//! and trusts nothing it sends.
//!
//! Its stages of generation run in other instances of the same module, which the
//! threads that make chunks have ([`HostedStages`], ADR 0056). What an import
//! reaches depends on the instance: the game's has the world, during a tick
//! alone, and one of the stages has what a stage is at work on ([`Lent`]): a
//! chunk, a region of its map or a chunk column, each during its export alone.
//! On the web those of the stages are in the Web Workers, which get the module's
//! bytes and the request of its `hive_init` (`stages`).

use std::cell::RefCell;
use std::fmt;
use std::sync::Arc;

use hive_api::wire::{ABI, Wire};
use hive_api::{
    Declarations, KnownNames, Op, PANIC_IMPORT, ShapeReply, StageId, StageOp, StageOpError,
    StageReply, StageWorld, dispatch, dispatch_stage,
};
use hive_module::{Imports, Instance, Module, ModuleError};

use crate::program::{Home, Run};
use crate::stages::{Lent, LentChunk, LentColumn, LentRegion, StageCode};
use crate::{
    Frame, OpenError, Options, PresentInput, RestoreError, Setup, SetupError, TickInput, TickRate,
    WorldState,
};

/// The imports the engine offers a module: the operations of the API, each at
/// the position of its number, those of a stage in their order, and the message
/// of a panic after them.
const IMPORTS: &[&str] = &{
    let mut names = [PANIC_IMPORT; Op::ALL.len() + StageOp::ALL.len() + 1];
    let mut index = 0;
    while index < Op::ALL.len() {
        names[index] = Op::ALL[index].name();
        index += 1;
    }
    let mut stage = 0;
    while stage < StageOp::ALL.len() {
        names[index + stage] = StageOp::ALL[stage].name();
        stage += 1;
    }
    names
};

/// Why a game cannot go on: the module of a hosted one is at fault (ADR 0033,
/// 0036), a stage of generation of either failed (ADR 0056), or, as a hosted one
/// starts, what it declares is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GameFault {
    /// The module was built for this other number of the ABI.
    Abi(u32),
    /// The module could not be run: a trap, an address outside its memory, an
    /// export it lacks or an import it used wrongly.
    Module(ModuleError),
    /// The game panicked: the message and the place.
    Panic(String),
    /// A reply of the module's is not what the export gives.
    Reply(String),
    /// A declaration of its `init` was refused, as a linked game's is.
    Setup(SetupError),
    /// One of its stages of generation could not do its part of a chunk: it gave
    /// a block the game did not declare or a region of its map that is too large
    /// or, in a module, failed in any of the ways above.
    Stage {
        /// The name of the stage.
        stage: String,
        /// What went wrong.
        why: String,
    },
}

impl fmt::Display for GameFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Abi(module) => write!(
                f,
                "the module was built for version {module} of the ABI, and this engine has {ABI}"
            ),
            Self::Module(error) => error.fmt(f),
            Self::Panic(message) => f.write_str(message),
            Self::Reply(why) => write!(f, "the module's reply does not decode: {why}"),
            Self::Setup(error) => error.fmt(f),
            Self::Stage { stage, why } => write!(f, "the stage {stage:?} failed: {why}"),
        }
    }
}

impl std::error::Error for GameFault {}

impl From<SetupError> for GameFault {
    fn from(error: SetupError) -> Self {
        Self::Setup(error)
    }
}

impl From<GameFault> for OpenError {
    fn from(fault: GameFault) -> Self {
        match fault {
            GameFault::Setup(error) => Self::Setup(error),
            fault => Self::Fault(fault),
        }
    }
}

/// What the imports of the module reach.
#[derive(Default)]
struct Answers {
    /// The world, during `hive_tick` alone.
    world: Option<Box<WorldState>>,
    /// What a stage is at work on, during `hive_stage`, `hive_map` or
    /// `hive_shape` alone.
    lent: Option<Lent>,
    /// What the module's panic hook sent.
    panic: Option<String>,
}

impl Imports for Answers {
    fn max_reply(&self, import: usize) -> usize {
        match Called::of(import) {
            Called::World(op) => op.max_reply(),
            Called::Stage(op) => op.max_reply(),
            Called::Panic => 0,
        }
    }

    fn call(&mut self, import: usize, request: &[u8], reply: &mut Vec<u8>) -> Result<(), String> {
        match Called::of(import) {
            Called::World(op) => {
                // A game reads and writes its world in a tick only (ADR 0013).
                let world = self
                    .world
                    .as_deref_mut()
                    .ok_or("the world can only be reached in a tick")?;
                dispatch(op, request, world, reply).map_err(|error| error.to_string())
            }
            Called::Stage(op) => self
                .lent
                .as_ref()
                .ok_or(StageOpError::Away(op))
                .and_then(|lent| dispatch_stage(op, request, lent.work(), reply))
                .map_err(|error| error.to_string()),
            Called::Panic => {
                // Lossy: the module is failing already, and the message is all
                // there is to say why.
                self.panic = Some(String::from_utf8_lossy(request).into_owned());
                Ok(())
            }
        }
    }
}

/// An import, by its position in [`IMPORTS`].
enum Called {
    World(Op),
    Stage(StageOp),
    Panic,
}

impl Called {
    fn of(import: usize) -> Self {
        let stage = || StageOp::ALL.get(import.checked_sub(Op::ALL.len())?);
        match (Op::ALL.get(import), stage()) {
            (Some(&op), _) => Self::World(op),
            (None, Some(&op)) => Self::Stage(op),
            (None, None) => Self::Panic,
        }
    }
}

/// The instance and the buffers of its exports' messages, kept for their
/// allocations.
struct Running {
    instance: Instance<Answers>,
    request: Vec<u8>,
    reply: Vec<u8>,
}

impl Running {
    /// An instance of `module`, on which nothing ran yet.
    fn new(module: &Module) -> Result<Self, ModuleError> {
        Ok(Self {
            instance: Instance::new(module, IMPORTS, Answers::default())?,
            request: Vec::new(),
            reply: Vec::new(),
        })
    }

    /// Calls the export `export` with what [`request`](Self::request) holds,
    /// leaving the reply in [`reply`](Self::reply).
    fn call(&mut self, export: &str) -> Result<(), GameFault> {
        self.instance.imports().panic = None;
        self.instance
            .call(export, &self.request, &mut self.reply)
            .map_err(|error| self.fault(error))
    }

    /// The fault of a call that failed: a panic says more than the trap it ends
    /// in.
    fn fault(&mut self, error: ModuleError) -> GameFault {
        match self.instance.imports().panic.take() {
            Some(message) => GameFault::Panic(message),
            None => GameFault::Module(error),
        }
    }

    /// Puts `value` alone in the request.
    fn ask(&mut self, value: &impl Wire) {
        self.request.clear();
        value.encode(&mut self.request);
    }

    /// The value the reply holds.
    fn answer<T: Wire>(&self) -> Result<T, GameFault> {
        T::decode(&self.reply).map_err(|error| GameFault::Reply(error.to_string()))
    }
}

/// A game that runs in an instance of a [`Module`], for a
/// [`Runner`](crate::Runner) as a linked [`Game`](crate::Game) is (ADR 0035).
///
/// A runner's `new` and `open` then fail with a [`GameFault`] if the module
/// does not start. A module that fails later pauses the game
/// ([`Runner::fault`](crate::Runner::fault)).
pub struct ModuleGame {
    /// In a `RefCell` since `present` takes `&self`; no call is made while
    /// another runs.
    running: RefCell<Running>,
    options: Options,
    module: Module,
    /// The code of its stages, once it started and if it declared any.
    stages: Option<HostedStages>,
}

impl fmt::Debug for ModuleGame {
    // The instance has nothing to show.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModuleGame")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl ModuleGame {
    /// An instance of `module`, whose game the runner makes from `options`.
    ///
    /// # Errors
    ///
    /// A [`ModuleError`] if the module cannot be instantiated, as one that asks
    /// for an import this engine lacks.
    pub fn new(module: &Module, options: Options) -> Result<Self, ModuleError> {
        Ok(Self {
            running: RefCell::new(Running::new(module)?),
            options,
            module: module.clone(),
            stages: None,
        })
    }

    /// What the game is made from, for the module that replaces this one.
    pub(crate) fn options(&self) -> &Options {
        &self.options
    }

    /// Changes what the next module is given, which is how a test makes a
    /// reload of the same module declare something else.
    #[cfg(test)]
    pub(crate) fn set_options(&mut self, options: Options) {
        self.options = options;
    }
}

/// The stages of a hosted game: its module, and what an instance of it starts
/// with to be a copy of the running one's stages.
#[derive(Clone)]
pub struct HostedStages {
    module: Module,
    /// The request its `hive_init` was given, encoded once.
    init: Arc<[u8]>,
}

impl HostedStages {
    /// The stages of a game whose [`bytes`](Self::bytes) another copy of the
    /// program shared with this one, which only decodes jobs: a Web Worker.
    ///
    /// # Panics
    ///
    /// On native, where only tests do so, if `wasm` is not a module.
    pub(crate) fn sent(wasm: Arc<[u8]>, init: Arc<[u8]>) -> Self {
        let module = Module::for_worker(wasm).expect("the module of a game that runs");
        Self { module, init }
    }

    /// The bytes of the module and the request of its `hive_init`.
    pub(crate) fn bytes(&self) -> (&Arc<[u8]>, &Arc<[u8]>) {
        (self.module.wasm(), &self.init)
    }

    /// Another instance, after its `hive_init`.
    ///
    /// # Errors
    ///
    /// Why it did not start. The same module did with the same request, so it is
    /// one that does not always do the same, or that had no memory left to have.
    pub(crate) fn instance(&self) -> Result<StageInstance, GameFault> {
        let mut running = Running::new(&self.module).map_err(GameFault::Module)?;
        running.request.extend_from_slice(&self.init);
        running.call("hive_init")?;
        // What it declares is known; only whether it did matters.
        let declared: Result<Declarations, SetupError> = running.answer()?;
        declared?;
        Ok(StageInstance { running })
    }
}

/// An instance that runs the stages of a hosted game, for one thread, and never
/// its ticks.
pub(crate) struct StageInstance {
    running: Running,
}

impl StageInstance {
    /// [`Stages::start`](hive_api::Stages::start), by `hive_stages`.
    pub(crate) fn start(&mut self, world: &StageWorld) -> Result<(), GameFault> {
        self.running.ask(world);
        self.running.call("hive_stages")?;
        self.running.answer()
    }

    /// [`Stages::run`](hive_api::Stages::run), by `hive_stage`: what `stage` made
    /// of `chunk` or the module's fault, and `chunk` back.
    pub(crate) fn run(
        &mut self,
        stage: StageId,
        chunk: LentChunk,
    ) -> (Result<StageReply, GameFault>, LentChunk) {
        let request = (stage, (chunk.position, (chunk.seed, chunk.uniform())));
        let (result, lent) = self.work("hive_stage", &request, Lent::Chunk(chunk));
        let Lent::Chunk(chunk) = lent else {
            unreachable!("what was lent comes back");
        };
        (result.and_then(|()| self.running.answer()), chunk)
    }

    /// [`Stages::map`](hive_api::Stages::map), by `hive_map`, whose whole reply is
    /// the region's bytes.
    pub(crate) fn map(&mut self, stage: StageId, region: LentRegion) -> Result<Vec<u8>, GameFault> {
        let [x, z] = region.position;
        let (result, _) = self.work("hive_map", &(stage, (x, z)), Lent::Region(region));
        // Taken, not copied: the next call makes the room it needs.
        result.map(|()| std::mem::take(&mut self.running.reply))
    }

    /// [`Stages::shape`](hive_api::Stages::shape), by `hive_shape`, as
    /// [`run`](Self::run) gives it.
    pub(crate) fn shape(
        &mut self,
        stage: StageId,
        column: LentColumn,
    ) -> (Result<ShapeReply, GameFault>, LentColumn) {
        let [x, z] = column.position;
        let (result, lent) = self.work("hive_shape", &(stage, (x, z)), Lent::Column(column));
        let Lent::Column(column) = lent else {
            unreachable!("what was lent comes back");
        };
        (result.and_then(|()| self.running.answer()), column)
    }

    /// Calls `export` with `request`, its imports answered by `lent`, which comes
    /// back whatever happened.
    fn work(
        &mut self,
        export: &str,
        request: &impl Wire,
        lent: Lent,
    ) -> (Result<(), GameFault>, Lent) {
        let running = &mut self.running;
        running.ask(request);
        running.instance.imports().lent = Some(lent);
        let result = running.call(export);
        // Only this function takes it out.
        let lent = running.instance.imports().lent.take();
        (result, lent.expect("it was lent for the call alone"))
    }
}

/// `declared`, which a module sent, declared again in a [`Setup`] of the
/// engine's, so that it is checked as a linked game's declarations are, with the
/// same `known` names and so to the same ids.
fn redeclare(
    declared: &Declarations,
    rate: TickRate,
    known: &KnownNames,
) -> Result<Declarations, SetupError> {
    let mut setup = Setup::with_known(rate, known);
    for action in &declared.actions {
        setup.action(&action.name, action.default)?;
    }
    for param in &declared.params {
        setup.param(&param.name, param.min..=param.max, param.default)?;
    }
    for texture in &declared.textures {
        setup.texture(texture)?;
    }
    for block in &declared.blocks {
        setup.block(block)?;
    }
    for sound in &declared.sounds {
        setup.sound(sound)?;
    }
    for biome in &declared.biomes {
        setup.biome(biome.clone())?;
    }
    for tree in &declared.trees {
        setup.tree(tree.clone())?;
    }
    for stage in &declared.stages {
        setup.stage(stage.clone())?;
    }
    Ok(setup.into_declarations())
}

impl Run for ModuleGame {
    type StartError = GameFault;

    fn start(&mut self, rate: TickRate, known: &KnownNames) -> Result<Declarations, GameFault> {
        let running = self.running.get_mut();
        let abi = running
            .instance
            .number("hive_abi")
            .map_err(|error| running.fault(error))?;
        if abi != ABI {
            return Err(GameFault::Abi(abi));
        }
        running.request.clear();
        self.options.encode(&mut running.request);
        rate.encode(&mut running.request);
        known.encode(&mut running.request);
        running.call("hive_init")?;
        let declared: Result<Declarations, SetupError> = running.answer()?;
        let declared = redeclare(&declared?, rate, known)?;
        // The request is still that of `hive_init`.
        self.stages = (!declared.stages.is_empty()).then(|| HostedStages {
            module: self.module.clone(),
            init: running.request.as_slice().into(),
        });
        Ok(declared)
    }

    fn stage_code(&self, _: &Declarations) -> Result<Option<StageCode>, GameFault> {
        // The module itself refused a game that gives none (`hive_init`).
        Ok(self.stages.clone().map(StageCode::Hosted))
    }

    fn give_state(&mut self, saved: &[u8]) -> Result<Result<(), RestoreError>, GameFault> {
        let running = self.running.get_mut();
        running.request.clear();
        running.request.extend_from_slice(saved);
        running.call("hive_restore")?;
        running.answer()
    }

    fn start_state(&mut self, out: &mut Vec<u8>) -> Result<(), GameFault> {
        self.save_state(out)
    }

    fn keep_state(&mut self, out: &mut Vec<u8>) -> Result<(), GameFault> {
        self.save_state(out)
    }

    fn save_state(&mut self, out: &mut Vec<u8>) -> Result<(), GameFault> {
        let running = self.running.get_mut();
        running.request.clear();
        running.call("hive_save")?;
        out.extend_from_slice(&running.reply);
        Ok(())
    }

    fn run_tick(&mut self, input: &TickInput, world: &mut Home) -> Result<(), GameFault> {
        let running = self.running.get_mut();
        running.ask(input);
        running.instance.imports().world = Some(world.lend());
        let result = running.call("hive_tick");
        // Back whatever happened: only this function takes it out.
        if let Some(lent) = running.instance.imports().world.take() {
            world.give_back(lent);
        }
        result?;
        running.answer()
    }

    fn before_draw(_: &mut Frame) {}

    fn draw(&self, input: &PresentInput, frame: &mut Frame) -> Result<(), GameFault> {
        let running = &mut *self.running.borrow_mut();
        running.ask(input);
        running.call("hive_present")?;
        *frame = running.answer()?;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests;
