//! The engine's answer to a module's imports (ADR 0033): a request's bytes are
//! decoded, the operation of [`Host`] runs and its result is encoded. The same
//! for [`StageHost`], [`MapHost`] and [`ShapeHost`], while a stage of generation
//! is at work (ADRs 0056, 0059 and 0060).

use std::fmt;

use crate::stage::{CHUNK_BYTES, Grounds, MAX_GRID, MAX_PART};
use crate::wire::{Wire, WireError};
use crate::{
    BoxMove, ChunkGround, Fill, Grid, Host, MapHost, Ray, Setting, ShapeHost, SoundPlay, StageHost,
    StreamArea, WorldGenDef, WorldPos,
};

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
            // An `f32`, or a result whose error is a tag and, at most, a block
            // or sound id.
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

/// The operations of [`StageHost`], [`MapHost`] and [`ShapeHost`], one per import
/// of a module beside those of [`Op`].
///
/// The engine answers each only during the exports whose [`StageWork`] has it,
/// and those of [`Op`] in none of these: a stage has no world (ADR 0056).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageOp {
    /// [`StageHost::blocks`].
    Blocks,
    /// [`StageHost::ground`].
    Ground,
    /// [`StageHost::chunk_ground`].
    ChunkGround,
    /// [`StageHost::map`] and [`ShapeHost::map`].
    Map,
    /// [`MapHost::grounds`].
    Land,
    /// [`ShapeHost::given`].
    Given,
}

impl StageOp {
    /// Every operation, each at the position of its number.
    pub const ALL: [Self; 6] = [
        Self::Blocks,
        Self::Ground,
        Self::ChunkGround,
        Self::Map,
        Self::Land,
        Self::Given,
    ];

    /// The name of the import, in the module `hive`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Blocks => "stage_blocks",
            Self::Ground => "stage_ground",
            Self::ChunkGround => "stage_chunk_ground",
            Self::Map => "stage_map",
            Self::Land => "stage_land",
            Self::Given => "stage_given",
        }
    }

    /// The most bytes [`dispatch_stage`] replies with, as [`Op::max_reply`].
    pub const fn max_reply(self) -> usize {
        match self {
            Self::Blocks => CHUNK_BYTES,
            // An option of a ground: its height, biome, water and surface.
            Self::Ground => 1 + 8 + 3 + 9 + 2,
            Self::ChunkGround => 1 + ChunkGround::BYTES,
            // An option of a piece: the region's length and its bytes.
            Self::Map => 1 + 4 + MAX_PART,
            Self::Land => 1 + Grounds::MAX_BYTES,
            Self::Given => ChunkGround::BYTES,
        }
    }
}

/// What a stage is at work on, whose host answers its imports.
#[derive(Clone, Copy)]
pub enum StageWork<'a> {
    /// It writes a chunk, in `hive_stage`.
    Chunk(&'a dyn StageHost),
    /// It plans a region of its map, in `hive_map`.
    Region(&'a dyn MapHost),
    /// It shapes the ground of a chunk column, in `hive_shape`.
    Column(&'a dyn ShapeHost),
}

impl fmt::Debug for StageWork<'_> {
    // A host has nothing to show.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Chunk(_) => "Chunk",
            Self::Region(_) => "Region",
            Self::Column(_) => "Column",
        })
    }
}

/// Why [`dispatch_stage`] refuses an import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageOpError {
    /// The request is not the arguments of the operation.
    Request(WireError),
    /// What the operation asks about is not at hand: no stage is at work, or one
    /// is on something else.
    Away(StageOp),
}

impl From<WireError> for StageOpError {
    fn from(error: WireError) -> Self {
        Self::Request(error)
    }
}

impl fmt::Display for StageOpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Request(error) => error.fmt(f),
            Self::Away(op) => f.write_str(match op {
                StageOp::Blocks | StageOp::Ground | StageOp::ChunkGround => {
                    "a chunk can only be reached while a stage runs"
                }
                StageOp::Map => "a map can only be read while a stage runs or shapes the ground",
                StageOp::Land => "the land can only be reached while a stage plans its map",
                StageOp::Given => "the ground given can only be reached while a stage shapes it",
            }),
        }
    }
}

impl std::error::Error for StageOpError {}

/// The one import that is no [`Op`] and no [`StageOp`]: a module's panic hook sends the panic's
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

/// [`dispatch`] for the operations of a stage: runs `op` on the host of `work`
/// with the arguments in `request`, and writes the result into `reply`, in place
/// of what it held.
///
/// # Errors
///
/// A [`StageOpError`] if `request` is not the arguments of `op`, such as a
/// [`Grid`] of more than 4096 columns, or if `work` has no such operation; no
/// host is then called and `reply` is empty.
pub fn dispatch_stage(
    op: StageOp,
    request: &[u8],
    work: StageWork<'_>,
    reply: &mut Vec<u8>,
) -> Result<(), StageOpError> {
    reply.clear();
    match (op, work) {
        (StageOp::Blocks, StageWork::Chunk(host)) => {
            <()>::decode(request)?;
            host.blocks(reply);
        }
        (StageOp::Ground, StageWork::Chunk(host)) => {
            let (x, z) = <(i64, i64)>::decode(request)?;
            host.ground(x, z).encode(reply);
        }
        (StageOp::ChunkGround, StageWork::Chunk(host)) => {
            let (cx, cz) = <(i64, i64)>::decode(request)?;
            host.chunk_ground(cx, cz).encode(reply);
        }
        (StageOp::Map, StageWork::Chunk(host)) => {
            let ((dx, dz), from) = <((i32, i32), u32)>::decode(request)?;
            host.map(dx, dz, from).encode(reply);
        }
        (StageOp::Map, StageWork::Column(host)) => {
            let ((dx, dz), from) = <((i32, i32), u32)>::decode(request)?;
            host.map(dx, dz, from).encode(reply);
        }
        (StageOp::Land, StageWork::Region(host)) => {
            let grid = Grid::decode(request)?;
            // Before any of it is worked out: a module could ask for 2^64.
            if grid.len() > MAX_GRID.into() {
                return Err(WireError::BadValue.into());
            }
            host.grounds(&grid).map(Grounds).encode(reply);
        }
        (StageOp::Given, StageWork::Column(host)) => {
            <()>::decode(request)?;
            host.given().encode(reply);
        }
        _ => return Err(StageOpError::Away(op)),
    }
    Ok(())
}
