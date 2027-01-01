//! The world as a game sees it: blocks read and written by position, or a
//! whole region by an order, rays cast and boxes moved through them, terrain streamed around a centre, and
//! sounds and the engine's settings asked for, in `Game::tick` only (ADR 0013,
//! 0022, 0025, 0026, 0027, 0038, 0045).
//!
//! [`World`] is what a game holds; [`Host`] is what the engine implements
//! behind it (ADR 0035).

use std::fmt;

use crate::{
    BlockId, BoxMove, Moved, PlayError, Ray, RayHit, Setting, SettingError, SoundPlay, StageId,
    WorldGenDef, WorldPos,
};

/// Why [`World::set_block`] or [`World::set_blocks`] refused a write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditError {
    /// The block is not one this game declared.
    UnknownBlock(BlockId),
    /// The chunk of this position is not loaded ([`World::is_loaded`]).
    NotLoaded(WorldPos),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownBlock(id) => {
                write!(f, "block id {} is not one the game declared", id.index())
            }
            Self::NotLoaded(pos) => write!(
                f,
                "the block at ({}, {}, {}) is not loaded",
                pos.x, pos.y, pos.z
            ),
        }
    }
}

impl std::error::Error for EditError {}

/// The largest [`Shape::Ball`] radius. A side of a [`Shape::Box`] is at most as
/// long as such a ball is across, 257 blocks, so that no order writes more than
/// 9 chunks a side (ADR 0045). A larger region is several orders.
pub const MAX_FILL_RADIUS: u32 = 128;

/// A region of blocks, for [`World::fill`].
///
/// Positions past the edge of `i64` do not exist: a ball near it is cut there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// The blocks between two opposite corners, both in it, whichever corner
    /// comes first on each axis. At most 257 blocks a side.
    Box {
        /// One corner.
        from: WorldPos,
        /// The corner opposite to it.
        to: WorldPos,
    },
    /// The blocks at `(dx, dy, dz)` from the centre with
    /// `dx² + dy² + dz² <= r² + r`: `r²` alone would leave single blocks at the
    /// poles. Radius 0 is one block.
    Ball {
        /// The middle block.
        center: WorldPos,
        /// The radius `r`, in blocks: at most [`MAX_FILL_RADIUS`].
        radius: u32,
    },
}

/// Over which blocks a [`Fill`] writes. Air is a block like any other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Over {
    /// Every block.
    Any,
    /// Only the blocks listed; none, if the list is empty.
    Only(Vec<BlockId>),
    /// All blocks but those listed.
    Except(Vec<BlockId>),
}

/// An order to write one block over a region: what [`World::fill`] takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    /// The region.
    pub shape: Shape,
    /// The block to write.
    pub block: BlockId,
    /// Over which blocks.
    pub over: Over,
}

/// Why [`World::fill`] refused an order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillError {
    /// The block to write, or one of those of [`Over`], is not one this game
    /// declared.
    UnknownBlock(BlockId),
    /// The shape is above the limit of [`MAX_FILL_RADIUS`].
    TooLarge,
}

impl fmt::Display for FillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownBlock(id) => {
                write!(f, "block id {} is not one the game declared", id.index())
            }
            Self::TooLarge => write!(
                f,
                "the shape is above a radius of {MAX_FILL_RADIUS} blocks, or {} a side",
                2 * MAX_FILL_RADIUS + 1
            ),
        }
    }
}

impl std::error::Error for FillError {}

/// The largest [`StreamArea::radius`], the largest measured (ADR 0025): about
/// 24 000 chunks within one more.
pub const MAX_STREAM_RADIUS: u32 = 16;

/// Where to stream the world, for [`World::stream`]: the chunks around a
/// centre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamArea {
    /// The block whose chunk is the middle of the area.
    pub center: WorldPos,
    /// How far, in chunks and in a straight line in all three axes, every chunk
    /// has its neighbours: the engine loads the chunks within `radius + 1` of
    /// the centre's and unloads those beyond `radius + 2`, within some ticks. At
    /// most 16.
    pub radius: u32,
}

