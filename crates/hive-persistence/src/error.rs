//! Why a save could not be used.

use std::fmt;

/// Why a save does not open. Nothing of it is used, and nothing is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveError {
    /// A file is not a save file, or does not hold together: a checksum, a cut,
    /// a record that should not be there, a value out of range.
    Damaged {
        /// The file's name, as it was given.
        file: String,
        /// What is wrong, for a person to read.
        reason: String,
    },
    /// A file was written by a newer version of the engine.
    TooNew {
        /// The file's name, as it was given.
        file: String,
        /// The format version it says it has.
        version: u16,
    },
    /// The save names blocks that the game does not declare and there is no
    /// room left in the registry to add them. [`Save::open`](crate::Save::open)
    /// never returns it: the code that adds the blocks does.
    TooManyBlocks,
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Damaged { file, reason } => {
                write!(f, "save file {file:?} is damaged: {reason}")
            }
            Self::TooNew { file, version } => write!(
                f,
                "save file {file:?} has format version {version}, newer than this engine reads"
            ),
            Self::TooManyBlocks => {
                write!(f, "the save names more blocks than the registry can hold")
            }
        }
    }
}

impl std::error::Error for SaveError {}
