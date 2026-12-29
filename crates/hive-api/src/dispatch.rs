//! The engine's answer to a module's imports (ADR 0033): a request's bytes are
//! decoded, the operation of [`Host`] runs and its result is encoded.

use crate::wire::{Wire, WireError};
use crate::{BoxMove, Fill, Host, Ray, Setting, SoundPlay, StreamArea, WorldGenDef, WorldPos};

/// The operations of [`Host`], one per import of a module.
///
/// The numbers are Rust's only: across the boundary an operation is the import
/// of its [`name`](Self::name), so a new one changes nothing for the modules
/// that do not ask for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// [`Host::block`].
    Block,
    /// [`Host::set_blocks`].
    SetBlocks,
    /// [`Host::is_loaded`].
    IsLoaded,
    /// [`Host::raycast`].
    Raycast,
    /// [`Host::move_box`].
    MoveBox,
    /// [`Host::stream`].
    Stream,
    /// [`Host::play_sound`].
    PlaySound,
    /// [`Host::setting`].
    Setting,
    /// [`Host::set_settings`].
    SetSettings,
    /// [`Host::fill`].
    Fill,
}

impl Op {
    /// Every operation, each at the position of its number.
    pub const ALL: [Self; 10] = [
        Self::Block,
        Self::SetBlocks,
        Self::IsLoaded,
        Self::Raycast,
        Self::MoveBox,
        Self::Stream,
        Self::PlaySound,
        Self::Setting,
        Self::SetSettings,
        Self::Fill,
    ];

    /// The name of the import, in the module `hive`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::SetBlocks => "set_blocks",
            Self::IsLoaded => "is_loaded",
            Self::Raycast => "raycast",
            Self::MoveBox => "move_box",
            Self::Stream => "stream",
            Self::PlaySound => "play_sound",
            Self::Setting => "setting",
            Self::SetSettings => "set_settings",
            Self::Fill => "fill",
        }
    }

    /// The most bytes [`dispatch`] replies with: a module that gives less room
    /// is at fault before the operation runs, so nothing is cut short or done
    /// twice (ADR 0033).
    pub const fn max_reply(self) -> usize {
        match self {
            // A `bool`.
            Self::IsLoaded => 1,
            // A block id.
            Self::Block => 2,
            // A result whose error is a tag and a setting.
            Self::SetSettings => 3,
            // An `f32`, or a result whose error is a tag and a block or sound
            // id.
            Self::Setting | Self::Stream | Self::PlaySound | Self::Fill => 4,
            // A position, four flags and how the box started.
            Self::MoveBox => 17,
            // A result whose error is a tag and a position.
            Self::SetBlocks => 26,
            // An option of a hit: two positions, the second optional, and a
            // distance.
            Self::Raycast => 54,
        }
    }
}

/// The one import that is no [`Op`]: a module's panic hook sends the panic's
/// message and place through it, as UTF-8 bytes with no count, before the trap
/// that ends the call (ADR 0033). It has no reply.
pub const PANIC_IMPORT: &str = "panic";

/// Runs `op` on `host` with the arguments in `request`, and writes the result
/// into `reply`, in place of what it held.
///
/// What `host` refuses, such as an unknown block, is a result like any other.
///
/// # Errors
///
/// A [`WireError`] if `request` is not the arguments of `op`; `host` is then not
/// called and `reply` is empty.
pub fn dispatch(
    op: Op,
    request: &[u8],
    host: &mut dyn Host,
    reply: &mut Vec<u8>,
) -> Result<(), WireError> {
    reply.clear();
    match op {
        Op::Block => host.block(WorldPos::decode(request)?).encode(reply),
        Op::SetBlocks => host.set_blocks(&Vec::decode(request)?).encode(reply),
        Op::IsLoaded => host.is_loaded(WorldPos::decode(request)?).encode(reply),
        Op::Raycast => host.raycast(&Ray::decode(request)?).encode(reply),
        Op::MoveBox => host.move_box(&BoxMove::decode(request)?).encode(reply),
        Op::Stream => {
            let (def, area) = <(WorldGenDef, StreamArea)>::decode(request)?;
            host.stream(&def, &area).encode(reply);
        }
        Op::PlaySound => host.play_sound(&SoundPlay::decode(request)?).encode(reply),
        Op::Setting => host.setting(Setting::decode(request)?).encode(reply),
        Op::SetSettings => host.set_settings(&Vec::decode(request)?).encode(reply),
        Op::Fill => host.fill(&Fill::decode(request)?).encode(reply),
    }
    Ok(())
}