/// Why [`World::stream`] refused a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamError {
    /// A block of the definition is not one this game declared.
    UnknownBlock(BlockId),
    /// The area's radius is above 16 chunks.
    RadiusTooLarge,
    /// The land is [`Land::Biomes`](crate::Land::Biomes) and the game declared
    /// no biome.
    NoBiomes,
    /// This one of the definition's stages is not one the game declared, is
    /// listed twice, or has another number of values than its declaration or
    /// one that is not finite.
    Stage(StageId),
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownBlock(id) => {
                write!(f, "block id {} is not one the game declared", id.index())
            }
            Self::RadiusTooLarge => write!(f, "the radius is above {MAX_STREAM_RADIUS} chunks"),
            Self::NoBiomes => write!(f, "the game declared no biome"),
            Self::Stage(id) => write!(
                f,
                "stage {} is not declared, is listed twice or has wrong values",
                id.index()
            ),
        }
    }
}

impl std::error::Error for StreamError {}

/// The operations of the API that act on the world, which the engine
/// implements and [`World`] calls (ADR 0035). What each one does and refuses is
/// documented on the method of [`World`] of the same name.
pub trait Host {
    /// [`World::block`].
    fn block(&self, pos: WorldPos) -> BlockId;

    /// [`World::set_blocks`].
    ///
    /// # Errors
    ///
    /// Those of [`World::set_blocks`].
    fn set_blocks(&mut self, edits: &[(WorldPos, BlockId)]) -> Result<(), EditError>;

    /// [`World::fill`].
    ///
    /// # Errors
    ///
    /// Those of [`World::fill`].
    fn fill(&mut self, fill: &Fill) -> Result<(), FillError>;

    /// [`World::is_loaded`].
    fn is_loaded(&self, pos: WorldPos) -> bool;

    /// [`World::raycast`].
    fn raycast(&self, ray: &Ray) -> Option<RayHit>;

    /// [`World::move_box`].
    fn move_box(&mut self, request: &BoxMove) -> Moved;

    /// [`World::stream`].
    ///
    /// # Errors
    ///
    /// Those of [`World::stream`].
    fn stream(&mut self, def: &WorldGenDef, area: &StreamArea) -> Result<(), StreamError>;

    /// [`World::play_sound`].
    ///
    /// # Errors
    ///
    /// Those of [`World::play_sound`].
    fn play_sound(&mut self, play: &SoundPlay) -> Result<(), PlayError>;

    /// [`World::setting`].
    fn setting(&self, setting: Setting) -> f32;

    /// [`World::set_settings`].
    ///
    /// # Errors
    ///
    /// Those of [`World::set_settings`].
    fn set_settings(&mut self, values: &[(Setting, f32)]) -> Result<(), SettingError>;
}

/// The blocks of the game's world, which the engine owns.
///
/// A game gets it as `&mut World` in `Game::tick` and nowhere else:
/// `Game::present` draws from the game's own state, and the engine draws the
/// world itself. It is a thin type over [`Host`], offering only what the Game
/// API allows (ADR 0003): blocks named by [`WorldPos`] and [`BlockId`], plain
/// values, writes one at a time or in batches, which is one call per batch
/// across the module boundary, or a whole region by an order
/// ([`fill`](Self::fill)), and [`stream`](Self::stream), which has the
/// engine make the terrain around a centre.
///
/// Reading a position no write has reached gives [`BlockId::AIR`]; the world
/// has no edge (every `i64` coordinate is valid). A world that streams holds
/// only the chunks near its centre: ask [`is_loaded`](Self::is_loaded) before
/// trusting air.
pub struct World<'a> {
    host: &'a mut dyn Host,
}

impl fmt::Debug for World<'_> {
    // The host is the engine's, and has nothing a game may look into.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("World").finish_non_exhaustive()
    }
}

impl<'a> World<'a> {
    /// The world `host` implements: what the engine passes to a tick.
    pub fn new(host: &'a mut dyn Host) -> Self {
        Self { host }
    }

