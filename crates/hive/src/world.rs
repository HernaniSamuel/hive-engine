//! The state of the world the engine owns, which a game reaches through the
//! Game API's [`World`](crate::World) (ADR 0013, 0035): [`WorldState`]
//! implements its [`Host`], converting what a game gives and checking it.
//!
//! The methods of the operations are here; what each one does and refuses is
//! documented on the method of `World` of the same name.

use std::sync::Arc;
use std::time::Duration;

use glam::Vec3;
use hive_api::{
    BiomeDef, BlockId, BoxMove, EditError, Fill, FillError, Host, MoveStart, Moved, PlayError, Ray,
    RayHit, Setting, SettingError, SoundPlay, StageDef, StreamArea, StreamError, TreeDef,
    WorldGenDef, WorldPos,
};
use hive_jobs::Jobs;
use hive_persistence::{Save, SaveFile, TerrainId};
use hive_world::{BlockRegistry, ChunkPos, WorldError};
use hive_worldgen::{GENERATOR_VERSION, StageError};

use crate::convert::{self, WorldBiomes};
use crate::settings::SettingRequests;
use crate::sound::SoundRequests;
use crate::stages::{StageCode, WorldStages};
use crate::streaming::{ChangeLog, ChunkStatus, Slice, Streaming, TerrainInView};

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

/// The game's world as the engine holds it: the blocks, the terrain streamed
/// around them, their saved edits, the engine's settings asked for and what the
/// debug views show of the latest tick.
///
/// A game never sees it: it gets a [`World`](crate::World) over it in
/// [`Game::tick`](crate::Game::tick). Whoever runs the loop reads it through
/// [`Runner::world`](crate::Runner::world).
#[derive(Debug)]
pub struct WorldState {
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
    contacts: Vec<hive_world::WorldPos>,
    /// The sounds asked for and not yet taken, of any number of ticks.
    sounds: SoundRequests,
    /// The settings asked for in the latest tick.
    settings: SettingRequests,
    /// The batch being written, in the engine's types; kept for its
    /// allocation, since a game writes every tick it edits.
    batch: Vec<(hive_world::WorldPos, hive_world::BlockId)>,
    /// How many times a reload replaced the registry, so that whoever built
    /// something from it knows to look again.
    registry_number: u64,
    /// The biomes the game declared, if any, and its trees, which a request
    /// for a land of biomes takes (ADR 0049, 0052).
    biomes: Option<WorldBiomes>,
    /// The stages of generation the game declared, if any, which a request
    /// lists (ADR 0056).
    stages: Option<WorldStages>,
}

impl WorldState {
    /// An empty world of the blocks in `registry`, whose terrain is generated
    /// by jobs of `jobs`; the simulation builds it after `init`, when the
    /// registry is frozen (ADR 0012) until a reload replaces it.
    pub(crate) fn new(registry: BlockRegistry, jobs: &Jobs) -> Self {
        let streaming = Streaming::new(jobs, Arc::new(registry.clone()));
        Self {
            inner: hive_world::World::new(registry),
            streaming,
            save: Save::new(),
            moves: Vec::new(),
            contacts: Vec::new(),
            sounds: SoundRequests::default(),
            settings: SettingRequests::default(),
            batch: Vec::new(),
            registry_number: 0,
            biomes: None,
            stages: None,
        }
    }

    /// Replaces the registry with `registry`, which has every block of the
    /// current one under the same ids, for a game that declares `sounds`
    /// sounds, `biomes` and `trees` (ADR 0036, 0049, 0052). Chunks, edits and
    /// the stream stay, and the next request with biomes or trees that changed
    /// regenerates; the sounds asked for and not taken are dropped. The game's
    /// stages are then to be replaced too ([`set_stages`](Self::set_stages)).
    ///
    /// # Panics
    ///
    /// As [`hive_world::World::replace_registry`], and as
    /// [`with_biomes`](Self::with_biomes).
    pub(crate) fn reload(
        &mut self,
        registry: BlockRegistry,
        sounds: usize,
        biomes: &[BiomeDef],
        trees: &[TreeDef],
    ) {
        self.streaming.set_registry(Arc::new(registry.clone()));
        self.inner.replace_registry(registry);
        self.sounds = SoundRequests::new(sounds);
        self.registry_number += 1;
        self.set_biomes(biomes, trees);
    }

