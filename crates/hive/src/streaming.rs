//! The world streamed around a centre (ADR 0021): the request a game makes
//! with [`World::stream`](crate::World::stream), which columns are loaded, the
//! edits kept of those that left, and the jobs that generate the others
//! (ADR 0020).
//!
//! Nothing here reads a clock. *What* a column holds depends only on the
//! request; *when* it arrives depends on the machine, since it arrives when its
//! job is done.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use hive_jobs::{Finished, JobGroup, Jobs};
use hive_world::{BlockId, Chunk, ChunkBlocks, ChunkPos, ColumnPos, WorldPos};
use hive_worldgen::{Generator, WorldGenDef};

/// The columns a tick takes into the world, at most: the 64 chunks of the four
/// layers a tick made before the work moved to jobs, about 2.4 ms of storing.
const COLUMNS_PER_TICK: usize = 16;

/// The columns being generated, at most: twice what a tick takes, so that the
/// workers have work until the next one. A change of request costs at most
/// these.
const MAX_GENERATING: usize = 32;

/// The most chunks a stream can hold: 1 GiB of blocks, at 64 KiB a chunk.
const MAX_STREAM_CHUNKS: u128 = 16_384;

/// Where to stream the world, for [`World::stream`](crate::World::stream): the
/// columns of chunks around a centre.
///
/// The column of a chunk is its `(x, z)`; a loaded column holds the chunks of
/// [`layers`](Self::layers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamArea {
    /// The block whose column is the middle of the area; its height does not
    /// matter.
    pub center: WorldPos,
    /// How far, in chunks, every chunk has its neighbours: the engine loads
    /// the columns within `radius + 1` of the centre's and unloads those beyond
    /// `radius + 2`.
    pub radius: u32,
    /// The chunk heights generated, both included, in any order. Heights
    /// outside [`ChunkPos`]'s range are clamped to it.
    pub layers: [i64; 2],
}

/// Why [`World::stream`](crate::World::stream) refused a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamError {
    /// A block of the definition is not one this game declared.
    UnknownBlock(BlockId),
    /// The area holds more than 16 384 chunks:
    /// `(2 * (radius + 2) + 1)² * layers`.
    TooManyChunks,
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownBlock(id) => {
                write!(f, "block id {} is not one the game declared", id.index())
            }
            Self::TooManyChunks => write!(
                f,
                "the area holds more than {MAX_STREAM_CHUNKS} chunks to generate"
            ),
        }
    }
}

impl std::error::Error for StreamError {}

/// What is known of one column near the centre, for the client's map.
// Only the client (feature `client`) reads it outside the tests.
#[cfg_attr(not(feature = "client"), allow(dead_code))]
pub(crate) struct ColumnStatus {
    pub(crate) column: ColumnPos,
    /// In chunks from the centre's column: x, then z.
    pub(crate) offset: [i32; 2],
    pub(crate) loaded: bool,
    /// A job was submitted for it and its result not taken.
    pub(crate) generating: bool,
    /// The game wrote to it: it has edited chunks, in the world or kept.
    pub(crate) edited: bool,
}

/// The request in force and where the walk over its columns is.
struct Request {
    /// Clamped, so that a repeated request compares equal.
    def: WorldGenDef,
    /// The lowest and the highest chunk height, in range.
    layers: [i64; 2],
    /// The number of `def` with `layers`: it grows when either changes.
    revision: u64,
    /// The generator of `def`, shared with the jobs in flight.
    generator: Arc<Generator>,
    center: ColumnPos,
    radius: u32,
    /// The columns within `radius + 1` of the centre, as offsets from it,
    /// nearest first.
    offsets: Vec<[i32; 2]>,
    /// The first offset not yet looked at since the walk last started over.
    cursor: usize,
}

impl Request {
    /// Whether `column` is within `radius + extra` chunks of the centre.
    fn within(&self, column: ColumnPos, extra: u32) -> bool {
        // Two columns are less than 2^59 apart on each axis, so the
        // differences fit, but their squares may not: the axes are compared
        // with the reach, which a request keeps small, before squaring.
        let dx = column.x() - self.center.x();
        let dz = column.z() - self.center.z();
        let reach = i64::from(self.radius) + i64::from(extra);
        dx.abs() <= reach && dz.abs() <= reach && dx * dx + dz * dz <= reach * reach
    }
}

/// A column that is in the world.
struct Column {
    /// The revision it was generated for.
    revision: u64,
    /// The layers it was generated in.
    layers: [i64; 2],
    /// The heights of the chunks the game has written to.
    edited: BTreeSet<i64>,
    /// The world's version once this column was stored, kept edits included:
    /// a chunk of it with a later version was written by the game (ADR 0023).
    arrived: u64,
}

impl Column {
    /// The heights at which the column can have chunks: its layers, and those
    /// the game wrote to outside them.
    fn heights(&self) -> impl Iterator<Item = i64> + '_ {
        let [bottom, top] = self.layers;
        let outside = self.edited.iter().copied();
        (bottom..=top).chain(outside.filter(move |y| !(bottom..=top).contains(y)))
    }
}

/// What a job makes: the chunks of one column.
struct Generated {
    column: ColumnPos,
    revision: u64,
    layers: [i64; 2],
    /// One per layer, from the bottom up.
    chunks: Vec<ChunkBlocks>,
}

