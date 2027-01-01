//! The trait a game implements, and what it says when it cannot restore its
//! saved state.

use std::fmt;

use crate::{Frame, PresentInput, Setup, SetupError, Stages, TickInput, World};

/// Why a game could not take back the state it saved
/// ([`Game::restore`]), in its own words. A save then does not open and stays
/// as it was, and a reload is refused and the old game goes on (ADR 0036).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreError(pub String);

impl fmt::Display for RestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RestoreError {}

/// A game: its state, how it advances, and how it looks.
///
/// The entry points are fixed and take plain data (ADR 0003), so that the
/// same game runs linked into its launcher or as a hot-reloadable WebAssembly
/// module ([`module!`](crate::module), ADR 0033, 0035), and the engine calls
/// it the same way. The game keeps its state in `self`, including the values
/// of the previous tick it needs to interpolate. What of it must outlive that
/// value, in a save or across a reload of a module, goes through
/// [`save`](Self::save) and [`restore`](Self::restore) (ADR 0032, 0036).
pub trait Game: 'static {
    /// Called once, before the first tick: declares the game's actions
    /// ([`Setup::action`]), parameters ([`Setup::param`]), textures
    /// ([`Setup::texture`]), blocks ([`Setup::block`]), sounds
    /// ([`Setup::sound`]), biomes ([`Setup::biome`]), trees
    /// ([`Setup::tree`]) and stages of generation ([`Setup::stage`]) and keeps
    /// the [`ActionId`](crate::ActionId)s, [`ParamId`](crate::ParamId)s,
    /// [`TextureId`](crate::TextureId)s, [`BlockId`](crate::BlockId)s,
    /// [`SoundId`](crate::SoundId)s and [`StageId`](crate::StageId)s.
    ///
    /// # Errors
    ///
    /// Returns the first [`SetupError`] of a declaration, which stops the game
    /// from starting, or, on a reload of a hosted game, refuses the reload: the
    /// old game goes on (ADR 0036).
    fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError>;

    /// The code of the stages [`init`](Self::init) declared
    /// ([`Setup::stage`]), which the engine copies for each thread that makes
    /// chunks (ADR 0056). Asked for once, after `init`, of a game that declared
    /// one: it may hold what `init` learned, such as block ids, and never the
    /// state of the game. By default there is none, and a game that declared a
    /// stage does not start ([`SetupError::NoStages`]).
    fn stages(&self) -> Option<Box<dyn Stages>> {
        None
    }

    /// Advances the simulation by one tick, given that tick's input and the
    /// world, which the engine owns (ADR 0013).
    ///
    /// This is the only place game state changes, and the only place a game
    /// reads or writes blocks. It must not depend on the time of the machine:
    /// ticks must give the same result for the same input and the same world.
    fn tick(&mut self, input: &TickInput, world: &mut World);

    /// Describes how the game looks now, for presentation.
    ///
    /// `input.alpha`, in `[0, 1)`, is how far the present lies between the
    /// previous tick (0) and the latest one (1). `input.look` is the mouse
    /// motion since the latest tick's input was taken, which the next tick
    /// will receive: show the view as the latest orientation plus that motion,
    /// through the same function the tick uses, and do not interpolate
    /// orientation (ADR 0009). It takes `&self`: presentation reads the state
    /// and never changes it.
    fn present(&self, input: &PresentInput, frame: &mut Frame);

    /// Appends the game's own state to `out`, which is empty, for the save
    /// (ADR 0032). The engine calls it between ticks, whenever it saves
    /// (`Runner::save`), and on a hosted game also as it starts, once a second
    /// of ticks and at a reload, which gives the bytes to the new module (ADR
    /// 0036). The world's blocks and the parameters are saved by the engine and
    /// have no place here.
    ///
    /// Only the game reads these bytes, so it encodes them explicitly, with a
    /// version of its own, and names blocks by name, since ids change between
    /// runs. By default it saves nothing.
    fn save(&self, out: &mut Vec<u8>) {
        let _ = out;
    }

    /// Takes back the state [`save`](Self::save) wrote, in this run or an
    /// earlier one, of this version of the game or an earlier one. Called at
    /// most once on an instance, after [`init`](Self::init) and before its
    /// first tick: when a save that holds the game's state opens
    /// (`Runner::open`), and on the new instance of each reload of a hosted
    /// game, during play and with no save involved (ADR 0036). A reload may
    /// also be of another version of the game, newer or older. By default it
    /// ignores the bytes.
    ///
    /// # Errors
    ///
    /// A [`RestoreError`] if the bytes cannot be used: a save then does not
    /// open and stays as it was, and a reload is refused
    /// (`ReloadError::Game`), the old game going on.
    fn restore(&mut self, saved: &[u8]) -> Result<(), RestoreError> {
        let _ = saved;
        Ok(())
    }
}