    /// Takes the stages `declared` and their `code`, none without it, in the
    /// place of any before. What those made is made again with the new code, if
    /// it declares the same stages ([`Streaming::set_stages`]). After
    /// [`reload`](Self::reload), whose registry the blocks they write are of.
    /// `jobs` is the pool the world was made with.
    pub(crate) fn set_stages(
        &mut self,
        declared: Vec<StageDef>,
        code: Option<StageCode>,
        jobs: &Jobs,
    ) {
        let blocks = self.inner.registry().len();
        self.stages = code.map(|code| WorldStages::new(declared, code, blocks, jobs));
        self.streaming.set_stages(self.stages.as_ref());
    }

    /// Takes the biomes `declared` and the `trees`, warning of two biomes of
    /// one climate and of a tree's biome that is not declared.
    fn set_biomes(&mut self, declared: &[BiomeDef], trees: &[TreeDef]) {
        self.biomes = convert::engine_biomes(self.inner.registry(), declared, trees);
        #[cfg(feature = "client")]
        for (tree, biome) in convert::unknown_biomes(declared, trees) {
            log::warn!("the tree {tree:?} grows in {biome:?}, a biome no module declared");
        }
        #[cfg(feature = "client")]
        if let Some(world) = &self.biomes {
            for (biome, first) in convert::equal_climates(&world.biomes) {
                log::warn!(
                    "the biomes {first:?} and {biome:?} have the same climate: \
                     both shape the height, but only {first:?} gives its blocks"
                );
            }
        }
    }

