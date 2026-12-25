//! The world as a game sees it: blocks read and written by position, rays
//! cast and boxes moved through them, terrain streamed around a centre and
//! sounds asked for, in [`Game::tick`](crate::Game::tick) only (ADR 0013,
//! 0022, 0025, 0026, 0027).

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use glam::Vec3;
use hive_api::{PlayError, SoundPlay};
use hive_jobs::Jobs;
use hive_persistence::{Save, SaveFile, TerrainId};
use hive_physics::{BoxMove, MoveStart, Moved, Ray, RayHit};
use hive_world::{BlockId, BlockRegistry, ChunkPos, WorldError, WorldPos};
use hive_worldgen::{GENERATOR_VERSION, WorldGenDef};

use crate::sound::SoundRequests;
use crate::streaming::{ChunkStatus, Slice, StreamArea, StreamError, Streaming};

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

/// A box [`World::move_box`] moved in the latest tick, for the debug view of
/// collision boxes (ADR 0026).
// Only the client (feature `client`) reads it outside the tests.
#[cfg_attr(not(feature = "client"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MoveRecord {
    /// The middle of the base of the box before the move.
    pub(crate) from: Vec3,
    /// The same after it; `from` for a box that did not start free.
    pub(crate) to: Vec3,
    /// The full extents of the box.
    pub(crate) size: Vec3,
}

/// The blocks of the game's world, which the engine owns.
///
/// A game gets it as `&mut World` in [`Game::tick`](crate::Game::tick) and
/// nowhere else: [`Game::present`](crate::Game::present) draws from the
/// game's own state, and the engine draws the world itself. It wraps
/// [`hive_world::World`] and offers only what the Game API allows (ADR 0003):
/// blocks named by [`WorldPos`] and [`BlockId`], plain values, and writes one
/// at a time or in batches, which is one call per batch across the future
/// module boundary (M12), and [`stream`](Self::stream), which has the engine
/// make the terrain around a centre. The world's chunks, registry and versions
/// stay behind it, for engine systems.
///
/// Reading a position no write has reached gives [`BlockId::AIR`]; the world
/// has no edge (every `i64` coordinate is valid). A world that streams holds
/// only the chunks near its centre: ask [`is_loaded`](Self::is_loaded)
/// before trusting air.
#[derive(Debug)]
pub struct World {
    inner: hive_world::World,
    /// What is streamed, if anything, and how much of it is there.
    streaming: Streaming,
    /// The edits of each terrain, encoded (ADR 0031); those of loaded chunks
    /// may not be in it yet.
    save: Save,
    /// The boxes moved in the latest tick, in the order of the calls.
    moves: Vec<MoveRecord>,
    /// The blocks that stopped them, in the same order; one that stopped
    /// several is there as many times.
    contacts: Vec<WorldPos>,
    /// The sounds asked for and not yet taken, of any number of ticks.
    sounds: SoundRequests,
}

impl World {
    /// An empty world of the blocks in `registry`, whose terrain is generated
    /// by jobs of `jobs`; the simulation builds it after `init`, when the
    /// registry is frozen (ADR 0012).
    pub(crate) fn new(registry: BlockRegistry, jobs: &Jobs) -> Self {
        let streaming = Streaming::new(jobs, Arc::new(registry.clone()));
        Self {
            inner: hive_world::World::new(registry),
            streaming,
            save: Save::new(),
            moves: Vec::new(),
            contacts: Vec::new(),
            sounds: SoundRequests::default(),
        }
    }

    /// The same world for a game that declared `declared` sounds, the only
    /// ones [`play_sound`](Self::play_sound) takes; without this, none.
    pub(crate) fn with_sounds(mut self, declared: usize) -> Self {
        self.sounds = SoundRequests::new(declared);
        self
    }

    /// Makes `save` the world's, and puts the chunks of a world that never
    /// streamed into the world. For a new world, before the first tick; the
    /// registry must hold every name of `save`'s chunks.
    pub(crate) fn open_save(&mut self, save: Save) {
        for (pos, chunk) in save.chunks(TerrainId::WRITTEN) {
            let blocks = chunk.decode(self.inner.registry());
            self.inner
                .replace_chunk(pos, &blocks)
                .expect("decoded blocks are of this registry");
        }
        self.save = save;
    }

