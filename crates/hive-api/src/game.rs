//! What a game says to the engine about itself, beyond what it declares: when
//! it cannot restore its saved state.

use std::fmt;

/// Why a game could not take back the state it saved
/// (`Game::restore`), in its own words. The save then does not open and
/// stays as it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreError(pub String);

impl fmt::Display for RestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RestoreError {}
