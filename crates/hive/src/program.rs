//! What a [`Runner`](crate::Runner) runs: a game linked into the program, any
//! [`Game`], or one hosted as a module, [`ModuleGame`](crate::ModuleGame)
//! (ADR 0035). The calls of a hosted game may fail, with a
//! [`GameFault`](crate::GameFault).

use std::ops::{Deref, DerefMut};

use hive_api::{Declarations, KnownNames};

use crate::stages::StageCode;
use crate::{
    Frame, Game, GameFault, OpenError, PresentInput, RestoreError, Setup, SetupError, TickInput,
    TickRate, World, WorldState,
};

/// A game a [`Runner`](crate::Runner) can run: every [`Game`], linked into the
/// program, and [`ModuleGame`](crate::ModuleGame), hosted. Sealed: there are
/// no others, and its methods are the engine's.
///
/// Its associated type `StartError` says why one did not start:
/// [`SetupError`] for a linked game, [`GameFault`] for a hosted one.
pub trait Program: Run {}

impl<T: Run> Program for T {}

/// The engine's calls to a [`Program`]. The trait is public in a private
/// module, so it cannot be named, implemented or called outside this crate.
pub trait Run: 'static {
    /// Why the game does not start.
    type StartError: std::error::Error
        + From<SetupError>
        + Into<OpenError>
        + Into<GameFault>
        + 'static;

    /// [`Game::init`]: what the game declares, for a world that already has
    /// the blocks and textures of `known` (none, unless a reload).
    fn start(
        &mut self,
        rate: TickRate,
        known: &KnownNames,
    ) -> Result<Declarations, Self::StartError>;

    /// [`Game::stages`], after [`start`](Self::start) gave `declared`: the code
    /// of the stages it declared, or `None` if it declared none.
    fn stage_code(&self, declared: &Declarations) -> Result<Option<StageCode>, Self::StartError>;

    /// [`Game::restore`], as the game starts.
    fn give_state(&mut self, saved: &[u8]) -> Result<Result<(), RestoreError>, Self::StartError>;

    /// The state a reload would continue from, taken as the game starts (ADR
    /// 0036), into `out`, which is empty. A linked game has no reload, so this
    /// leaves `out` alone.
    fn start_state(&mut self, out: &mut Vec<u8>) -> Result<(), Self::StartError>;

    /// [`start_state`](Self::start_state) while the game runs.
    fn keep_state(&mut self, out: &mut Vec<u8>) -> Result<(), GameFault>;

    /// [`Game::save`], into `out`, which is empty.
    fn save_state(&mut self, out: &mut Vec<u8>) -> Result<(), GameFault>;

    /// [`Game::tick`] over `world`, which is home again when this returns,
    /// after a fault too.
    fn run_tick(&mut self, input: &TickInput, world: &mut Home) -> Result<(), GameFault>;

    /// What a runner does to its caller's frame before [`draw`](Self::draw): a
    /// linked game draws on a default frame, while a module sends a whole one,
    /// so the old picture stays until it has.
    fn before_draw(frame: &mut Frame);

    /// [`Game::present`] into `frame`, which a fault leaves as it was.
    fn draw(&self, input: &PresentInput, frame: &mut Frame) -> Result<(), GameFault>;
}

impl<G: Game> Run for G {
    type StartError = SetupError;

    fn start(&mut self, rate: TickRate, known: &KnownNames) -> Result<Declarations, SetupError> {
        let mut setup = Setup::with_known(rate, known);
        self.init(&mut setup)?;
        Ok(setup.into_declarations())
    }

    fn stage_code(&self, declared: &Declarations) -> Result<Option<StageCode>, SetupError> {
        if declared.stages.is_empty() {
            return Ok(None);
        }
        let stages = self.stages().ok_or(SetupError::NoStages)?;
        Ok(Some(stages.into()))
    }

    fn give_state(&mut self, saved: &[u8]) -> Result<Result<(), RestoreError>, SetupError> {
        Ok(self.restore(saved))
    }

    fn start_state(&mut self, _: &mut Vec<u8>) -> Result<(), SetupError> {
        Ok(())
    }

    fn keep_state(&mut self, _: &mut Vec<u8>) -> Result<(), GameFault> {
        Ok(())
    }

    fn save_state(&mut self, out: &mut Vec<u8>) -> Result<(), GameFault> {
        self.save(out);
        Ok(())
    }

    fn run_tick(&mut self, input: &TickInput, world: &mut Home) -> Result<(), GameFault> {
        self.tick(input, &mut World::new(&mut **world));
        Ok(())
    }

    fn before_draw(frame: &mut Frame) {
        frame.reset();
    }

    fn draw(&self, input: &PresentInput, frame: &mut Frame) -> Result<(), GameFault> {
        self.present(input, frame);
        Ok(())
    }
}

/// Where a simulation's [`WorldState`] is: here, except while a hosted tick has
/// it, since the imports that reach it must own it (ADR 0033). Boxed, so that
/// lending it moves a pointer.
#[derive(Debug)]
pub struct Home(Option<Box<WorldState>>);

/// Why the world cannot be gone: only a hosted tick takes it, and gives it back
/// before it returns.
const AWAY: &str = "the world is home between the calls of a game";

impl Home {
    pub(crate) fn new(world: WorldState) -> Self {
        Self(Some(Box::new(world)))
    }

    /// Takes the world out, until [`give_back`](Self::give_back).
    pub(crate) fn lend(&mut self) -> Box<WorldState> {
        self.0.take().expect(AWAY)
    }

    pub(crate) fn give_back(&mut self, world: Box<WorldState>) {
        self.0 = Some(world);
    }
}

impl Deref for Home {
    type Target = WorldState;

    fn deref(&self) -> &WorldState {
        self.0.as_deref().expect(AWAY)
    }
}

impl DerefMut for Home {
    fn deref_mut(&mut self) -> &mut WorldState {
        self.0.as_deref_mut().expect(AWAY)
    }
}