    /// Asks the engine to keep the terrain of `def` loaded around the centre
    /// of `area` (ADR 0025). A game calls it every tick, with the centre it
    /// wants.
    ///
    /// The call only records the request. The engine then loads the chunks
    /// within `radius + 1` of the centre's, in a straight line in all three
    /// axes, nearest first, at the start of each tick as jobs finish them (64 a
    /// tick of those that are not of a single block, any number of the others),
    /// and unloads those beyond `radius + 2`, some each tick (at least 64, an
    /// eighth of those that wait if more; ADR 0044): until then one is loaded as
    /// any other, and stays if the centre comes back. The engine clamps the
    /// settings that are out of range.
    ///
    /// The chunks the game wrote to are kept when they unload and put back when
    /// they return, and each terrain (seed, settings after clamping, and the
    /// stages listed) has its own (ADR 0031, 0057). A different definition regenerates everything: the
    /// old terrain stays until its replacement arrives, a write to it meanwhile
    /// is kept with it, and the new one shows its own edits, none if it was
    /// never written. Asking for the first one again brings its edits back. The
    /// first call removes everything written before it.
    ///
    /// # Errors
    ///
    /// [`StreamError::UnknownBlock`] if a block of `def` is not one this game
    /// declared (those of a sea too, whatever its share; air is accepted
    /// there), [`StreamError::NoBiomes`] if `def` asks for biomes and the
    /// game declared none, [`StreamError::Stage`] with the first of its stages
    /// that cannot run, and [`StreamError::RadiusTooLarge`] if the radius of
    /// `area` is above 16. The previous request stays in force.
    pub fn stream(&mut self, def: &WorldGenDef, area: &StreamArea) -> Result<(), StreamError> {
        self.host.stream(def, area)
    }

    /// Whether the chunk of `pos` is loaded, so that what it reads is
    /// what is there and it can be written. Everywhere is, in a world that
    /// never called [`stream`](Self::stream).
    pub fn is_loaded(&self, pos: WorldPos) -> bool {
        self.host.is_loaded(pos)
    }

    /// The block at `pos`: [`BlockId::AIR`] where nothing was ever written.
    pub fn block(&self, pos: WorldPos) -> BlockId {
        self.host.block(pos)
    }

    /// The first block that is not air along `ray`, or `None`: what a player
    /// looks at, for breaking it or placing against it (ADR 0022). A game
    /// casts it in `Game::tick`.
    ///
    /// The ray ends, with no hit, at the first chunk it enters that is
    /// not loaded ([`is_loaded`](Self::is_loaded)), since what is behind is
    /// unknown; so both blocks of a hit can be written. A block met at exactly
    /// [`Ray::reach`] counts, and a reach above 1024 blocks is cut to it.
    ///
    /// There is no hit, too, for a direction that is zero or not finite, an
    /// origin that is not finite or outside the `i64` blocks, or a reach that
    /// is NaN or negative.
    pub fn raycast(&self, ray: &Ray) -> Option<RayHit> {
        self.host.raycast(ray)
    }

    /// Moves an upright box as far as the blocks let it: what a game moves
    /// its players and other bodies with, in
    /// `Game::tick` (ADR 0026). It goes along y, then x,
    /// then z, so that it slides along walls. Gravity, speeds and the body's
    /// state are the game's.
    ///
    /// Every block that is not air stops the box, and so does every chunk
    /// that is not loaded ([`is_loaded`](Self::is_loaded)); the latter is not
    /// ground. A box that does not start free does not move, and
    /// [`Moved::start`] says why: it overlaps a block, or a chunk that is not
    /// loaded, or the request is not finite or out of the limits of
    /// [`BoxMove`].
    ///
    /// No block changes. It takes `&mut self` because the world remembers the
    /// move until the next tick, for the engine's debug view of collision
    /// boxes.
    pub fn move_box(&mut self, request: &BoxMove) -> Moved {
        self.host.move_box(request)
    }

    /// Asks for a sound to be played once, at a place in the world (ADR
    /// 0027). How it is heard there is the engine's work; nothing comes back.
    ///
    /// The call only records the request, which whoever runs the loop takes
    /// (`Runner::take_sounds`). The volume and
    /// the pitch are clamped ([`SoundPlay`]). At most 256 requests wait; a
    /// further one is dropped, and that is no error.
    ///
    /// # Errors
    ///
    /// [`PlayError::UnknownSound`] if the sound is past the ones this game
    /// declared, and [`PlayError::NotFinite`] if the position, the volume or
    /// the pitch is NaN or infinite; nothing is recorded.
    pub fn play_sound(&mut self, play: &SoundPlay) -> Result<(), PlayError> {
        self.host.play_sound(play)
    }

