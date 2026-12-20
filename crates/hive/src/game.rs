//! The trait a game implements.

use crate::{Frame, PresentInput, Setup, SetupError, TickInput};

/// A game: its state, how it advances, and how it looks.
///
/// The three entry points are fixed and take plain data (ADR 0003), so that
/// from M12 a game can live in a hot-reloadable WebAssembly module and the
/// engine calls it the same way. Until then the game keeps all its state in
/// `self`, including the values of the previous tick it needs to interpolate.
pub trait Game: 'static {
    /// Called once, before the first tick: declares the game's actions
    /// ([`Setup::action`]) and parameters ([`Setup::param`]) and keeps the
    /// [`ActionId`](crate::ActionId)s and [`ParamId`](crate::ParamId)s.
    ///
    /// # Errors
    ///
    /// Returns the first [`SetupError`] of a declaration, which stops the game
    /// from starting.
    fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError>;

    /// Advances the simulation by one tick, given that tick's input.
    ///
    /// This is the only place game state changes. It must not depend on the
    /// time of the machine: ticks must give the same result for the same input.
    fn tick(&mut self, input: &TickInput);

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
}
