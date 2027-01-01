//! A game that runs as a WebAssembly module (ADR 0033, 0035): `hive` encodes
//! the calls of its entry points, answers its imports with the [`WorldState`],
//! and trusts nothing it sends.

use std::cell::RefCell;
use std::fmt;

use hive_api::wire::{ABI, Wire};
use hive_api::{Declarations, KnownNames, Op, PANIC_IMPORT, StageOp, dispatch};
use hive_module::{Imports, Instance, Module, ModuleError};

use crate::program::{Home, Run};
use crate::{
    Frame, OpenError, Options, PresentInput, RestoreError, Setup, SetupError, Stages, TickInput,
    TickRate, WorldState,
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
    /// One of its stages of generation could not make a chunk, as by writing a
    /// block the game did not declare. Until stages run in modules (M23a), also
    /// a module that declares one, as it starts.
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
#[derive(Debug, Default)]
struct Answers {
    /// The world, during `hive_tick` alone.
    world: Option<Box<WorldState>>,
    /// What the module's panic hook sent.
    panic: Option<String>,
}

impl Imports for Answers {
    fn max_reply(&self, import: usize) -> usize {
        // The panic message has no reply, and the operations of a stage are
        // refused before they write one.
        Op::ALL.get(import).map_or(0, |op| op.max_reply())
    }

    fn call(&mut self, import: usize, request: &[u8], reply: &mut Vec<u8>) -> Result<(), String> {
        // No stage runs in a module yet, so nothing answers these.
        if (Op::ALL.len()..Op::ALL.len() + StageOp::ALL.len()).contains(&import) {
            return Err("a chunk can only be reached while a stage runs".to_owned());
        }
        let Some(&op) = Op::ALL.get(import) else {
            // Lossy: the module is failing already, and the message is all
            // there is to say why.
            self.panic = Some(String::from_utf8_lossy(request).into_owned());
            return Ok(());
        };
        // A game reads and writes its world in a tick only (ADR 0013).
        let world = self
            .world
            .as_deref_mut()
            .ok_or("the world can only be reached in a tick")?;
        dispatch(op, request, world, reply).map_err(|error| error.to_string())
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
        let instance = Instance::new(module, IMPORTS, Answers::default())?;
        Ok(Self {
            running: RefCell::new(Running {
                instance,
                request: Vec::new(),
                reply: Vec::new(),
            }),
            options,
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
        // Until stages run in modules, one that declares any does not start,
        // instead of showing a world without them.
        if let Some(stage) = declared.stages.first() {
            return Err(GameFault::Stage {
                stage: stage.name.clone(),
                why: "the stages of a game built as a module do not run yet".to_owned(),
            });
        }
        Ok(declared)
    }

    fn stage_code(&self, _: &Declarations) -> Result<Option<Box<dyn Stages>>, GameFault> {
        // `start` refused a module that declares one.
        Ok(None)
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