    /// The value of `setting` that was asked for so far in this tick, or else
    /// its [default](Setting::default_value): a later game in the same tick can
    /// so build on an earlier one's (ADR 0038). What the player chose is never
    /// shown.
    pub fn setting(&self, setting: Setting) -> f32 {
        self.host.setting(setting)
    }

    /// Asks the engine for `value` for one setting, **for this tick alone**
    /// (ADR 0038): before the next tick every setting goes back to its default,
    /// so a game asks for what it wants on every tick, and a value asked once is
    /// heard for one tick. What the last tick left stays in force until the next
    /// one. A value outside [`Setting::range`] is clamped to it. It is a
    /// request, which [`setting`](Self::setting) reads back: a value the player
    /// set on the debug panel wins over it until the player lets go.
    ///
    /// # Errors
    ///
    /// [`SettingError::NotFinite`] if `value` is NaN or infinite; nothing is
    /// set.
    pub fn set_setting(&mut self, setting: Setting, value: f32) -> Result<(), SettingError> {
        self.set_settings(&[(setting, value)])
    }

    /// Asks for many settings in one call, as
    /// [`set_setting`](Self::set_setting) does for one, in order, so a later
    /// entry for a setting wins.
    ///
    /// # Errors
    ///
    /// [`SettingError::NotFinite`] with the setting of the first entry of the
    /// slice whose value is not finite; the batch is checked whole first, so
    /// nothing is set.
    pub fn set_settings(&mut self, values: &[(Setting, f32)]) -> Result<(), SettingError> {
        self.host.set_settings(values)
    }

    /// Writes one block.
    ///
    /// # Errors
    ///
    /// [`EditError::UnknownBlock`] if `id` is not a block this game declared,
    /// and [`EditError::NotLoaded`] if the chunk of `pos` is not loaded;
    /// nothing is written.
    pub fn set_block(&mut self, pos: WorldPos, id: BlockId) -> Result<(), EditError> {
        self.set_blocks(&[(pos, id)])
    }

    /// Writes many blocks in order, so a later entry for a position wins. One
    /// batch is cheaper than as many [`set_block`](Self::set_block) calls, and
    /// the engine sees it as one change.
    ///
    /// # Errors
    ///
    /// Those of [`set_block`](Self::set_block), for the first entry of the
    /// slice that has one; the batch is checked whole first, so nothing is
    /// written.
    pub fn set_blocks(&mut self, edits: &[(WorldPos, BlockId)]) -> Result<(), EditError> {
        self.host.set_blocks(edits)
    }