/// The chunk of `column` at height `y`, which is a chunk height in range.
fn chunk_pos(column: ColumnPos, y: i64) -> ChunkPos {
    ChunkPos::new(column.x(), y, column.z()).expect("a column and a height in range")
}

/// The offsets of the columns within `radius + 1` of a centre, by distance, x
/// and z. `radius` is small: a request with a large one is refused.
fn offsets(radius: u32) -> Vec<[i32; 2]> {
    let reach = radius as i32 + 1;
    let squared = |[x, z]: [i32; 2]| x * x + z * z;
    let mut offsets: Vec<[i32; 2]> = (-reach..=reach)
        .flat_map(|x| (-reach..=reach).map(move |z| [x, z]))
        .filter(|&offset| squared(offset) <= reach * reach)
        .collect();
    offsets.sort_unstable_by_key(|&offset| (squared(offset), offset));
    offsets
}

/// The stream of one world. A world that never asked for one has no request
/// and is loaded everywhere.
///
/// The methods that change blocks take the [`hive_world::World`] the chunks go
/// into, which must be the same every time.
pub(crate) struct Streaming {
    group: JobGroup<Generated>,
    request: Option<Request>,
    loaded: BTreeMap<ColumnPos, Column>,
    /// The edited chunks of columns that are not loaded, of the revision in
    /// force.
    kept: BTreeMap<ColumnPos, Vec<(i64, Arc<Chunk>)>>,
    /// The columns with a job whose result has not been taken: at most one job
    /// each.
    generating: BTreeSet<ColumnPos>,
    /// The centre, the radius or the revision changed since the last unload.
    moved: bool,
    /// Grows when a column enters or leaves `loaded`: what the client's meshes
    /// wait for. A column replaced by another revision's does not count.
    loaded_changes: u64,
    /// The chunks generated since the world was made, stored or not.
    chunks: u64,
    /// The time the jobs of those chunks took.
    job_time: Duration,
}

impl Streaming {
    pub(crate) fn new(jobs: &Jobs) -> Self {
        Self {
            group: jobs.group(),
            request: None,
            loaded: BTreeMap::new(),
            kept: BTreeMap::new(),
            generating: BTreeSet::new(),
            moved: false,
            loaded_changes: 0,
            chunks: 0,
            job_time: Duration::ZERO,
        }
    }

    /// Makes `def` over `area` the request. It only records it: the work is
    /// [`update`](Self::update)'s. The first request removes every chunk of
    /// `world`, whose registry `def`'s blocks are checked against.
    ///
    /// # Errors
    ///
    /// See [`StreamError`]; the request in force stays.
    pub(crate) fn request(
        &mut self,
        world: &mut hive_world::World,
        def: &WorldGenDef,
        area: &StreamArea,
    ) -> Result<(), StreamError> {
        let def = def.clamped();
        let terrain = def.terrain;
        if let Some(id) = [terrain.surface, terrain.soil, terrain.rock]
            .into_iter()
            .find(|id| id.index() >= world.registry().len())
        {
            return Err(StreamError::UnknownBlock(id));
        }
        let mut layers = area.layers.map(|y| y.clamp(ChunkPos::MIN, ChunkPos::MAX));
        layers.sort_unstable();
        // In `u128`: the largest request is near 2^125.
        let side = 2 * (u128::from(area.radius) + 2) + 1;
        let height = u128::from(layers[1].abs_diff(layers[0])) + 1;
        if side * side * height > MAX_STREAM_CHUNKS {
            return Err(StreamError::TooManyChunks);
        }
        let center = area.center.chunk().column();

        let Some(request) = &mut self.request else {
            let written: Vec<ChunkPos> = world.chunks().map(|(pos, _)| pos).collect();
            for pos in written {
                world.remove_chunk(pos);
            }
            self.request = Some(Request {
                def,
                layers,
                revision: 1,
                generator: Arc::new(Generator::new(&def)),
                center,
                radius: area.radius,
                offsets: offsets(area.radius),
                cursor: 0,
            });
            self.moved = true;
            return Ok(());
        };
        if request.def != def || request.layers != layers {
            request.def = def;
            request.layers = layers;
            request.revision += 1;
            request.generator = Arc::new(Generator::new(&def));
            request.cursor = 0;
            self.kept.clear();
            self.moved = true;
        }
        if request.center != center || request.radius != area.radius {
            if request.radius != area.radius {
                request.offsets = offsets(area.radius);
            }
            request.center = center;
            request.radius = area.radius;
            request.cursor = 0;
            self.moved = true;
        }
        Ok(())
    }

    /// Whether `column` is in the world: every column is without a request.
    pub(crate) fn is_loaded(&self, column: ColumnPos) -> bool {
        self.request.is_none() || self.loaded.contains_key(&column)
    }