    /// Encodes the chunks written since the last call, keeps `game` and
    /// `params` as the state, and returns the files of the save that changed.
    pub(crate) fn save_changes(
        &mut self,
        game: Vec<u8>,
        params: Vec<(String, f32)>,
    ) -> Vec<SaveFile> {
        self.streaming.keep_all(&self.inner, &mut self.save);
        self.save.set_state(game, params);
        self.save.take_changes()
    }

    /// The generator version of the saved edits of the terrain in view, when it
    /// is not this engine's: the chunks around them are then another
    /// generator's, and there may be seams (ADR 0030).
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn other_generator(&self) -> Option<u32> {
        let id = self.streaming.terrain()?;
        self.save
            .generator(id)
            .filter(|&version| version != GENERATOR_VERSION)
    }

    /// Moves the sounds asked for to the end of `out`, oldest first.
    pub(crate) fn take_sounds(&mut self, out: &mut Vec<SoundPlay>) {
        self.sounds.take(out);
    }

    /// The world `hive-world` stores, for engine systems inside this crate
    /// (presentation reads chunks through it; ADR 0013). Not part of the Game
    /// API.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn inner(&self) -> &hive_world::World {
        &self.inner
    }

    /// Takes the chunks that are ready into the world. The simulation calls
    /// it before each [`Game::tick`](crate::Game::tick).
    pub(crate) fn receive_chunks(&mut self) {
        self.streaming.receive(&mut self.inner, &mut self.save);
    }

    /// Forgets the boxes moved and what stopped them, keeping the
    /// allocations. The simulation calls it before each
    /// [`Game::tick`](crate::Game::tick).
    pub(crate) fn clear_moves(&mut self) {
        self.moves.clear();
        self.contacts.clear();
    }

    /// The boxes moved since [`clear_moves`](Self::clear_moves), that is, in
    /// the latest tick. A move that was [`MoveStart::Invalid`] is not one.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn moves(&self) -> &[MoveRecord] {
        &self.moves
    }

    /// The blocks that stopped the boxes of [`moves`](Self::moves).
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn contacts(&self) -> &[WorldPos] {
        &self.contacts
    }

    /// Unloads what is too far and submits what is wanted. The simulation
    /// calls it after each [`Game::tick`](crate::Game::tick).
    pub(crate) fn update_stream(&mut self) {
        self.streaming.update(&mut self.inner, &mut self.save);
    }

    /// Waits until nothing is left to load.
    pub(crate) fn finish_loading(&mut self) {
        self.streaming.finish(&mut self.inner, &mut self.save);
    }

    /// The chunks generated, or decoded from a saved edit, since the world was
    /// made, whether or not they changed it.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn chunks_generated(&self) -> u64 {
        self.streaming.chunks_generated()
    }

    /// The time the jobs of the chunks generated so far took.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn job_time(&self) -> Duration {
        self.streaming.job_time()
    }

    /// The chunk the stream is centred on, or `None` in a world that does not
    /// stream.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn stream_center(&self) -> Option<ChunkPos> {
        self.streaming.center()
    }

    /// Whether the chunk at `pos` is loaded, as [`is_loaded`](Self::is_loaded).
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn is_chunk_loaded(&self, pos: ChunkPos) -> bool {
        self.streaming.is_loaded(pos)
    }

    /// The world's version once streaming had stored the chunk at `pos`, as
    /// [`Streaming::arrived`]: a later version there is the game's write.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn arrived(&self, pos: ChunkPos) -> Option<u64> {
        self.streaming.arrived(pos)
    }

    /// The number the next change to the stream's chunks will take, as
    /// [`Streaming::change_count`].
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn change_count(&self) -> u64 {
        self.streaming.change_count()
    }

    /// The chunks that arrived, left or were written from change `from` on, as
    /// [`Streaming::changes_since`].
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn changes_since(&self, from: u64) -> Option<impl Iterator<Item = ChunkPos>> {
        self.streaming.changes_since(from)
    }

    /// The chunks being generated.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn generating(&self) -> usize {
        self.streaming.generating()
    }

    /// How far the map reaches, and the status of each chunk of `slice`, as
    /// [`Streaming::slice_statuses`]. `None` in a world that does not stream.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn slice_statuses(&self, slice: Slice) -> Option<(u32, Vec<ChunkStatus>)> {
        self.streaming.slice_statuses(&self.save, slice)
    }

    /// The edits saved so far, for the tests of this crate.
    #[cfg(test)]
    pub(crate) fn save(&self) -> &Save {
        &self.save
    }

    /// The streaming state, for the tests of this crate.
    #[cfg(test)]
    pub(crate) fn streaming(&self) -> &Streaming {
        &self.streaming
    }

    /// Asks the engine to keep the terrain of `def` loaded around the centre
    /// of `area` (ADR 0025). A game calls it every tick, with the centre it
    /// wants.
    ///
    /// The call only records the request. The engine then loads the chunks
    /// within `radius + 1` of the centre's, in a straight line in all three
    /// axes, nearest first, at the start of each tick as jobs finish them (64 a
    /// tick of those that are not of a single block, any number of the others),
    /// and unloads those beyond `radius + 2`. Settings out of range are clamped
    /// ([`WorldGenDef::clamped`]).
    ///
    /// The chunks the game wrote to are kept when they unload and put back when
    /// they return, and each terrain (seed and settings, after clamping) has
    /// its own (ADR 0031). A different definition regenerates everything: the
    /// old terrain stays until its replacement arrives, a write to it meanwhile
    /// is kept with it, and the new one shows its own edits, none if it was
    /// never written. Asking for the first one again brings its edits back. The
    /// first call removes everything written before it.
    ///
    /// # Errors
    ///
    /// [`StreamError::UnknownBlock`] if a block of `def` is not one this game
    /// declared, and [`StreamError::RadiusTooLarge`] if the radius of `area`
    /// is above 16. The previous request stays in force.
    pub fn stream(&mut self, def: &WorldGenDef, area: &StreamArea) -> Result<(), StreamError> {
        self.streaming
            .request(&mut self.inner, &mut self.save, def, area)
    }

    /// Whether the chunk of `pos` is loaded, so that what it reads is
    /// what is there and it can be written. Everywhere is, in a world that
    /// never called [`stream`](Self::stream).
    pub fn is_loaded(&self, pos: WorldPos) -> bool {
        self.streaming.is_loaded(pos.chunk())
    }

    /// The block at `pos`: [`BlockId::AIR`] where nothing was ever written.
    pub fn block(&self, pos: WorldPos) -> BlockId {
        self.inner.block(pos)
    }

    /// The first block that is not air along `ray`, or `None`: what a player
    /// looks at, for breaking it or placing against it (ADR 0022). A game
    /// casts it in [`Game::tick`](crate::Game::tick).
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
        let loaded = |pos: ChunkPos| self.streaming.is_loaded(pos);
        hive_physics::raycast(&self.inner, loaded, ray)
    }

    /// Moves an upright box as far as the blocks let it: what a game moves
    /// its players and other bodies with, in
    /// [`Game::tick`](crate::Game::tick) (ADR 0026). It goes along y, then x,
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
        let loaded = |pos: ChunkPos| self.streaming.is_loaded(pos);
        let moved = hive_physics::move_box(&self.inner, loaded, request, &mut self.contacts);
        // An invalid request has no box to draw.
        if moved.start != MoveStart::Invalid {
            self.moves.push(MoveRecord {
                from: request.position,
                to: moved.position,
                size: request.size,
            });
        }
        moved
    }

    /// Asks for a sound to be played once, at a place in the world (ADR
    /// 0027). How it is heard there is the engine's work; nothing comes back.
    ///
    /// The call only records the request, which whoever runs the loop takes
    /// ([`Runner::take_sounds`](crate::Runner::take_sounds)). The volume and
    /// the pitch are clamped ([`SoundPlay`]). At most 256 requests wait; a
    /// further one is dropped, and that is no error.
    ///
    /// # Errors
    ///
    /// [`PlayError::UnknownSound`] if the sound is past the ones this game
    /// declared, and [`PlayError::NotFinite`] if the position, the volume or
    /// the pitch is NaN or infinite; nothing is recorded.
    pub fn play_sound(&mut self, play: &SoundPlay) -> Result<(), PlayError> {
        self.sounds.push(play)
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
        let known = self.inner.registry().len();
        for &(pos, id) in edits {
            if id.index() >= known {
                return Err(EditError::UnknownBlock(id));
            }
            if !self.is_loaded(pos) {
                return Err(EditError::NotLoaded(pos));
            }
        }
        self.inner
            .set_blocks(edits)
            .map_err(|WorldError::UnknownBlock(id)| EditError::UnknownBlock(id))?;
        // Each chunk once, so that a batch is one change a chunk in the log.
        // Neighbours in a batch are mostly in one chunk, hence the `dedup`
        // before the sort.
        let mut written: Vec<ChunkPos> = edits.iter().map(|&(pos, _)| pos.chunk()).collect();
        written.dedup();
        written.sort_unstable();
        written.dedup();
        for pos in written {
            self.streaming.mark_edited(pos);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hive_world::{BlockProperties, RegistryBuilder};
    use hive_worldgen::TerrainDef;

    fn world() -> (World, BlockId) {
        let mut builder = RegistryBuilder::new();
        let stone = builder
            .register(
                "test:stone",
                BlockProperties {
                    color: [0.5; 3],
                    opaque: true,
                    textures: None,
                },
            )
            .unwrap();
        (World::new(builder.build(), &Jobs::inline()), stone)
    }

    #[test]
    fn writes_are_read_back_and_the_rest_is_air() {
        let (mut world, stone) = world();
        let at = WorldPos::new(-1, 40, 7);
        assert_eq!(world.block(at), BlockId::AIR);
        world.set_block(at, stone).unwrap();
        assert_eq!(world.block(at), stone);
        assert_eq!(world.block(WorldPos::new(0, 40, 7)), BlockId::AIR);
        // The wrapped world holds the same block, for the engine's systems.
        assert_eq!(world.inner().block(at), stone);
    }

    /// Flat ground up to height 16, all of one block.
    fn flat(stone: BlockId) -> WorldGenDef {
        WorldGenDef {
            seed: 1,
            terrain: TerrainDef {
                base_height: 16.0,
                amplitude: 0.0,
                wavelength: 64.0,
                octaves: 1,
                roughness: 0.5,
                soil_depth: 3,
                surface: stone,
                soil: stone,
                rock: stone,
            },
        }
    }

    /// A box the size of a player's.
    fn body(position: Vec3, motion: Vec3) -> BoxMove {
        BoxMove {
            position,
            size: Vec3::new(0.6, 1.8, 0.6),
            motion,
        }
    }

    #[test]
    fn a_box_stops_at_a_chunk_that_is_not_loaded() {
        let (mut world, stone) = world();
        // As in the ray test below: along x from the centre, x below 64 is
        // loaded.
        let area = StreamArea {
            center: WorldPos::new(0, 0, 0),
            radius: 0,
        };
        world.stream(&flat(stone), &area).unwrap();
        world.finish_loading();

        // Above the ground, towards the chunk that is not there.
        let moved = world.move_box(&body(Vec3::new(62.0, 20.0, 0.5), Vec3::X * 5.0));
        assert_eq!(moved.start, MoveStart::Free);
        assert!(moved.stopped_x);
        assert!(!moved.on_ground);
        // Its far side is on the boundary, to the spacing of `f32` there.
        assert!((moved.position.x + 0.3 - 64.0).abs() < 1e-5);
        assert!(moved.position.x + 0.3 <= 64.0);
        // No block stopped it.
        assert_eq!(world.contacts(), []);

        let at = Vec3::new(70.0, 20.0, 0.5);
        let held = world.move_box(&body(at, Vec3::X));
        assert_eq!(held.start, MoveStart::NotLoaded);
        assert_eq!(held.position, at);
    }

    #[test]
    fn valid_moves_are_remembered_with_what_stopped_them() {
        let (mut world, stone) = world();
        let floor = WorldPos::new(0, 0, 0);
        world.set_block(floor, stone).unwrap();

        let fall = body(Vec3::new(0.5, 3.0, 0.5), Vec3::Y * -5.0);
        let landed = world.move_box(&fall);
        assert_eq!(landed.position, Vec3::new(0.5, 1.0, 0.5));
        // A box in a block does not move, and is still one to show.
        let inside = body(Vec3::new(0.5, 0.5, 0.5), Vec3::X);
        assert_eq!(world.move_box(&inside).start, MoveStart::InsideBlock);
        let invalid = body(Vec3::NAN, Vec3::X);
        assert_eq!(world.move_box(&invalid).start, MoveStart::Invalid);

        let record = |request: &BoxMove, to| MoveRecord {
            from: request.position,
            to,
            size: request.size,
        };
        assert_eq!(
            world.moves(),
            [
                record(&fall, landed.position),
                record(&inside, inside.position)
            ]
        );
        assert_eq!(world.contacts(), [floor]);

        world.clear_moves();
        assert_eq!(world.moves(), []);
        assert_eq!(world.contacts(), []);
    }

    #[test]
    fn a_ray_stops_at_a_chunk_that_is_not_loaded() {
        let (mut world, stone) = world();
        let def = flat(stone);
        // Radius 0 loads the chunks within 1 of the centre's: along x from the
        // centre, x below 64.
        let area = StreamArea {
            center: WorldPos::new(0, 0, 0),
            radius: 0,
        };
        world.stream(&def, &area).unwrap();
        world.finish_loading();
        assert!(!world.is_loaded(WorldPos::new(64, 20, 0)));
        // Above the centre's chunk too: one chunk up, none to the side.
        assert!(world.is_loaded(WorldPos::new(0, 40, 0)));
        assert!(!world.is_loaded(WorldPos::new(32, 40, 0)));

        // Solid ground past the boundary, which only the engine can write. The
        // ray runs above the terrain, so it meets nothing else.
        let behind = WorldPos::new(70, 20, 0);
        world.inner.set_blocks(&[(behind, stone)]).unwrap();
        let ray = Ray {
            origin: Vec3::new(0.5, 20.5, 0.5),
            direction: Vec3::X,
            reach: 100.0,
        };
        assert_eq!(world.raycast(&ray), None);

        // The last loaded block before it is still met.
        let last = WorldPos::new(63, 20, 0);
        world.set_block(last, stone).unwrap();
        assert_eq!(world.raycast(&ray).map(|hit| hit.block), Some(last));
    }

    #[test]
    fn a_batch_applies_in_order_and_an_unknown_id_writes_nothing() {
        let (mut world, stone) = world();
        let at = WorldPos::new(3, 3, 3);
        world
            .set_blocks(&[
                (at, stone),
                (at, BlockId::AIR),
                (WorldPos::new(4, 3, 3), stone),
            ])
            .unwrap();
        assert_eq!(world.block(at), BlockId::AIR);
        assert_eq!(world.block(WorldPos::new(4, 3, 3)), stone);

        // An id of a larger registry names nothing here.
        let mut other = RegistryBuilder::new();
        let mut foreign = BlockId::AIR;
        for name in ["a:a", "a:b", "a:c"] {
            foreign = other
                .register(
                    name,
                    BlockProperties {
                        color: [0.0; 3],
                        opaque: true,
                        textures: None,
                    },
                )
                .unwrap();
        }
        let result = world.set_blocks(&[(at, stone), (WorldPos::new(5, 3, 3), foreign)]);
        assert_eq!(result, Err(EditError::UnknownBlock(foreign)));
        assert_eq!(world.block(at), BlockId::AIR);
    }
}