    /// A number that grows each time the registry is replaced.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn registry_number(&self) -> u64 {
        self.registry_number
    }

    /// The names of the blocks of the world but `hive:air`, in the order of
    /// their ids.
    pub(crate) fn block_names(&self) -> Vec<String> {
        let registry = self.inner.registry();
        registry
            .ids()
            .skip(1)
            .filter_map(|id| registry.name(id).map(str::to_owned))
            .collect()
    }

    /// The same world for a game that declared `declared` sounds, the only
    /// ones [`play_sound`](Self::play_sound) takes; without this, none.
    pub(crate) fn with_sounds(mut self, declared: usize) -> Self {
        self.sounds = SoundRequests::new(declared);
        self
    }

    /// The same world for a game that declared `declared` biomes and `trees`;
    /// without this, none.
    ///
    /// # Panics
    ///
    /// As [`convert::engine_biomes`], for a list not checked against these
    /// blocks.
    pub(crate) fn with_biomes(mut self, declared: &[BiomeDef], trees: &[TreeDef]) -> Self {
        self.set_biomes(declared, trees);
        self
    }

    /// The same world for a game that declared the stages `declared`, whose code
    /// is `code`; without this, none. `jobs` is the pool it was made with.
    pub(crate) fn with_stages(
        mut self,
        declared: Vec<StageDef>,
        code: StageCode,
        jobs: &Jobs,
    ) -> Self {
        self.set_stages(declared, Some(code), jobs);
        self
    }

    /// The biomes the game declared, which the map of the biomes colors.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn biomes(&self) -> Option<&WorldBiomes> {
        self.biomes.as_ref()
    }

    /// The value of `setting` asked for in the latest tick, clamped to its
    /// range, or else its default, as
    /// [`World::setting`](crate::World::setting). It is kept until the next
    /// tick (ADR 0038); nothing saves it.
    pub fn setting(&self, setting: Setting) -> f32 {
        self.settings.get(setting)
    }

    /// The value [`setting`](Self::setting) had before the latest tick.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn setting_before(&self, setting: Setting) -> f32 {
        self.settings.before(setting)
    }

    /// Puts every setting back to its default. The simulation calls it before
    /// each [`Game::tick`](crate::Game::tick).
    pub(crate) fn reset_settings(&mut self) {
        self.settings.reset();
    }

    /// [`World::set_settings`](crate::World::set_settings).
    ///
    /// # Errors
    ///
    /// Those of [`World::set_settings`](crate::World::set_settings).
    pub(crate) fn set_settings(&mut self, values: &[(Setting, f32)]) -> Result<(), SettingError> {
        self.settings.set(values)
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
    pub(crate) fn contacts(&self) -> &[hive_world::WorldPos] {
        &self.contacts
    }

    /// Unloads a share of what is too far and submits what is wanted. The simulation
    /// calls it after each [`Game::tick`](crate::Game::tick).
    pub(crate) fn update_stream(&mut self) {
        self.streaming.update(&mut self.inner, &mut self.save);
    }

    /// Why a stage of the game's could not make a chunk, after which nothing
    /// more is generated; see [`Streaming::stage_error`].
    pub(crate) fn stage_error(&self) -> Option<&StageError> {
        self.streaming.stage_error()
    }

    /// Waits until nothing is left to load, and unloads all that is too far.
    pub(crate) fn finish_loading(&mut self) {
        self.streaming.finish(&mut self.inner, &mut self.save);
    }

    /// Waits until no chunk is owed an order (ADR 0045).
    pub(crate) fn finish_orders(&mut self) {
        self.streaming
            .finish_orders(&mut self.inner, &mut self.save);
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

    /// What the stream is generating, as [`Streaming::terrain_in_view`].
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn terrain_in_view(&self) -> Option<TerrainInView<'_>> {
        self.streaming.terrain_in_view()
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

    /// The chunks the stream brought or took away, as
    /// [`Streaming::streamed_log`].
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn streamed_log(&self) -> &ChangeLog {
        self.streaming.streamed_log()
    }

    /// The chunks of the stream the game wrote to, as
    /// [`Streaming::written_log`].
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn written_log(&self) -> &ChangeLog {
        self.streaming.written_log()
    }

    /// The loaded chunks that wait to leave and the chunks that are owed an
    /// order, as [`Streaming::waiting`].
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn waiting(&self) -> usize {
        self.streaming.waiting()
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

    /// [`World::stream`](crate::World::stream).
    ///
    /// # Errors
    ///
    /// Those of [`World::stream`](crate::World::stream).
    pub(crate) fn stream(
        &mut self,
        def: &WorldGenDef,
        area: &StreamArea,
    ) -> Result<(), StreamError> {
        let terrain = convert::engine_world_gen(
            self.inner.registry(),
            self.biomes.as_ref(),
            self.stages.as_ref(),
            def,
        )?;
        self.streaming
            .request(&mut self.inner, &mut self.save, terrain, area)
    }

    /// Whether the chunk of `pos` is loaded, as
    /// [`World::is_loaded`](crate::World::is_loaded).
    pub fn is_loaded(&self, pos: WorldPos) -> bool {
        self.streaming.is_loaded(convert::engine_pos(pos).chunk())
    }

    /// The block at `pos`, as [`World::block`](crate::World::block).
    pub fn block(&self, pos: WorldPos) -> BlockId {
        convert::api_block(self.inner.block(convert::engine_pos(pos)))
    }

    /// The first block that is not air along `ray`, as
    /// [`World::raycast`](crate::World::raycast).
    pub fn raycast(&self, ray: &Ray) -> Option<RayHit> {
        let loaded = |pos: ChunkPos| self.streaming.is_loaded(pos);
        hive_physics::raycast(&self.inner, loaded, &convert::engine_ray(ray)).map(convert::api_hit)
    }

    /// [`World::move_box`](crate::World::move_box), which also remembers the
    /// move for the debug view.
    pub(crate) fn move_box(&mut self, request: &BoxMove) -> Moved {
        let loaded = |pos: ChunkPos| self.streaming.is_loaded(pos);
        let moved = hive_physics::move_box(
            &self.inner,
            loaded,
            &convert::engine_box(request),
            &mut self.contacts,
        );
        let moved = convert::api_moved(moved);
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

    /// [`World::play_sound`](crate::World::play_sound).
    ///
    /// # Errors
    ///
    /// Those of [`World::play_sound`](crate::World::play_sound).
    pub(crate) fn play_sound(&mut self, play: &SoundPlay) -> Result<(), PlayError> {
        self.sounds.push(play)
    }

    /// Writes one block, for the tests of this crate, as
    /// [`World::set_block`](crate::World::set_block).
    #[cfg(test)]
    pub(crate) fn set_block(&mut self, pos: WorldPos, id: BlockId) -> Result<(), EditError> {
        self.set_blocks(&[(pos, id)])
    }

    /// [`World::set_blocks`](crate::World::set_blocks).
    ///
    /// # Errors
    ///
    /// Those of [`World::set_blocks`](crate::World::set_blocks).
    pub(crate) fn set_blocks(&mut self, edits: &[(WorldPos, BlockId)]) -> Result<(), EditError> {
        self.batch.clear();
        for &(pos, id) in edits {
            let id = convert::engine_block(self.inner.registry(), id)
                .map_err(EditError::UnknownBlock)?;
            if !self.is_loaded(pos) {
                return Err(EditError::NotLoaded(pos));
            }
            self.batch.push((convert::engine_pos(pos), id));
        }
        self.inner
            .set_blocks(&self.batch)
            .map_err(|WorldError::UnknownBlock(id)| {
                EditError::UnknownBlock(convert::api_block(id))
            })?;
        // Each chunk once, so that a batch is one change a chunk in the log.
        // Neighbours in a batch are mostly in one chunk, hence the `dedup`
        // before the sort.
        let mut written: Vec<ChunkPos> = self.batch.iter().map(|&(pos, _)| pos.chunk()).collect();
        written.dedup();
        written.sort_unstable();
        written.dedup();
        for pos in written {
            self.streaming.mark_edited(pos);
        }
        Ok(())
    }

    /// [`World::fill`](crate::World::fill): writes the loaded chunks and
    /// leaves the others owed the order.
    ///
    /// # Errors
    ///
    /// Those of [`World::fill`](crate::World::fill).
    pub(crate) fn fill(&mut self, fill: &Fill) -> Result<(), FillError> {
        let fill = convert::engine_fill(self.inner.registry(), fill)?;
        let (chunks, far): (Vec<ChunkPos>, Vec<ChunkPos>) = fill
            .chunks()
            .into_iter()
            .partition(|&pos| self.streaming.is_loaded(pos));
        let changed = self
            .inner
            .fill(&fill, &chunks)
            .map_err(|WorldError::UnknownBlock(id)| {
                FillError::UnknownBlock(convert::api_block(id))
            })?;
        for pos in changed {
            self.streaming.mark_edited(pos);
        }
        self.streaming.owe(&Arc::new(fill), &far);
        Ok(())
    }
}

impl Host for WorldState {
    fn block(&self, pos: WorldPos) -> BlockId {
        self.block(pos)
    }

    fn set_blocks(&mut self, edits: &[(WorldPos, BlockId)]) -> Result<(), EditError> {
        self.set_blocks(edits)
    }

    fn fill(&mut self, fill: &Fill) -> Result<(), FillError> {
        self.fill(fill)
    }

    fn is_loaded(&self, pos: WorldPos) -> bool {
        self.is_loaded(pos)
    }

    fn raycast(&self, ray: &Ray) -> Option<RayHit> {
        self.raycast(ray)
    }

    fn move_box(&mut self, request: &BoxMove) -> Moved {
        self.move_box(request)
    }

    fn stream(&mut self, def: &WorldGenDef, area: &StreamArea) -> Result<(), StreamError> {
        self.stream(def, area)
    }

    fn play_sound(&mut self, play: &SoundPlay) -> Result<(), PlayError> {
        self.play_sound(play)
    }

    fn setting(&self, setting: Setting) -> f32 {
        self.setting(setting)
    }

    fn set_settings(&mut self, values: &[(Setting, f32)]) -> Result<(), SettingError> {
        self.set_settings(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::{api_block, engine_pos};
    use crate::{Land, Over, Shape, SoundId, TerrainDef, World};
    use hive_api::MAX_FILL_RADIUS;
    use hive_world::{BlockProperties, RegistryBuilder};

    fn world() -> (WorldState, BlockId) {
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
        (
            WorldState::new(builder.build(), &Jobs::inline()),
            api_block(stone),
        )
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
        assert_eq!(api_block(world.inner().block(engine_pos(at))), stone);
    }

    /// Flat ground up to height 16, all of one block.
    fn flat(stone: BlockId) -> WorldGenDef {
        WorldGenDef {
            seed: 1,
            land: Land::Hills(TerrainDef {
                base_height: 16.0,
                amplitude: 0.0,
                wavelength: 64.0,
                octaves: 1,
                roughness: 0.5,
                soil_depth: 3,
                surface: stone,
                soil: stone,
                rock: stone,
            }),
            stages: Vec::new(),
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
        assert_eq!(world.contacts(), [engine_pos(floor)]);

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
        let id = convert::engine_block(world.inner.registry(), stone).unwrap();
        world.inner.set_blocks(&[(engine_pos(behind), id)]).unwrap();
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
    fn a_reload_takes_the_sounds_of_the_new_game() {
        let (world, _) = world();
        let mut state = world.with_sounds(1);
        let play = |sound| SoundPlay {
            sound: SoundId::new(sound),
            position: Vec3::ZERO,
            volume: 1.0,
            pitch: 1.0,
        };
        state.play_sound(&play(0)).expect("declared");
        let registry = state.inner().registry().clone();

        state.reload(registry, 2, &[], &[]);
        state.play_sound(&play(1)).expect("declared now");
        let mut taken = Vec::new();
        state.take_sounds(&mut taken);
        // The one asked of the old game is dropped.
        assert_eq!(taken, [play(1)]);
    }

    #[test]
    fn an_id_the_game_made_up_is_refused_by_every_operation_that_takes_one() {
        let (world, stone) = world();
        let mut state = world.with_sounds(1);
        let mut api = World::new(&mut state);
        let at = WorldPos::new(1, 2, 3);
        let area = StreamArea {
            center: at,
            radius: 0,
        };
        for made_up in [BlockId::new(2), BlockId::new(u16::MAX)] {
            let refused = Err(EditError::UnknownBlock(made_up));
            assert_eq!(api.set_block(at, made_up), refused);
            assert_eq!(api.set_blocks(&[(at, stone), (at, made_up)]), refused);
            for field in 0..3 {
                let mut def = flat(stone);
                let Land::Hills(terrain) = &mut def.land else {
                    panic!("hills");
                };
                *[&mut terrain.surface, &mut terrain.soil, &mut terrain.rock][field] = made_up;
                assert_eq!(
                    api.stream(&def, &area),
                    Err(StreamError::UnknownBlock(made_up))
                );
            }
        }
        let play = SoundPlay {
            sound: SoundId::new(1),
            position: Vec3::ZERO,
            volume: 1.0,
            pitch: 1.0,
        };
        assert_eq!(
            api.play_sound(&play),
            Err(PlayError::UnknownSound(SoundId::new(1)))
        );
        // Nothing was written, streamed or asked for.
        assert_eq!(api.block(at), BlockId::AIR);
        assert!(api.is_loaded(WorldPos::new(1_000_000, 0, 0)));
        assert_eq!(state.streaming().center(), None);
    }

    fn ball(center: WorldPos, radius: u32, block: BlockId, over: Over) -> Fill {
        Fill {
            shape: Shape::Ball { center, radius },
            block,
            over,
        }
    }

    #[test]
    fn an_order_writes_over_what_it_names_in_the_order_of_the_calls() {
        let (mut state, stone) = world();
        let mut api = World::new(&mut state);
        // On a chunk corner, so the ball is in eight chunks.
        let center = WorldPos::new(0, 0, 0);
        let edge = WorldPos::new(-4, 0, 0);
        api.fill(&ball(center, 4, stone, Over::Any)).unwrap();
        assert_eq!(api.block(center), stone);
        assert_eq!(api.block(edge), stone);
        assert_eq!(api.block(WorldPos::new(5, 0, 0)), BlockId::AIR);

        // Air, over stone alone, leaves the rim.
        api.fill(&ball(center, 3, BlockId::AIR, Over::Only(vec![stone])))
            .unwrap();
        assert_eq!(api.block(center), BlockId::AIR);
        assert_eq!(api.block(edge), stone);

        // An empty list of blocks to write over takes none.
        api.fill(&ball(center, 4, stone, Over::Only(Vec::new())))
            .unwrap();
        assert_eq!(api.block(center), BlockId::AIR);

        // All but stone: the hole is filled, the rim is as it was.
        api.fill(&ball(center, 4, stone, Over::Except(vec![stone])))
            .unwrap();
        assert_eq!(api.block(center), stone);
        assert_eq!(api.block(edge), stone);
    }

    #[test]
    fn a_refused_order_writes_nothing() {
        let (mut state, stone) = world();
        let mut api = World::new(&mut state);
        let at = WorldPos::new(1, 2, 3);
        let made_up = BlockId::new(2);
        let unknown = Err(FillError::UnknownBlock(made_up));
        assert_eq!(api.fill(&ball(at, 1, made_up, Over::Any)), unknown);
        for over in [
            Over::Only(vec![stone, made_up]),
            Over::Except(vec![made_up]),
        ] {
            assert_eq!(api.fill(&ball(at, 1, stone, over)), unknown);
        }
        let too_large = Err(FillError::TooLarge);
        for radius in [MAX_FILL_RADIUS + 1, u32::MAX] {
            assert_eq!(api.fill(&ball(at, radius, stone, Over::Any)), too_large);
        }
        // One block more than a ball of the largest radius is across, on each
        // axis, and as far as two blocks can be.
        let longer = [
            (at, WorldPos::new(at.x + 257, at.y, at.z)),
            (at, WorldPos::new(at.x, at.y - 257, at.z)),
            (WorldPos::new(at.x, at.y, at.z + 257), at),
            (WorldPos::new(i64::MIN, 0, 0), WorldPos::new(i64::MAX, 0, 0)),
        ];
        for (from, to) in longer {
            let order = Fill {
                shape: Shape::Box { from, to },
                block: stone,
                over: Over::Any,
            };
            assert_eq!(api.fill(&order), too_large, "{from:?} {to:?}");
        }
        assert_eq!(state.inner().version(), 0);
    }

    #[test]
    fn the_largest_shapes_are_taken() {
        let (mut state, stone) = world();
        let mut api = World::new(&mut state);
        let center = WorldPos::new(0, 0, 0);
        api.fill(&ball(center, MAX_FILL_RADIUS, stone, Over::Any))
            .unwrap();
        assert_eq!(api.block(WorldPos::new(0, -128, 0)), stone);
        // 257 blocks on one side, at the end of `i64`, the corners swapped.
        let from = WorldPos::new(i64::MAX, 1000, 0);
        let to = WorldPos::new(i64::MAX - 256, 1000, 0);
        api.fill(&Fill {
            shape: Shape::Box { from, to },
            block: stone,
            over: Over::Any,
        })
        .unwrap();
        assert_eq!(api.block(from), stone);
        assert_eq!(api.block(to), stone);
    }

    #[test]
    fn blocks_at_the_ends_of_i64_are_written_and_read_through_the_api() {
        let (mut state, stone) = world();
        let mut api = World::new(&mut state);
        let ends = [
            WorldPos::new(i64::MIN, i64::MIN, i64::MIN),
            WorldPos::new(i64::MAX, i64::MAX, i64::MAX),
        ];
        api.set_blocks(&ends.map(|at| (at, stone))).unwrap();
        for at in ends {
            assert_eq!(api.block(at), stone, "{at:?}");
        }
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
            foreign = api_block(
                other
                    .register(
                        name,
                        BlockProperties {
                            color: [0.0; 3],
                            opaque: true,
                            textures: None,
                        },
                    )
                    .unwrap(),
            );
        }
        let result = world.set_blocks(&[(at, stone), (WorldPos::new(5, 3, 3), foreign)]);
        assert_eq!(result, Err(EditError::UnknownBlock(foreign)));
        assert_eq!(world.block(at), BlockId::AIR);
    }
}