    /// The world's version once the column of `pos` was stored, whatever its
    /// height, so that a later version of a chunk or of its border is a write
    /// of the game's; `None` if the column is not loaded. 0 without a request,
    /// where nothing arrives and every write is the game's.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn arrived(&self, pos: ChunkPos) -> Option<u64> {
        if self.request.is_none() {
            return Some(0);
        }
        self.loaded.get(&pos.column()).map(|column| column.arrived)
    }

    /// The column the request is centred on; `None` without a request.
    // Only the client (feature `client`) reads these outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn center(&self) -> Option<ColumnPos> {
        self.request.as_ref().map(|request| request.center)
    }

    /// A number that grows each time the set of loaded columns changes.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn loaded_changes(&self) -> u64 {
        self.loaded_changes
    }

    /// The columns with a job whose result has not been taken.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn generating(&self) -> usize {
        self.generating.len()
    }

    /// How far, in chunks, the columns of [`statuses`](Self::statuses) reach,
    /// which is `radius + 2`, and the status of each of those inside the
    /// world. `None` without a request.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn statuses(&self) -> Option<(u32, Vec<ColumnStatus>)> {
        let request = self.request.as_ref()?;
        let center = request.center;
        let statuses = offsets(request.radius + 1)
            .into_iter()
            .filter_map(|offset| {
                // Cannot overflow: a coordinate is within 2^58.
                let x = center.x() + i64::from(offset[0]);
                let z = center.z() + i64::from(offset[1]);
                let column = ColumnPos::new(x, z)?;
                let loaded = self.loaded.get(&column);
                Some(ColumnStatus {
                    column,
                    offset,
                    loaded: loaded.is_some(),
                    generating: self.generating.contains(&column),
                    edited: loaded.is_some_and(|loaded| !loaded.edited.is_empty())
                        || self.kept.contains_key(&column),
                })
            })
            .collect();
        Some((request.radius + 2, statuses))
    }

    /// Records that the game wrote to the chunk at `pos`, which is loaded.
    pub(crate) fn mark_edited(&mut self, pos: ChunkPos) {
        if let Some(column) = self.loaded.get_mut(&pos.column()) {
            column.edited.insert(pos.y());
        }
    }

    /// Takes the columns that are ready into `world`, at most
    /// [`COLUMNS_PER_TICK`]; results that are no longer wanted are dropped and
    /// do not count.
    pub(crate) fn receive(&mut self, world: &mut hive_world::World) {
        let mut stored = 0;
        while stored < COLUMNS_PER_TICK {
            let Some(finished) = self.group.try_next() else {
                break;
            };
            stored += usize::from(self.accept(world, finished));
        }
    }

    /// Unloads the columns that are too far from the centre and submits jobs
    /// for the nearest wanted ones, up to [`MAX_GENERATING`] in flight.
    pub(crate) fn update(&mut self, world: &mut hive_world::World) {
        if std::mem::take(&mut self.moved) {
            self.unload(world);
        }
        self.submit();
    }

    /// Submits and takes until no column is wanted or being generated,
    /// waiting for the jobs.
    pub(crate) fn finish(&mut self, world: &mut hive_world::World) {
        loop {
            self.update(world);
            let Some(finished) = self.group.wait_next() else {
                break;
            };
            self.accept(world, finished);
        }
    }

    /// The chunks generated since the world was made, whether or not they
    /// were stored or changed it.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn chunks_generated(&self) -> u64 {
        self.chunks
    }

    /// The time the jobs of the results taken so far took.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn job_time(&self) -> Duration {
        self.job_time
    }

    /// Whether `column` is to be generated: near enough and not loaded in the
    /// revision in force.
    fn wanted(&self, column: ColumnPos) -> bool {
        self.request.as_ref().is_some_and(|request| {
            request.within(column, 1)
                && self
                    .loaded
                    .get(&column)
                    .is_none_or(|loaded| loaded.revision != request.revision)
        })
    }

    /// Takes one result, and says whether it went into the world.
    fn accept(&mut self, world: &mut hive_world::World, finished: Finished<Generated>) -> bool {
        let generated = finished.value;
        let column = generated.column;
        self.job_time += finished.time;
        self.chunks += generated.chunks.len() as u64;
        self.generating.remove(&column);
        let stored = self.store(world, &generated);
        // Still wanted (stale, or made for other layers): the walk has passed
        // it, so it starts over.
        if self.wanted(column)
            && let Some(request) = &mut self.request
        {
            request.cursor = 0;
        }
        stored
    }

    /// Puts a generated column into `world`, if it is wanted and newer than
    /// what is there, and says whether it did.
    fn store(&mut self, world: &mut hive_world::World, generated: &Generated) -> bool {
        let column = generated.column;
        let Some(request) = &self.request else {
            return false;
        };
        let older = self
            .loaded
            .get(&column)
            .is_none_or(|loaded| loaded.revision < generated.revision);
        if generated.layers != request.layers || !self.wanted(column) || !older {
            return false;
        }
        // Kept chunks are of the revision in force, so they never go into an
        // older column.
        let kept = if generated.revision == request.revision {
            self.kept.remove(&column).unwrap_or_default()
        } else {
            Vec::new()
        };
        let [bottom, top] = generated.layers;
        if let Some(old) = self.loaded.remove(&column) {
            for y in old.heights().filter(|y| !(bottom..=top).contains(y)) {
                world.remove_chunk(chunk_pos(column, y));
            }
        } else {
            self.loaded_changes += 1;
        }
        for (y, blocks) in (bottom..=top).zip(&generated.chunks) {
            if kept.iter().all(|&(kept_y, _)| kept_y != y) {
                world
                    .replace_chunk(chunk_pos(column, y), blocks)
                    .expect("the request's blocks were checked against this registry");
            }
        }
        let mut edited = BTreeSet::new();
        for (y, chunk) in kept {
            world.restore_chunk(chunk_pos(column, y), chunk);
            edited.insert(y);
        }
        self.loaded.insert(
            column,
            Column {
                revision: generated.revision,
                layers: generated.layers,
                edited,
                arrived: world.version(),
            },
        );
        true
    }

    /// Removes the columns beyond `radius + 2`, and the stale ones beyond
    /// `radius + 1`, which nothing would replace. The edited chunks of one that
    /// is not stale are kept.
    fn unload(&mut self, world: &mut hive_world::World) {
        let Some(request) = &self.request else {
            return;
        };
        let gone: Vec<ColumnPos> = self
            .loaded
            .iter()
            .filter(|&(&pos, column)| {
                !request.within(pos, 2)
                    || (column.revision != request.revision && !request.within(pos, 1))
            })
            .map(|(&pos, _)| pos)
            .collect();
        for pos in gone {
            let Some(column) = self.loaded.remove(&pos) else {
                continue;
            };
            self.loaded_changes += 1;
            let current = column.revision == request.revision;
            let mut kept = Vec::new();
            for y in column.heights() {
                if let Some(chunk) = world.remove_chunk(chunk_pos(pos, y))
                    && current
                    && column.edited.contains(&y)
                {
                    kept.push((y, chunk));
                }
            }
            if !kept.is_empty() {
                self.kept.insert(pos, kept);
            }
        }
    }

    /// Walks the offsets from the cursor and submits the wanted columns that
    /// have no job, up to [`MAX_GENERATING`] in flight.
    fn submit(&mut self) {
        while self.generating.len() < MAX_GENERATING {
            let Some(request) = &mut self.request else {
                return;
            };
            let Some(&[dx, dz]) = request.offsets.get(request.cursor) else {
                return;
            };
            request.cursor += 1;
            // Columns past the edge of the world do not exist, so are never
            // wanted. The sum cannot overflow: a coordinate is within 2^58.
            let center = request.center;
            let (x, z) = (center.x() + i64::from(dx), center.z() + i64::from(dz));
            let Some(column) = ColumnPos::new(x, z) else {
                continue;
            };
            if self.generating.contains(&column) || !self.wanted(column) {
                continue;
            }
            let Some(request) = &self.request else {
                return;
            };
            let generator = Arc::clone(&request.generator);
            let (revision, layers) = (request.revision, request.layers);
            self.generating.insert(column);
            self.group.submit(move || {
                let chunks = (layers[0]..=layers[1])
                    .map(|y| {
                        let mut blocks = ChunkBlocks::new();
                        generator.generate(chunk_pos(column, y), &mut blocks);
                        blocks
                    })
                    .collect();
                Generated {
                    column,
                    revision,
                    layers,
                    chunks,
                }
            });
        }
    }
}