    /// Writes `fill.block` into the blocks of `fill.shape` that `fill.over`
    /// takes, in the tick, so that later reads see it (ADR 0045). The calls of
    /// a tick apply in their order: a crater with a burnt rim is a ball of the
    /// rim's block, then a smaller one of air. An order is small whatever its
    /// size, and the engine sees each one as one change.
    ///
    /// An order does what it would do if all it reaches were loaded. A chunk
    /// that is loaded ([`is_loaded`](Self::is_loaded)) changes at once. One
    /// that is not is *owed* the order, in the terrain the latest
    /// [`stream`](Self::stream) asked for: the engine makes it, applies what it
    /// is owed, oldest first, and only then loads it or, if it is out of reach,
    /// keeps it with the edits of that terrain. Until then it reads as not
    /// loaded. A save holds the owed chunks that are done; the engine completes
    /// the rest before the save it makes when the game goes out of sight or
    /// closes (ADR 0045).
    ///
    /// The first [`stream`](Self::stream) removes what was ordered before it,
    /// owed or not, as it does all else.
    ///
    /// Air is a block like any other, to write and in [`Over`]. There is no
    /// limit on how many orders a tick gives.
    ///
    /// # Errors
    ///
    /// [`FillError::UnknownBlock`] if the block to write or one listed in
    /// `fill.over` is not a block this game declared, and
    /// [`FillError::TooLarge`] for a ball of a radius above
    /// [`MAX_FILL_RADIUS`] or a box of more than 257 blocks a side; nothing is
    /// written.
    pub fn fill(&mut self, fill: &Fill) -> Result<(), FillError> {
        self.host.fill(fill)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    /// A host that records what it is asked, and refuses every write.
    #[derive(Default)]
    struct Recording {
        writes: Vec<Vec<(WorldPos, BlockId)>>,
        orders: Vec<Fill>,
        settings: Vec<Vec<(Setting, f32)>>,
    }

    impl Host for Recording {
        fn block(&self, pos: WorldPos) -> BlockId {
            BlockId::new(u16::try_from(pos.x).unwrap_or(0))
        }

        fn set_blocks(&mut self, edits: &[(WorldPos, BlockId)]) -> Result<(), EditError> {
            self.writes.push(edits.to_vec());
            Err(EditError::NotLoaded(edits[0].0))
        }

        fn fill(&mut self, fill: &Fill) -> Result<(), FillError> {
            self.orders.push(fill.clone());
            Err(FillError::TooLarge)
        }

        fn is_loaded(&self, pos: WorldPos) -> bool {
            pos.x > 0
        }

        fn raycast(&self, _: &Ray) -> Option<RayHit> {
            None
        }

        fn move_box(&mut self, request: &BoxMove) -> Moved {
            Moved {
                position: request.position + request.motion,
                stopped_x: false,
                stopped_y: false,
                stopped_z: false,
                on_ground: true,
                start: crate::MoveStart::Free,
            }
        }

        fn stream(&mut self, _: &WorldGenDef, _: &StreamArea) -> Result<(), StreamError> {
            Err(StreamError::RadiusTooLarge)
        }

        fn play_sound(&mut self, _: &SoundPlay) -> Result<(), PlayError> {
            Err(PlayError::NotFinite)
        }

        fn setting(&self, setting: Setting) -> f32 {
            setting.default_value()
        }

        fn set_settings(&mut self, values: &[(Setting, f32)]) -> Result<(), SettingError> {
            self.settings.push(values.to_vec());
            Ok(())
        }
    }

    #[test]
    fn the_world_passes_calls_and_answers_through_its_host() {
        let mut host = Recording::default();
        let mut world = World::new(&mut host);
        let at = WorldPos::new(3, 0, 0);
        assert_eq!(world.block(at), BlockId::new(3));
        assert!(world.is_loaded(at));
        let moved = world.move_box(&BoxMove {
            position: Vec3::ZERO,
            size: Vec3::ONE,
            motion: Vec3::X,
        });
        assert_eq!(moved.position, Vec3::X);
        // One block is a batch of one.
        assert_eq!(
            world.set_block(at, BlockId::AIR),
            Err(EditError::NotLoaded(at))
        );
        assert_eq!(host.writes, [vec![(at, BlockId::AIR)]]);

        let mut world = World::new(&mut host);
        let order = Fill {
            shape: Shape::Ball {
                center: at,
                radius: 2,
            },
            block: BlockId::AIR,
            over: Over::Any,
        };
        assert_eq!(world.fill(&order), Err(FillError::TooLarge));
        assert_eq!(host.orders, [order]);

        // One setting is a batch of one, too.
        let mut world = World::new(&mut host);
        let level = Setting::EchoLevel;
        assert_eq!(world.setting(level).to_bits(), 1.0_f32.to_bits());
        assert_eq!(world.set_setting(level, 0.5), Ok(()));
        assert_eq!(host.settings, [vec![(level, 0.5)]]);
    }

    #[test]
    fn the_errors_say_what_is_wrong() {
        let id = BlockId::new(9);
        assert_eq!(
            EditError::UnknownBlock(id).to_string(),
            "block id 9 is not one the game declared"
        );
        assert_eq!(
            EditError::NotLoaded(WorldPos::new(1, -2, 3)).to_string(),
            "the block at (1, -2, 3) is not loaded"
        );
        assert!(StreamError::UnknownBlock(id).to_string().contains('9'));
        assert!(StreamError::RadiusTooLarge.to_string().contains("16"));
        assert!(FillError::UnknownBlock(id).to_string().contains('9'));
        assert_eq!(
            FillError::TooLarge.to_string(),
            "the shape is above a radius of 128 blocks, or 257 a side"
        );
        assert_eq!(
            SettingError::NotFinite(Setting::GameVolume).to_string(),
            "the value for game_volume is not finite"
        );
    }
}