impl fmt::Debug for Streaming {
    // Not the chunks nor the generator, whose stages are opaque.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let request = self.request.as_ref();
        f.debug_struct("Streaming")
            .field("center", &request.map(|r| r.center))
            .field("radius", &request.map(|r| r.radius))
            .field("loaded", &self.loaded.len())
            .field("kept", &self.kept.len())
            .field("generating", &self.generating.len())
            .field("chunks", &self.chunks)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use hive_world::{BlockProperties, RegistryBuilder};
    use hive_worldgen::TerrainDef;

    use super::*;
    use crate::{
        EditError, Frame, Game, PresentInput, Runner, Setup, SetupError, TickInput, TickRate, World,
    };

    fn column(x: i64, z: i64) -> ColumnPos {
        ColumnPos::new(x, z).expect("in range")
    }

    /// A block of the column of chunks `(x, z)`, in the chunk of height `y`.
    fn block_of(x: i64, y: i64, z: i64) -> WorldPos {
        WorldPos::new(x * 32 + 1, y * 32 + 2, z * 32 + 3)
    }

    /// An area around the column of chunks `(x, z)`.
    fn around(x: i64, z: i64, radius: u32, layers: [i64; 2]) -> StreamArea {
        StreamArea {
            center: block_of(x, 0, z),
            radius,
            layers,
        }
    }

    /// Three blocks, and their ids.
    fn blocks() -> (hive_world::BlockRegistry, [BlockId; 3]) {
        let mut builder = RegistryBuilder::new();
        let ids = ["test:grass", "test:dirt", "test:stone"].map(|name| {
            let properties = BlockProperties {
                color: [0.5; 3],
                opaque: true,
                textures: None,
            };
            builder.register(name, properties).expect("a new name")
        });
        (builder.build(), ids)
    }

    /// Flat terrain far above the layers of these tests, so that every chunk
    /// generated is full of `rock` and so shows in the world.
    fn solid(rock: BlockId) -> WorldGenDef {
        WorldGenDef {
            seed: 1,
            terrain: TerrainDef {
                base_height: 1000.0,
                amplitude: 0.0,
                wavelength: 64.0,
                octaves: 1,
                roughness: 0.5,
                soil_depth: 3,
                surface: rock,
                soil: rock,
                rock,
            },
        }
    }

    /// A world with inline jobs, so that a test decides when each one runs.
    struct Fixture {
        jobs: Jobs,
        world: World,
        ids: [BlockId; 3],
    }

    impl Fixture {
        fn new() -> Self {
            let jobs = Jobs::inline();
            let (registry, ids) = blocks();
            let world = World::new(registry, &jobs);
            Self { jobs, world, ids }
        }

        /// What a tick does around `Game::tick`, which here is `game`.
        fn tick<R>(&mut self, game: impl FnOnce(&mut World) -> R) -> R {
            self.world.receive_columns();
            let result = game(&mut self.world);
            self.world.update_stream();
            result
        }

        fn stream(&mut self, rock: BlockId, area: StreamArea) {
            self.tick(|world| world.stream(&solid(rock), &area))
                .expect("valid");
        }

        /// Streams and loads everything.
        fn load(&mut self, rock: BlockId, area: StreamArea) {
            self.stream(rock, area);
            self.world.finish_loading();
        }

        fn loaded(&self) -> Vec<ColumnPos> {
            self.world.streaming().loaded.keys().copied().collect()
        }

        fn chunk_positions(&self) -> Vec<ChunkPos> {
            self.world.inner().chunks().map(|(pos, _)| pos).collect()
        }
    }

    /// The columns within `reach` chunks of `(x, z)`, in `ColumnPos` order.
    fn disk(x: i64, z: i64, reach: i64) -> Vec<ColumnPos> {
        (-reach..=reach)
            .flat_map(|dx| (-reach..=reach).map(move |dz| (dx, dz)))
            .filter(|(dx, dz)| dx * dx + dz * dz <= reach * reach)
            .map(|(dx, dz)| column(x + dx, z + dz))
            .collect()
    }

    #[test]
    fn columns_load_nearest_first_and_unload_past_the_margin() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        f.stream(stone, around(0, 0, 3, [0, 1]));
        assert!(f.loaded().is_empty(), "no job has run");

        // Inline jobs run one at a time, so each tick takes one column.
        let mut order = Vec::new();
        while f.jobs.run_one() {
            let before = f.loaded();
            f.tick(|_| ());
            let new: Vec<ColumnPos> = f
                .loaded()
                .into_iter()
                .filter(|c| !before.contains(c))
                .collect();
            assert_eq!(new.len(), 1);
            order.push(new[0]);
        }
        let distance = |c: &ColumnPos| (c.x() * c.x() + c.z() * c.z(), c.x(), c.z());
        assert_eq!(order[0], column(0, 0));
        assert!(order.is_sorted_by_key(distance), "{order:?}");
        assert_eq!(f.loaded(), disk(0, 0, 4), "the radius and one more");
        assert_eq!(f.chunk_positions().len(), disk(0, 0, 4).len() * 2);

        // One column over: what is within radius + 2 = 5 stays.
        f.load(stone, around(1, 0, 3, [0, 1]));
        assert!(f.world.is_loaded(block_of(-4, 0, 0)), "5 from the centre");
        // Two over: (-4, 0) is 6 away, and leaves with its chunks.
        f.load(stone, around(2, 0, 3, [0, 1]));
        assert!(!f.world.is_loaded(block_of(-4, 0, 0)));
        assert!(f.chunk_positions().iter().all(|p| p.x() > -4 || p.z() != 0));
        for c in f.loaded() {
            assert!(disk(2, 0, 5).contains(&c), "{c:?}");
        }
        for c in disk(2, 0, 4) {
            assert!(f.loaded().contains(&c), "{c:?}");
        }
    }

    #[test]
    fn only_a_write_of_the_games_is_above_when_its_column_arrived() {
        let mut f = Fixture::new();
        let rock = f.ids[2];
        let chunk = block_of(0, 0, 0).chunk();
        // Without a stream, everything is there from the start.
        assert_eq!(f.world.arrived(chunk), Some(0));
        let area = around(0, 0, 1, [0, 0]);
        f.stream(rock, area);
        assert_eq!(f.world.arrived(chunk), None);
        f.world.finish_loading();
        let version = |world: &World| world.inner().chunk(chunk).expect("full").version();
        assert!(version(&f.world) <= f.world.arrived(chunk).expect("loaded"));

        f.world
            .set_block(block_of(0, 0, 0), BlockId::AIR)
            .expect("loaded");
        assert!(version(&f.world) > f.world.arrived(chunk).expect("loaded"));

        // Out and back: the kept edit comes back as part of what arrived.
        f.load(rock, around(20, 0, 1, [0, 0]));
        assert_eq!(f.world.arrived(chunk), None);
        f.load(rock, area);
        assert_eq!(f.world.block(block_of(0, 0, 0)), BlockId::AIR);
        assert!(version(&f.world) <= f.world.arrived(chunk).expect("loaded"));
    }

    #[test]
    fn a_tick_takes_at_most_16_columns_and_32_are_generated_at_once() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        f.stream(stone, around(0, 0, 8, [0, 0]));
        assert_eq!(f.world.streaming().generating.len(), 32);
        f.jobs.run_pending(Duration::MAX);
        f.tick(|_| ());
        assert_eq!(f.loaded().len(), 16);
        assert_eq!(f.world.chunks_generated(), 16);
        // The 16 taken made room for 16 more.
        assert_eq!(f.world.streaming().generating.len(), 32);
        assert!(f.world.streaming().job_time() > Duration::ZERO);
    }

    #[test]
    fn dropped_results_do_not_count_towards_the_16() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        f.stream(stone, around(0, 0, 8, [0, 0]));
        f.jobs.run_pending(Duration::MAX);
        // Far away before the 32 results are taken: none is wanted.
        f.world
            .stream(&solid(stone), &around(100, 0, 8, [0, 0]))
            .unwrap();
        f.tick(|_| ());
        assert!(f.loaded().is_empty());
        assert_eq!(f.world.chunks_generated(), 32, "all were taken");
    }

    #[test]
    fn going_back_and_forth_over_a_border_reloads_nothing() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        f.load(stone, around(0, 0, 3, [0, 0]));
        f.load(stone, around(1, 0, 3, [0, 0]));
        let generated = f.world.chunks_generated();
        let version = f.world.inner().version();
        for x in [0, 1, 0, 1] {
            f.load(stone, around(x, 0, 3, [0, 0]));
        }
        assert_eq!(f.world.chunks_generated(), generated);
        assert_eq!(f.world.inner().version(), version);
    }

    #[test]
    fn edits_survive_a_round_trip_outside_the_layers_too() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        let area = around(0, 0, 2, [0, 1]);
        f.load(stone, area);

        let inside = block_of(0, 1, 0);
        let outside = block_of(0, 5, 0);
        let below = block_of(0, -3, 0);
        f.world
            .set_blocks(&[(inside, grass), (outside, grass), (below, grass)])
            .unwrap();
        // A chunk the game empties comes back empty, not as generated.
        let emptied = block_of(1, 0, 0).chunk();
        let all_air: Vec<(WorldPos, BlockId)> =
            Chunk::blocks(f.world.inner().chunk(emptied).expect("loaded"))
                .map(|(local, _)| (emptied.block(local), BlockId::AIR))
                .collect();
        f.world.set_blocks(&all_air).unwrap();

        for round in 0..2 {
            f.load(stone, around(50, 0, 2, [0, 1]));
            assert_eq!(f.world.block(inside), BlockId::AIR, "not loaded");
            assert!(f.chunk_positions().iter().all(|p| p.x() > 10));
            f.load(stone, area);
            for pos in [inside, outside, below] {
                assert_eq!(f.world.block(pos), grass, "{pos:?}, round {round}");
            }
            assert_eq!(f.world.block(WorldPos::new(2, 34, 3)), stone);
            assert_eq!(f.world.block(emptied.origin()), BlockId::AIR);
            assert!(f.world.inner().chunk(emptied).is_some());
        }
    }

    #[test]
    fn writes_to_columns_not_loaded_are_refused_whole() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        let early = WorldPos::new(1000, 0, 0);
        // Without a stream everywhere is loaded.
        assert!(f.world.is_loaded(early));
        f.world.set_block(early, grass).unwrap();

        // The first request removes what was written before it.
        f.stream(stone, around(0, 0, 2, [0, 0]));
        assert_eq!(f.world.inner().chunks().count(), 0);
        let near = block_of(0, 0, 0);
        assert!(!f.world.is_loaded(near), "not arrived yet");
        assert_eq!(
            f.world.set_block(near, grass),
            Err(EditError::NotLoaded(near))
        );

        f.world.finish_loading();
        assert!(f.world.is_loaded(near));
        let far = block_of(20, 0, 0);
        let version = f.world.inner().version();
        assert_eq!(
            f.world.set_blocks(&[(near, grass), (far, grass)]),
            Err(EditError::NotLoaded(far))
        );
        assert_eq!(f.world.inner().version(), version, "nothing written");
        assert_eq!(f.world.block(near), stone);
        // The first entry that is wrong gives the error.
        let foreign = foreign_block();
        assert_eq!(
            f.world.set_blocks(&[(near, foreign), (far, grass)]),
            Err(EditError::UnknownBlock(foreign))
        );
        assert_eq!(
            f.world.set_blocks(&[(far, grass), (near, foreign)]),
            Err(EditError::NotLoaded(far))
        );
    }

    /// The fifth id of a larger registry, which names nothing in [`blocks`].
    fn foreign_block() -> BlockId {
        let mut builder = RegistryBuilder::new();
        ["a:a", "a:b", "a:c", "a:d"].map(|name| {
            let properties = BlockProperties {
                color: [0.0; 3],
                opaque: true,
                textures: None,
            };
            builder.register(name, properties).expect("a new name")
        })[3]
    }

    #[test]
    fn a_new_revision_replaces_everything_edits_included() {
        let mut f = Fixture::new();
        let [grass, dirt, stone] = f.ids;
        // Edits kept of a column that left.
        f.load(stone, around(20, 0, 3, [0, 1]));
        let kept = block_of(20, 0, 0);
        f.world.set_block(kept, grass).unwrap();
        // Half loaded, with columns in flight, and edited.
        f.stream(stone, around(0, 0, 3, [0, 1]));
        for _ in 0..10 {
            f.jobs.run_one();
        }
        f.tick(|_| ());
        let near = block_of(0, 0, 0);
        let above = block_of(0, 4, 0);
        f.world
            .set_blocks(&[(near, grass), (above, grass)])
            .unwrap();
        assert!(!f.world.streaming().generating.is_empty());

        f.load(dirt, around(0, 0, 3, [0, 1]));
        assert_eq!(f.loaded(), disk(0, 0, 4));
        for (pos, chunk) in f.world.inner().chunks() {
            assert!(chunk.blocks().all(|(_, id)| id == dirt), "{pos:?}");
        }
        assert_eq!(f.chunk_positions().len(), disk(0, 0, 4).len() * 2);
        assert_eq!(f.world.block(above), BlockId::AIR);
        f.load(dirt, around(20, 0, 3, [0, 1]));
        assert_eq!(f.world.block(kept), dirt, "the kept edit went too");

        // Other layers are another revision: what is outside them goes.
        f.load(dirt, around(20, 0, 3, [1, 1]));
        assert!(f.chunk_positions().iter().all(|p| p.y() == 1));
        assert_eq!(f.chunk_positions().len(), disk(20, 0, 4).len());
    }

    #[test]
    fn a_stale_column_stays_until_replaced_and_leaves_beyond_the_loaded_ring() {
        let mut f = Fixture::new();
        let [_, dirt, stone] = f.ids;
        f.load(stone, around(0, 0, 2, [0, 0]));
        // New definition, one column over, and no job run.
        f.stream(dirt, around(1, 0, 2, [0, 0]));
        assert_eq!(f.world.block(block_of(0, 0, 0)), stone);
        // (-3, 0) is 4 from the centre: inside radius + 2, but stale, and
        // nothing would replace it.
        assert!(!f.world.is_loaded(block_of(-3, 0, 0)));
        assert!(f.world.is_loaded(block_of(-2, 0, 0)));
    }

    #[test]
    fn edits_of_a_stale_column_leave_with_it() {
        let mut f = Fixture::new();
        let [grass, dirt, stone] = f.ids;
        let area = around(0, 0, 2, [0, 0]);
        f.load(stone, area);
        let edge = block_of(-3, 0, 0);
        f.world.set_block(edge, grass).unwrap();
        // One column over: (-3, 0) is stale and beyond radius + 1.
        f.stream(dirt, around(1, 0, 2, [0, 0]));
        assert!(!f.world.is_loaded(edge));

        f.load(dirt, area);
        assert_eq!(f.world.block(edge), dirt);
    }

    #[test]
    fn a_result_made_for_other_layers_is_dropped() {
        let mut f = Fixture::new();
        let [_, _, stone] = f.ids;
        f.stream(stone, around(0, 0, 2, [0, 1]));
        while f.jobs.run_one() {}
        // Not through `tick`, which would take the results before the request.
        f.world
            .stream(&solid(stone), &around(0, 0, 2, [1, 1]))
            .expect("valid");
        f.tick(|_| ());
        assert!(f.loaded().is_empty());
        assert!(f.chunk_positions().is_empty());
    }

    #[test]
    fn a_new_revision_every_tick_still_changes_the_centre() {
        let mut f = Fixture::new();
        let ids = f.ids;
        let centre = block_of(0, 0, 0);
        let mut seen = Vec::new();
        for tick in 0..200 {
            // Three definitions in turn, so that a job every 32 ticks does not
            // always see the same one.
            f.stream(ids[tick % 3], around(0, 0, 4, [0, 0]));
            // One job a tick: with 32 in flight, a job takes about 32 ticks.
            f.jobs.run_one();
            let block = f.world.block(centre);
            if seen.last() != Some(&block) {
                seen.push(block);
            }
        }
        // Air until it first arrives, then one definition after the other.
        assert!(seen.len() > 3, "{seen:?}");
    }

    #[test]
    fn requests_over_the_limits_are_refused_and_the_stream_stays() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        f.load(stone, around(0, 0, 1, [0, 0]));
        let mut ask =
            |def: WorldGenDef, radius, layers| f.world.stream(&def, &around(5, 5, radius, layers));
        for (radius, layers) in [
            (62, [0, 0]),
            (0, [0, 655]),
            (u32::MAX, [i64::MIN, i64::MAX]),
        ] {
            assert_eq!(
                ask(solid(stone), radius, layers),
                Err(StreamError::TooManyChunks),
                "{radius} {layers:?}"
            );
        }
        let foreign = foreign_block();
        for field in 0..3 {
            let mut def = solid(stone);
            let terrain = &mut def.terrain;
            *[&mut terrain.surface, &mut terrain.soil, &mut terrain.rock][field] = foreign;
            assert_eq!(ask(def, 1, [0, 0]), Err(StreamError::UnknownBlock(foreign)));
        }
        f.tick(|_| ());
        assert_eq!(f.loaded(), disk(0, 0, 2));

        // 127² and 25 × 655 chunks are the most.
        for (radius, layers) in [(61, [0, 0]), (0, [654, 0])] {
            let area = around(0, 0, radius, layers);
            assert_eq!(f.world.stream(&solid(stone), &area), Ok(()));
        }
    }

    #[test]
    fn a_jump_across_the_world_unloads_the_old_columns() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        let at = |x| StreamArea {
            center: WorldPos::new(x, 0, 0),
            radius: 1,
            layers: [0, 0],
        };
        // Nearly 2^59 chunks apart, so the square of the distance passes `i64`.
        f.load(stone, at(i64::MIN));
        f.load(stone, at(i64::MAX));
        // The half of the disk of radius 2 that exists.
        let expected: Vec<ColumnPos> = disk(0, 0, 2)
            .into_iter()
            .filter(|c| c.x() <= 0)
            .map(|c| column(ChunkPos::MAX + c.x(), c.z()))
            .collect();
        assert_eq!(f.loaded(), expected);
        assert!(f.chunk_positions().iter().all(|p| p.x() > 0));
    }

    #[test]
    fn repeating_a_request_is_the_same_revision() {
        let mut f = Fixture::new();
        let [_, dirt, stone] = f.ids;
        // A NaN is clamped to the minimum, so it compares equal to itself; so
        // are the layers in either order.
        let mut def = solid(stone);
        def.terrain.amplitude = f32::NAN;
        f.world.stream(&def, &around(0, 0, 1, [0, 1])).unwrap();
        f.world.stream(&def, &around(0, 0, 1, [1, 0])).unwrap();
        let revision = |f: &Fixture| f.world.streaming().request.as_ref().unwrap().revision;
        assert_eq!(revision(&f), 1);
        // A, B, A are three.
        f.stream(dirt, around(0, 0, 1, [0, 1]));
        f.world.stream(&def, &around(0, 0, 1, [0, 1])).unwrap();
        assert_eq!(revision(&f), 3);
    }

    #[test]
    fn the_stream_stops_at_the_edge_of_the_world() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        let area = StreamArea {
            center: WorldPos::new(i64::MAX, 0, i64::MIN),
            radius: 2,
            layers: [i64::MAX, ChunkPos::MAX],
        };
        f.load(stone, area);
        let (min, max) = (ChunkPos::MIN, ChunkPos::MAX);
        // The quarter of the disk of radius 3 that exists.
        let expected: Vec<ColumnPos> = disk(0, 0, 3)
            .into_iter()
            .filter(|c| c.x() <= 0 && c.z() >= 0)
            .map(|c| column(max + c.x(), min + c.z()))
            .collect();
        assert_eq!(f.loaded(), expected);
        assert!(f.chunk_positions().iter().all(|p| p.y() == max));
        assert!(f.world.is_loaded(area.center));
    }

    #[test]
    fn a_long_flight_holds_the_loaded_columns_and_the_kept_edits() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        f.load(stone, around(0, 0, 3, [0, 1]));
        f.world.set_block(block_of(0, 0, 0), grass).unwrap();
        for x in 0..60 {
            f.stream(stone, around(x, x / 3, 3, [0, 1]));
            for _ in 0..12 {
                f.jobs.run_one();
            }
        }
        f.world.finish_loading();
        let loaded = f.loaded();
        assert!(loaded.len() <= disk(0, 0, 5).len());
        let chunks = f.chunk_positions();
        assert!(chunks.iter().all(|p| loaded.contains(&p.column())));
        assert_eq!(chunks.len(), loaded.len() * 2);
        let streaming = f.world.streaming();
        let kept: Vec<(ColumnPos, usize)> = streaming
            .kept
            .iter()
            .map(|(&c, chunks)| (c, chunks.len()))
            .collect();
        assert_eq!(kept, [(column(0, 0), 1)]);
        assert!(streaming.generating.is_empty());
    }

    /// Streams hills around a point that moves one chunk a tick.
    #[derive(Debug, Default)]
    struct Hills {
        blocks: Vec<BlockId>,
    }

    impl Game for Hills {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            for name in ["test:grass", "test:dirt", "test:stone"] {
                self.blocks.push(setup.block(&crate::BlockDef::new(name))?);
            }
            Ok(())
        }

        fn tick(&mut self, input: &TickInput, world: &mut World) {
            let mut def = solid(self.blocks[2]);
            def.terrain.surface = self.blocks[0];
            def.terrain.soil = self.blocks[1];
            def.terrain.base_height = 40.0;
            def.terrain.amplitude = 30.0;
            def.terrain.octaves = 3;
            let x = i64::try_from(input.tick.0.min(3)).expect("small");
            world.stream(&def, &around(x, 0, 2, [0, 2])).expect("valid");
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn threads_and_inline_jobs_give_the_same_blocks() {
        let mut threaded = Runner::new(Hills::default(), TickRate::DEFAULT).unwrap();
        let mut inline =
            Runner::with_jobs(Hills::default(), TickRate::DEFAULT, Jobs::inline()).unwrap();
        for runner in [&mut threaded, &mut inline] {
            for _ in 0..5 {
                runner.step();
                runner.run_jobs(Duration::from_millis(1));
            }
            runner.finish_loading();
        }
        // Which columns beyond radius + 1 stayed depends on when each arrived,
        // so the comparison is over the ones every run has.
        for c in disk(3, 0, 3) {
            for y in 0..3 {
                let pos = chunk_pos(c, y);
                let [a, b] = [&threaded, &inline].map(|r| {
                    assert!(r.world().is_loaded(pos.origin()), "{pos:?}");
                    r.world().inner().chunk(pos)
                });
                assert_eq!(a.is_some(), b.is_some(), "{pos:?}");
                if let (Some(a), Some(b)) = (a, b) {
                    assert!(a.blocks().eq(b.blocks()), "{pos:?}");
                }
            }
        }
    }

    #[test]
    fn a_column_arrives_at_the_start_of_a_tick() {
        /// Records how many ticks found the origin's column loaded.
        #[derive(Debug, Default)]
        struct Watch {
            hills: Hills,
            loaded: Vec<bool>,
        }

        impl Game for Watch {
            fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
                self.hills.init(setup)
            }

            fn tick(&mut self, input: &TickInput, world: &mut World) {
                self.loaded.push(world.is_loaded(WorldPos::new(0, 0, 0)));
                self.hills.tick(input, world);
            }

            fn present(&self, _: &PresentInput, _: &mut Frame) {}
        }

        let mut runner =
            Runner::with_jobs(Watch::default(), TickRate::DEFAULT, Jobs::inline()).unwrap();
        runner.step();
        runner.step();
        assert_eq!(runner.world().chunks_generated(), 0, "no job has run");
        runner.run_jobs(Duration::MAX);
        assert_eq!(runner.world().chunks_generated(), 0, "not taken yet");
        runner.step();
        // Without a stream everywhere is loaded, as on the first tick.
        assert_eq!(runner.simulation().game().loaded, [true, false, true]);
    }
}
