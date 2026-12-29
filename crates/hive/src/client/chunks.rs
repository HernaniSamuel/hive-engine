//! The world's chunks as the renderer's geometry: [`ChunkCache`].
//!
//! The renderer keeps each chunk's geometry on the GPU and uploads it only when
//! the chunk's version changes (`hive_render::SceneChunk`). This cache is the
//! other half of that promise: it turns a chunk into cubes or a mesh once per
//! version, not once per frame, and hands the renderer the same geometry under
//! the same version until the world changes the chunk (ADR 0013). One cache
//! serves every [`ChunkDrawing`], so that the mode can change while the
//! program runs; in a large world ([`is_large`]) and a streamed one it builds
//! what [`ChunkDrawing::in_large_world`] says of the mode asked for.
//!
//! A world that streams ([`WorldState::stream`](crate::WorldState::stream)) is meshed
//! another way, by jobs ([`streamed`]), except that the chunks a write of the
//! game's put out of date are meshed on the frame's thread, a few a frame (ADR
//! 0023), and more are drawn in one frame once jobs have meshed them all
//! ([`swap`], ADR 0046). Everything else is built in place, on the frame's thread.

mod entries;
mod streamed;
mod swap;

use std::mem;
use std::sync::Arc;
use std::time::Duration;

use hive_diagnostics::{Metrics, Stopwatch};
use hive_jobs::Jobs;
use hive_mesh::{BlockTable, ChunkMesh, ChunkView, Face, MESH, MESH_CHUNKS, MeshQuad, Mesher};
use hive_render::{ChunkGeometry, CubeInstance, SceneChunk};
use hive_world::{BlockId, BlockRegistry, Chunk, ChunkPos, World};

use self::entries::Entries;
use self::streamed::Streamed;
use super::drawing::{ChunkDrawing, ChunkSettings, is_large};
use super::panel::{CHUNKS, MEMORY_BLOCKS_KIB, MEMORY_MESHES_KIB};
use crate::CHUNK_SIZE;

/// How long a frame of the window goes on looking at what streaming changed,
/// once it has looked at its share (ADR 0044's 1 ms).
pub(super) const CHANGE_TIME_PER_FRAME: Duration = Duration::from_millis(1);

/// The versions a chunk was built from: its own, and for each of its six
/// neighbours, in the order of [`Face::ALL`], that of the border which touches
/// it (`Chunk::border_version`, ADR 0023), all a mesh reads of a neighbour. A
/// missing neighbour is 0. So is a border that was only ever air: the mesh is
/// the same as with no neighbour. Any other change to a border, a neighbour
/// appearing or disappearing included, is a difference, since versions are
/// never reused (`hive-world`'s `World` docs).
type SeenVersions = [u64; 7];

/// What a chunk was built into: cubes or a mesh. Holding one at a time frees
/// the other's memory (a chunk of cubes is a megabyte) when the mode changes.
#[derive(Debug)]
enum Geometry {
    Cubes(Vec<CubeInstance>),
    Mesh(ChunkMesh),
}

impl Geometry {
    /// Replaces the cubes with those of `chunk` (at `pos`). The allocation of
    /// the cubes already here is kept, so a chunk that is edited again and again
    /// allocates once; a mesh here is dropped.
    fn fill_cubes(&mut self, pos: ChunkPos, chunk: &Chunk, table: &BlockTable) {
        let mut cubes = match mem::replace(self, Self::Cubes(Vec::new())) {
            Self::Cubes(cubes) => cubes,
            Self::Mesh(_) => Vec::new(),
        };
        cubes.clear();
        cubes.extend(
            chunk
                .blocks()
                .filter(|&(_, id)| id != BlockId::AIR)
                .map(|(local, id)| {
                    let block = pos.block(local);
                    let [r, g, b] = table.color(id);
                    CubeInstance {
                        // The block's middle: a block spans [x, x + 1). An
                        // `f32` is exact only up to 2^24; rendering far from
                        // the origin waits for the ADR that ADR 0010 names.
                        center: [
                            block.x as f32 + 0.5,
                            block.y as f32 + 0.5,
                            block.z as f32 + 0.5,
                        ],
                        size: 1.0,
                        color: [r, g, b],
                        textures: Face::ALL.map(|face| table.texture(id, face)),
                    }
                }),
        );
        *self = Self::Cubes(cubes);
    }

    /// The bytes the geometry's vectors have allocated, used or not.
    fn heap_bytes(&self) -> usize {
        match self {
            Self::Cubes(cubes) => cubes.capacity() * size_of::<CubeInstance>(),
            Self::Mesh(mesh) => mesh.quads.capacity() * size_of::<MeshQuad>(),
        }
    }

    /// Whether there is nothing to draw.
    fn is_empty(&self) -> bool {
        match self {
            Self::Cubes(cubes) => cubes.is_empty(),
            Self::Mesh(mesh) => mesh.is_empty(),
        }
    }

    /// Replaces the mesh with what `mesher` makes of `view`, in the allocations
    /// of the mesh already here; cubes here are dropped.
    fn fill_mesh(&mut self, mesher: &dyn Mesher, view: &ChunkView<'_>) {
        let mut mesh = match mem::replace(self, Self::Mesh(ChunkMesh::new())) {
            Self::Mesh(mesh) => mesh,
            Self::Cubes(_) => ChunkMesh::new(),
        };
        mesher.mesh(view, &mut mesh);
        *self = Self::Mesh(mesh);
    }
}

/// One chunk's geometry and what it was built from.
#[derive(Debug)]
struct Entry {
    /// The mode the geometry was built for.
    drawing: ChunkDrawing,
    /// The versions of the chunk and its neighbours that the geometry shows.
    seen: SeenVersions,
    /// The cache's `look` when the geometry was built.
    look: u64,
    /// The version handed to the renderer: from the cache's counter, not the
    /// world's.
    version: u64,
    geometry: Geometry,
}

/// A cache of the geometry of every chunk of a [`World`], in the mode the
/// settings ask for (as [`ChunkDrawing::in_large_world`] has it in a large or
/// streamed world), each
/// chunk rebuilt only when it has to be.
///
/// Each frame the app calls [`update`](Self::update) with the world and the
/// settings, and then [`scene_chunks`](Self::scene_chunks) for the renderer.
/// Chunks are kept in [`ChunkPos`] order, so what the renderer is given does not
/// depend on anything but the world (ADR 0004).
///
/// It holds the [`BlockTable`] of the world's registry, and makes it again when
/// a reload replaced the registry (ADR 0036). If a block it already had then
/// looks different, every geometry is built again: at once for a world built in
/// place, and by jobs for a streamed one, nearest first, the old meshes drawn
/// until theirs arrive. A cache is made for one world.
#[derive(Debug)]
pub(super) struct ChunkCache {
    entries: Entries,
    /// Shared with the meshing jobs.
    table: Arc<BlockTable>,
    /// The world's registry number that `table` was made at.
    registry_number: u64,
    /// Grows when a reload changes how a block of `table` looks: geometry of an
    /// older one is out of date.
    look: u64,
    /// The last version handed out. The renderer compares versions for
    /// equality and trusts that an origin and a version mean one geometry, so
    /// every build takes the next value, whichever chunk it is for (a chunk
    /// rebuilt in place by `remesh every frame` still gets a new one).
    last_version: u64,
    /// What is being meshed by jobs, for a world that streams.
    streamed: Streamed,
    /// How long [`update`](Self::update) goes on looking at what streaming
    /// changed once it has read its share; `None`, the default, reads all of
    /// it and no clock, so that a picture does not depend on the machine.
    change_time: Option<Duration>,
}

impl ChunkCache {
    /// An empty cache for a world whose blocks are those of `registry`, which
    /// meshes a streamed world on `jobs`.
    pub(super) fn new(registry: &BlockRegistry, jobs: &Jobs) -> Self {
        Self {
            entries: Entries::default(),
            table: Arc::new(BlockTable::new(registry)),
            registry_number: 0,
            look: 0,
            last_version: 0,
            streamed: Streamed::new(jobs),
            change_time: None,
        }
    }

    /// Has [`update`](Self::update) spread what streaming changes over frames:
    /// each reads a share of it, and goes on until `time` has passed (ADR
    /// 0044). For a window, which has a next frame.
    pub(super) fn limit_change_time(&mut self, time: Duration) {
        self.change_time = Some(time);
    }

    /// Makes the table again if `world`'s registry was replaced since it was
    /// made, and, if a block it held looks different now, has everything built
    /// again.
    fn follow_registry(&mut self, world: &crate::WorldState) {
        let number = world.registry_number();
        if number == self.registry_number {
            return;
        }
        let table = BlockTable::new(world.inner().registry());
        if !self.table.draws_alike_in(&table) {
            self.look += 1;
            self.streamed.look_at_everything();
        }
        self.table = Arc::new(table);
        self.registry_number = number;
    }

    /// Whether the geometry held for the chunk at `pos`, up to date or not,
    /// has anything to draw; `None` if none is held.
    pub(super) fn has_something_to_draw(&self, pos: ChunkPos) -> Option<bool> {
        self.entries
            .get(&pos)
            .map(|entry| !entry.geometry.is_empty())
    }

    /// Sets the gauges `memory.blocks_kib` and `memory.meshes_kib`, from the
    /// sums that the world and the entries keep.
    fn record_memory(&self, world: &World, metrics: &mut Metrics) {
        let blocks = world.heap_bytes();
        let meshes = self.entries.heap_bytes();
        metrics.gauge(MEMORY_BLOCKS_KIB, blocks.div_ceil(1024) as u64);
        metrics.gauge(MEMORY_MESHES_KIB, meshes.div_ceil(1024) as u64);
    }

    /// The frame's share of bringing the cache up to `world`, and how many
    /// chunks it built: [`update_in_place`](Self::update_in_place) for a world
    /// that does not stream, and for one that does, a pass over the meshing
    /// jobs ([`streamed`]), of which `settings` chooses only the mesher.
    ///
    /// Records `chunks`, the time of the call, besides what each way records,
    /// and both ways set `memory.blocks_kib` and `memory.meshes_kib`.
    pub(super) fn update(
        &mut self,
        world: &crate::WorldState,
        settings: ChunkSettings,
        metrics: &mut Metrics,
    ) -> usize {
        self.follow_registry(world);
        let stopwatch = Stopwatch::start();
        let built = match world.stream_center() {
            Some(center) => {
                self.follow_drawing(settings.drawing);
                self.update_streamed(world, center, streamed::UPLOAD_BYTES_PER_FRAME, metrics)
            }
            None => self.update_in_place(world.inner(), settings, metrics),
        };
        metrics.record(CHUNKS, stopwatch.elapsed());
        built
    }

    /// Brings the whole cache up to `world`, waiting for the jobs of a streamed
    /// one, and says how many chunks it built. For a picture, which has no
    /// next frame: [`update`](Self::update) is what the window calls.
    pub(super) fn finish(
        &mut self,
        world: &crate::WorldState,
        settings: ChunkSettings,
        metrics: &mut Metrics,
    ) -> usize {
        let Some(center) = world.stream_center() else {
            return self.update(world, settings, metrics);
        };
        self.follow_registry(world);
        self.follow_drawing(settings.drawing);
        let stopwatch = Stopwatch::start();
        let built = self.finish_streamed(world, center, metrics);
        metrics.record(CHUNKS, stopwatch.elapsed());
        built
    }

    /// Brings the cache up to `world` in the mode of `settings`, meshing on this
    /// thread, and says how many chunks it built. In a large world ([`is_large`]) the
    /// mode is [`ChunkDrawing::in_large_world`] of the one asked for;
    /// `settings` is not changed, so that one returns with a smaller world.
    ///
    /// A chunk is built when it is new to the cache, when its version differs
    /// from the one last built from, when the mode differs, when (in the mesh
    /// modes) the version of the border of a face neighbour that touches it
    /// differs, a neighbour appearing or disappearing with blocks there
    /// included (a mesh reads them; `cubes` does not), and in every
    /// frame with `settings.remesh_every_frame`. Chunks the world no longer has
    /// are dropped.
    ///
    /// Records `mesh.chunks` (a gauge, every call: how many chunks were built)
    /// and, in a call that built any, `mesh` (the time of the whole call). A
    /// call that built nothing records no time, as `sim` does for a frame with
    /// no tick, so the mean of `mesh` is the cost of a frame that meshes and
    /// not that cost spread over the frames that did not. Every call also sets
    /// the gauges `memory.blocks_kib` and `memory.meshes_kib`.
    ///
    /// A version is compared for equality, as the renderer does, so the cache
    /// is only right for one world at a time: a different world may reuse a
    /// version for other blocks.
    fn update_in_place(
        &mut self,
        world: &World,
        settings: ChunkSettings,
        metrics: &mut Metrics,
    ) -> usize {
        let stopwatch = Stopwatch::start();
        let drawing = if is_large(world) {
            settings.drawing.in_large_world()
        } else {
            settings.drawing
        };
        let mesher = drawing.mesher();
        let mut rebuilt = 0;
        for (pos, chunk) in world.chunks() {
            // The view's six neighbour lookups are what tell their versions,
            // so it is made for every chunk every frame in the mesh modes: fine
            // for the small worlds built in place, and why a streamed one is
            // not.
            let view = mesher.and_then(|_| ChunkView::new(world, &self.table, pos));
            let seen = seen_versions(chunk, view.as_ref());
            let current = self.entries.get(&pos).is_some_and(|entry| {
                entry.drawing == drawing && entry.seen == seen && entry.look == self.look
            });
            if current && !settings.remesh_every_frame {
                continue;
            }

            self.last_version += 1;
            let new = || Entry {
                drawing,
                seen,
                look: self.look,
                version: 0,
                geometry: Geometry::Cubes(Vec::new()),
            };
            self.entries.change(pos, new, |entry| {
                // Another drawing starts from an empty mesh, so that the old
                // one's memory goes.
                if entry.drawing != drawing {
                    entry.geometry = Geometry::Mesh(ChunkMesh::new());
                }
                entry.drawing = drawing;
                entry.seen = seen;
                entry.look = self.look;
                entry.version = self.last_version;
                match (mesher, &view) {
                    (Some(mesher), Some(view)) => entry.geometry.fill_mesh(mesher, view),
                    (None, _) => entry.geometry.fill_cubes(pos, chunk, &self.table),
                    // `pos` is one of the world's own chunks, so its view exists.
                    (Some(_), None) => unreachable!("the world has the chunk it just listed"),
                }
            });
            rebuilt += 1;
        }
        // Every chunk of the world is cached now: what else is kept is gone
        // from the world.
        self.entries.retain(|pos| world.chunk(pos).is_some());

        metrics.gauge(MESH_CHUNKS, rebuilt as u64);
        if rebuilt > 0 {
            metrics.record(MESH, stopwatch.elapsed());
        }
        self.record_memory(world, metrics);
        rebuilt
    }

    /// The cached chunks as the renderer takes them, in [`ChunkPos`] order.
    /// In a streamed world those with an empty mesh are left out: thousands of
    /// chunks, with nothing to draw or to upload, nor borders to show.
    ///
    /// One small allocation per call: the slice borrows the geometry, so it
    /// cannot outlive the frame to be reused.
    pub(super) fn scene_chunks(&self) -> Vec<SceneChunk<'_>> {
        let streaming = self.is_streaming();
        self.entries
            .iter()
            .filter(|(_, entry)| !(streaming && entry.geometry.is_empty()))
            .map(|(pos, entry)| {
                let origin = pos.origin();
                SceneChunk {
                    origin: [origin.x, origin.y, origin.z],
                    size: CHUNK_SIZE.unsigned_abs(),
                    version: entry.version,
                    geometry: match &entry.geometry {
                        Geometry::Cubes(cubes) => ChunkGeometry::Cubes(cubes),
                        Geometry::Mesh(mesh) => ChunkGeometry::Mesh(mesh),
                    },
                }
            })
            .collect()
    }
}

/// The versions `chunk` is built from: its own, and its neighbours' facing
/// borders' when there is a `view` (the mesh modes); 0 for a neighbour that is
/// missing and for all six in `cubes`, which reads none.
fn seen_versions(chunk: &Chunk, view: Option<&ChunkView<'_>>) -> SeenVersions {
    let mut seen = [0; 7];
    seen[0] = chunk.version();
    if let Some(view) = view {
        for (slot, face) in seen[1..].iter_mut().zip(Face::ALL) {
            *slot = view
                .neighbour(face)
                .map_or(0, |neighbour| neighbour.border_version(face.opposite()));
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;
    use hive_diagnostics::Instant;
    use hive_mesh::{BinaryGreedyMesher, CullingMesher, FaceLook, NO_TEXTURE, NaiveMesher};
    use hive_world::{BlockProperties, BlockTextures, ChunkBlocks, RegistryBuilder, WorldPos};

    const MODES: [ChunkDrawing; 4] = [
        ChunkDrawing::Cubes,
        ChunkDrawing::NaiveMesh,
        ChunkDrawing::CullingMesh,
        ChunkDrawing::GreedyMesh,
    ];
    const MESH_MODES: [ChunkDrawing; 3] = [
        ChunkDrawing::NaiveMesh,
        ChunkDrawing::CullingMesh,
        ChunkDrawing::GreedyMesh,
    ];

    #[test]
    fn a_reload_rebuilds_a_world_in_place_only_when_a_look_changes() {
        let registry = |red: f32, extra: bool| {
            let mut builder = RegistryBuilder::new();
            let names = [("test:red", red)]
                .into_iter()
                .chain(extra.then_some(("test:new", 0.5)));
            for (name, color) in names {
                let properties = BlockProperties {
                    color: [color; 3],
                    opaque: true,
                    textures: None,
                };
                builder.register(name, properties).unwrap();
            }
            builder.build()
        };
        let jobs = Jobs::inline();
        let first = registry(1.0, false);
        let red = crate::convert::api_block(first.id("test:red").unwrap());
        let mut cache = ChunkCache::new(&first, &jobs);
        let mut world = crate::WorldState::new(first, &jobs);
        world.set_block(crate::WorldPos::new(0, 0, 0), red).unwrap();
        let mut metrics = Metrics::new();
        for drawing in MODES {
            let settings = ChunkSettings {
                drawing,
                ..ChunkSettings::default()
            };
            assert_eq!(cache.update(&world, settings, &mut metrics), 1);
            world.reload(registry(1.0, true), 0);
            assert_eq!(cache.update(&world, settings, &mut metrics), 0);
            world.reload(registry(0.25, true), 0);
            assert_eq!(cache.update(&world, settings, &mut metrics), 1);
            assert_eq!(cache.update(&world, settings, &mut metrics), 0);
            world.reload(registry(1.0, true), 0);
        }
    }

    fn builder() -> RegistryBuilder {
        let mut builder = RegistryBuilder::new();
        builder
            .register(
                "test:red",
                BlockProperties {
                    color: [1.0, 0.25, 0.5],
                    opaque: true,
                    textures: None,
                },
            )
            .unwrap();
        builder
            .register(
                "test:blue",
                BlockProperties {
                    color: [0.0, 0.5, 1.0],
                    opaque: true,
                    textures: None,
                },
            )
            .unwrap();
        builder
    }

    fn world() -> (World, BlockId, BlockId) {
        let registry = builder().build();
        let red = registry.id("test:red").unwrap();
        let blue = registry.id("test:blue").unwrap();
        (World::new(registry), red, blue)
    }

    fn at(x: i64, y: i64, z: i64) -> WorldPos {
        WorldPos::new(x, y, z)
    }

    fn new_cache(world: &World) -> ChunkCache {
        ChunkCache::new(world.registry(), &Jobs::inline())
    }

    fn cubes_settings() -> ChunkSettings {
        ChunkSettings::drawing(ChunkDrawing::Cubes)
    }

    /// One call of `update` as one frame of metrics, and what it recorded:
    /// (chunks built, the `mesh.chunks` gauge, whether `mesh` was timed).
    fn frame(cache: &mut ChunkCache, world: &World, settings: ChunkSettings) -> (usize, u64, bool) {
        let mut metrics = Metrics::new();
        let rebuilt = cache.update_in_place(world, settings, &mut metrics);
        metrics.end_frame(Instant::now());
        let gauge = metrics
            .gauges()
            .find(|&(metric, _)| metric == MESH_CHUNKS)
            .expect("mesh.chunks is set in every call")
            .1
            .last;
        (rebuilt, gauge, metrics.timing(MESH).is_some())
    }

    /// Builds in `drawing` and returns how many chunks were built.
    fn update(cache: &mut ChunkCache, world: &World, drawing: ChunkDrawing) -> usize {
        frame(cache, world, ChunkSettings::drawing(drawing)).0
    }

    /// The cubes of a chunk the cache handed out.
    fn cubes<'a>(chunk: &SceneChunk<'a>) -> &'a [CubeInstance] {
        match chunk.geometry {
            ChunkGeometry::Cubes(cubes) => cubes,
            ChunkGeometry::Mesh(_) => panic!("this chunk is a mesh"),
        }
    }

    /// The mesh of a chunk the cache handed out.
    fn mesh<'a>(chunk: &SceneChunk<'a>) -> &'a ChunkMesh {
        match chunk.geometry {
            ChunkGeometry::Mesh(mesh) => mesh,
            ChunkGeometry::Cubes(_) => panic!("this chunk is cubes"),
        }
    }

    fn versions(cache: &ChunkCache) -> Vec<u64> {
        cache.scene_chunks().iter().map(|c| c.version).collect()
    }

    #[test]
    fn a_chunk_becomes_one_instance_per_non_air_block_centred_in_its_block() {
        let (mut world, red, blue) = world();
        world
            .set_blocks(&[
                (at(0, 0, 0), red),
                (at(3, 4, 5), blue),
                (at(31, 31, 31), red),
            ])
            .unwrap();
        let mut cache = new_cache(&world);
        assert_eq!(update(&mut cache, &world, ChunkDrawing::Cubes), 1);

        // The colors as they are drawn (ADR 0042).
        let [red_drawn, blue_drawn] = [[1.0, 0.25, 0.5], [0.0, 0.5, 1.0]]
            .map(|color| FaceLook::new(color, NO_TEXTURE).color());
        let chunks = cache.scene_chunks();
        assert_eq!(chunks.len(), 1);
        assert_eq!((chunks[0].origin, chunks[0].size), ([0, 0, 0], 32));
        // Storage order: x fastest, then z, then y.
        assert_eq!(
            cubes(&chunks[0]),
            [
                CubeInstance {
                    center: [0.5, 0.5, 0.5],
                    size: 1.0,
                    color: red_drawn,
                    textures: [NO_TEXTURE; 6],
                },
                CubeInstance {
                    center: [3.5, 4.5, 5.5],
                    size: 1.0,
                    color: blue_drawn,
                    textures: [NO_TEXTURE; 6],
                },
                CubeInstance {
                    center: [31.5, 31.5, 31.5],
                    size: 1.0,
                    color: red_drawn,
                    textures: [NO_TEXTURE; 6],
                },
            ]
        );
    }

    /// The gauges `memory.blocks_kib` and `memory.meshes_kib` of one update.
    fn memory(cache: &mut ChunkCache, world: &World, drawing: ChunkDrawing) -> (u64, u64) {
        let mut metrics = Metrics::new();
        cache.update_in_place(world, ChunkSettings::drawing(drawing), &mut metrics);
        metrics.end_frame(Instant::now());
        let gauge = |wanted| {
            metrics
                .gauges()
                .find(|&(metric, _)| metric == wanted)
                .expect("set in every call")
                .1
                .last
        };
        (gauge(MEMORY_BLOCKS_KIB), gauge(MEMORY_MESHES_KIB))
    }

    /// What the cache's geometry takes, by its own vectors.
    fn meshes_kib(cache: &ChunkCache) -> u64 {
        let bytes: usize = cache
            .scene_chunks()
            .iter()
            .map(|chunk| match chunk.geometry {
                ChunkGeometry::Mesh(_) => {
                    let mesh = mesh(chunk);
                    mesh.quads.capacity() * 8
                }
                ChunkGeometry::Cubes(_) => unreachable!("drawn as meshes"),
            })
            .sum();
        bytes.div_ceil(1024) as u64
    }

    #[test]
    fn the_memory_gauges_follow_a_chunk_edited_replaced_and_removed() {
        let (mut world, red, _) = world();
        let mut cache = new_cache(&world);
        let drawing = ChunkDrawing::CullingMesh;
        assert_eq!(memory(&mut cache, &world, drawing), (0, 0));

        // Two chunks of one block each: an array each, 64 KiB.
        world
            .set_blocks(&[(at(0, 0, 0), red), (at(32, 0, 0), red)])
            .unwrap();
        let (blocks, one_block_each) = memory(&mut cache, &world, drawing);
        assert_eq!(blocks, 128);
        assert_eq!(one_block_each, meshes_kib(&cache));
        assert!(one_block_each > 0);

        // Edited: more faces, in the same array.
        for x in 1..16 {
            world.set_block(at(x * 2, 0, 0), red).unwrap();
        }
        let (blocks, edited) = memory(&mut cache, &world, drawing);
        assert_eq!(blocks, 128);
        assert_eq!(edited, meshes_kib(&cache));
        assert!(edited > one_block_each);

        // Replaced by a chunk of one block: no array.
        let mut solid = ChunkBlocks::new();
        solid.fill(red);
        let first = ChunkPos::new(0, 0, 0).unwrap();
        world.replace_chunk(first, &solid).unwrap();
        let (blocks, replaced) = memory(&mut cache, &world, drawing);
        assert_eq!(blocks, 64);
        assert_eq!(replaced, meshes_kib(&cache));

        world.remove_chunk(first).unwrap();
        world.remove_chunk(ChunkPos::new(1, 0, 0).unwrap()).unwrap();
        assert_eq!(memory(&mut cache, &world, drawing), (0, 0));
    }

    #[test]
    fn the_memory_of_cubes_is_that_of_their_instances() {
        let (mut world, red, _) = world();
        world.set_block(at(0, 0, 0), red).unwrap();
        let mut cache = new_cache(&world);
        let (_, kib) = memory(&mut cache, &world, ChunkDrawing::Cubes);
        let entry = cache.entries.values().next().unwrap();
        let Geometry::Cubes(cubes) = &entry.geometry else {
            panic!("drawn as cubes");
        };
        assert!(cubes.capacity() > 0);
        let bytes = cubes.capacity() * size_of::<CubeInstance>();
        assert_eq!(kib, bytes.div_ceil(1024) as u64);
    }

    #[test]
    fn a_cube_carries_the_texture_layer_of_each_face() {
        let mut builder = RegistryBuilder::new();
        let ids = ["a", "b", "c", "d", "e", "f"]
            .map(|name| builder.register_texture(&format!("test:{name}")).unwrap());
        let [neg_z, pos_z, neg_y, pos_y, neg_x, pos_x] = ids;
        let block = builder
            .register(
                "test:textured",
                BlockProperties {
                    color: [0.5; 3],
                    opaque: true,
                    textures: Some(BlockTextures {
                        pos_x,
                        neg_x,
                        pos_y,
                        neg_y,
                        pos_z,
                        neg_z,
                    }),
                },
            )
            .unwrap();
        let mut world = World::new(builder.build());
        world.set_block(at(0, 0, 0), block).unwrap();
        let mut cache = new_cache(&world);
        update(&mut cache, &world, ChunkDrawing::Cubes);
        // The layers are the declaration order, the faces in `Face::ALL`'s.
        assert_eq!(
            cubes(&cache.scene_chunks()[0])[0].textures,
            [5, 4, 3, 2, 1, 0]
        );
    }

    #[test]
    fn a_chunk_away_from_the_origin_has_its_blocks_in_world_coordinates() {
        let (mut world, red, _) = world();
        // Negative coordinates: chunk (-1, 0, 1), local (31, 0, 0).
        world.set_block(at(-1, 0, 32), red).unwrap();
        let mut cache = new_cache(&world);
        update(&mut cache, &world, ChunkDrawing::Cubes);
        let chunks = cache.scene_chunks();
        assert_eq!(chunks[0].origin, [-32, 0, 32]);
        assert_eq!(cubes(&chunks[0]).len(), 1);
        assert_eq!(
            cubes(&chunks[0])[0].center.map(f32::to_bits),
            [-0.5, 0.5, 32.5].map(f32::to_bits)
        );
        // A mesh is in chunk-local positions: the renderer adds the origin.
        update(&mut cache, &world, ChunkDrawing::CullingMesh);
        let chunks = cache.scene_chunks();
        assert_eq!(chunks[0].origin, [-32, 0, 32]);
        assert!(
            mesh(&chunks[0])
                .quads
                .iter()
                .flat_map(|quad| quad.corners())
                .all(|corner| corner.iter().all(|&c| c <= 32))
        );
    }

    #[test]
    fn a_mesh_chunk_is_what_the_mesher_makes_of_it() {
        let (mut world, red, blue) = world();
        // Two blocks in a row share a face; a third sits in the next chunk.
        world
            .set_blocks(&[(at(1, 2, 3), red), (at(2, 2, 3), blue), (at(32, 0, 0), red)])
            .unwrap();
        let table = BlockTable::new(world.registry());
        for (drawing, mesher) in [
            (ChunkDrawing::NaiveMesh, &NaiveMesher as &dyn Mesher),
            (ChunkDrawing::CullingMesh, &CullingMesher),
            (ChunkDrawing::GreedyMesh, &BinaryGreedyMesher),
        ] {
            let mut cache = new_cache(&world);
            update(&mut cache, &world, drawing);
            for chunk in cache.scene_chunks() {
                let pos = ChunkPos::new(chunk.origin[0] / 32, 0, 0).unwrap();
                let view = ChunkView::new(&world, &table, pos).unwrap();
                let mut expected = ChunkMesh::new();
                mesher.mesh(&view, &mut expected);
                assert_eq!(mesh(&chunk), &expected, "{drawing:?} at {:?}", chunk.origin);
            }
        }
        // The two modes differ here (the shared face), so the test cannot pass
        // with one mesher standing for the other.
        let mut cache = new_cache(&world);
        update(&mut cache, &world, ChunkDrawing::NaiveMesh);
        let naive = mesh(&cache.scene_chunks()[0]).quad_count();
        update(&mut cache, &world, ChunkDrawing::CullingMesh);
        let culled = mesh(&cache.scene_chunks()[0]).quad_count();
        assert_eq!((naive, culled), (12, 10));
    }

    #[test]
    fn an_unchanged_world_rebuilds_nothing_in_any_mode() {
        for drawing in MODES {
            let (mut world, red, _) = world();
            world.set_block(at(1, 2, 3), red).unwrap();
            let mut cache = new_cache(&world);
            assert_eq!(update(&mut cache, &world, drawing), 1, "{drawing:?}");
            let version = versions(&cache);
            assert_eq!(update(&mut cache, &world, drawing), 0, "{drawing:?}");
            assert_eq!(update(&mut cache, &world, drawing), 0, "{drawing:?}");
            // The same geometry under the same version.
            assert_eq!(versions(&cache), version, "{drawing:?}");
        }
    }

    #[test]
    fn a_changed_version_rebuilds_only_the_chunk_that_changed() {
        for drawing in MODES {
            let (mut world, red, blue) = world();
            // Two chunks that are not neighbours, so only one is stale.
            world
                .set_blocks(&[(at(1, 2, 3), red), (at(96, 0, 0), red)])
                .unwrap();
            let mut cache = new_cache(&world);
            assert_eq!(update(&mut cache, &world, drawing), 2);
            let before = versions(&cache);

            world.set_block(at(1, 2, 4), blue).unwrap();
            assert_eq!(update(&mut cache, &world, drawing), 1, "{drawing:?}");
            let after = versions(&cache);
            assert_ne!(after[0], before[0]);
            assert_eq!(after[1], before[1]);
        }
    }

    #[test]
    fn a_block_turned_to_air_leaves_no_instance() {
        let (mut world, red, blue) = world();
        world
            .set_blocks(&[(at(1, 2, 3), red), (at(1, 2, 4), blue)])
            .unwrap();
        let mut cache = new_cache(&world);
        update(&mut cache, &world, ChunkDrawing::Cubes);
        world.set_block(at(1, 2, 3), BlockId::AIR).unwrap();
        assert_eq!(update(&mut cache, &world, ChunkDrawing::Cubes), 1);
        assert_eq!(cubes(&cache.scene_chunks()[0]).len(), 1);
    }

    #[test]
    fn a_write_that_changes_nothing_rebuilds_nothing() {
        let (mut world, red, _) = world();
        world.set_block(at(1, 2, 3), red).unwrap();
        let mut cache = new_cache(&world);
        update(&mut cache, &world, ChunkDrawing::CullingMesh);
        // The world does not stamp a chunk that did not change (ADR 0013).
        world.set_block(at(1, 2, 3), red).unwrap();
        assert_eq!(update(&mut cache, &world, ChunkDrawing::CullingMesh), 0);
    }

    #[test]
    fn a_neighbour_that_changes_rebuilds_the_chunk_in_the_mesh_modes_only() {
        for drawing in MODES {
            let (mut world, red, _) = world();
            // Chunks (0, 0, 0) and (1, 0, 0), side by side.
            world
                .set_blocks(&[(at(31, 0, 0), red), (at(40, 0, 0), red)])
                .unwrap();
            let mut cache = new_cache(&world);
            assert_eq!(update(&mut cache, &world, drawing), 2);

            // On chunk 1's -X border, which touches chunk 0.
            world.set_block(at(32, 1, 0), red).unwrap();
            let expected = if drawing == ChunkDrawing::Cubes { 1 } else { 2 };
            assert_eq!(update(&mut cache, &world, drawing), expected, "{drawing:?}");
            // And then it is current again.
            assert_eq!(update(&mut cache, &world, drawing), 0, "{drawing:?}");
        }
    }

    /// Every cached mesh is the one a fresh mesher makes of the world, and
    /// there is one for each chunk.
    fn assert_fresh(cache: &ChunkCache, world: &World) {
        let table = BlockTable::new(world.registry());
        let chunks = cache.scene_chunks();
        assert_eq!(chunks.len(), world.chunks().count());
        for (cached, (pos, _)) in chunks.iter().zip(world.chunks()) {
            let view = ChunkView::new(world, &table, pos).unwrap();
            let mut fresh = ChunkMesh::new();
            CullingMesher.mesh(&view, &mut fresh);
            assert_eq!(mesh(cached), &fresh, "{pos:?}");
        }
    }

    #[test]
    fn an_edit_rebuilds_one_to_four_chunks_and_leaves_every_mesh_fresh() {
        let (mut world, red, blue) = world();
        // A full chunk and its six neighbours, full too: seven, within what the
        // mode asked for is built for.
        let mut full = ChunkBlocks::new();
        full.fill(red);
        let centre = ChunkPos::new(0, 0, 0).unwrap();
        world.replace_chunk(centre, &full).unwrap();
        for face in Face::ALL {
            let [x, y, z] = face.normal();
            let pos = ChunkPos::new(x.into(), y.into(), z.into()).unwrap();
            world.replace_chunk(pos, &full).unwrap();
        }
        let mut cache = new_cache(&world);
        assert_eq!(update(&mut cache, &world, ChunkDrawing::CullingMesh), 7);
        assert_fresh(&cache, &world);

        // In the middle, on a face, an edge and a corner of the centre chunk.
        let cases = [
            (at(10, 11, 12), 1),
            (at(31, 11, 12), 2),
            (at(0, 31, 12), 3),
            (at(31, 31, 31), 4),
            (at(0, 0, 0), 4),
        ];
        for (block, expected) in cases {
            for id in [BlockId::AIR, blue] {
                world.set_block(block, id).unwrap();
                let built = update(&mut cache, &world, ChunkDrawing::CullingMesh);
                assert_eq!(built, expected, "{block:?}");
                assert_fresh(&cache, &world);
            }
        }

        // A neighbour disappears: the centre alone shows its border again.
        let east = ChunkPos::new(1, 0, 0).unwrap();
        world.replace_chunk(east, &ChunkBlocks::new()).unwrap();
        assert_eq!(update(&mut cache, &world, ChunkDrawing::CullingMesh), 1);
        assert_fresh(&cache, &world);

        // It appears again, made by one block that touches the centre: itself
        // and the centre.
        world.set_block(at(32, 11, 12), red).unwrap();
        assert_eq!(update(&mut cache, &world, ChunkDrawing::CullingMesh), 2);
        assert_fresh(&cache, &world);

        // And one that appears away from the border: the centre reads the air
        // it read before.
        world.replace_chunk(east, &ChunkBlocks::new()).unwrap();
        update(&mut cache, &world, ChunkDrawing::CullingMesh);
        world.set_block(at(40, 11, 12), red).unwrap();
        assert_eq!(update(&mut cache, &world, ChunkDrawing::CullingMesh), 1);
        assert_fresh(&cache, &world);
    }

    #[test]
    fn a_neighbour_that_appears_rebuilds_the_chunk_and_hides_its_face() {
        for drawing in MESH_MODES {
            let (mut world, red, _) = world();
            world.set_block(at(31, 5, 5), red).unwrap();
            let mut cache = new_cache(&world);
            update(&mut cache, &world, drawing);
            assert_eq!(mesh(&cache.scene_chunks()[0]).quad_count(), 6);

            // A block of the next chunk touches the first one's +X face.
            world.set_block(at(32, 5, 5), red).unwrap();
            assert_eq!(update(&mut cache, &world, drawing), 2, "{drawing:?}");
            let chunks = cache.scene_chunks();
            let expected = if drawing == ChunkDrawing::NaiveMesh {
                6
            } else {
                5
            };
            assert_eq!(mesh(&chunks[0]).quad_count(), expected, "{drawing:?}");
            assert_eq!(mesh(&chunks[1]).quad_count(), expected, "{drawing:?}");
        }
    }

    #[test]
    fn a_neighbour_that_disappears_rebuilds_the_chunk_and_shows_its_face() {
        for drawing in MESH_MODES {
            let (mut world, red, _) = world();
            // Chunks (0, 0, 0) and (1, 0, 0), their blocks touching.
            world
                .set_blocks(&[(at(31, 5, 5), red), (at(32, 5, 5), red)])
                .unwrap();
            let mut cache = new_cache(&world);
            update(&mut cache, &world, drawing);

            // All air removes the chunk: its seen version goes back to 0.
            let next = ChunkPos::new(1, 0, 0).unwrap();
            assert!(world.replace_chunk(next, &ChunkBlocks::new()).unwrap());
            assert_eq!(update(&mut cache, &world, drawing), 1, "{drawing:?}");
            let chunks = cache.scene_chunks();
            assert_eq!(chunks.len(), 1);
            assert_eq!(mesh(&chunks[0]).quad_count(), 6, "{drawing:?}");
        }
    }

    #[test]
    fn a_neighbour_that_appears_changes_nothing_in_cubes() {
        let (mut world, red, _) = world();
        world.set_block(at(31, 5, 5), red).unwrap();
        let mut cache = new_cache(&world);
        update(&mut cache, &world, ChunkDrawing::Cubes);
        world.set_block(at(32, 5, 5), red).unwrap();
        assert_eq!(update(&mut cache, &world, ChunkDrawing::Cubes), 1);
    }

    #[test]
    fn a_chunk_that_touches_only_at_an_edge_is_not_a_neighbour() {
        let (mut world, red, _) = world();
        world.set_block(at(1, 0, 0), red).unwrap();
        world.set_block(at(64, 0, 0), red).unwrap();
        let mut cache = new_cache(&world);
        update(&mut cache, &world, ChunkDrawing::CullingMesh);
        // Chunk (1, 1, 0) shares only an edge with (0, 0, 0), and with (2, 0, 0)
        // too: neither is rebuilt for it, only the new chunk is built.
        world.set_block(at(32, 32, 0), red).unwrap();
        assert_eq!(update(&mut cache, &world, ChunkDrawing::CullingMesh), 1);
    }

    #[test]
    fn a_change_of_mode_rebuilds_every_chunk_once() {
        let (mut world, red, _) = world();
        world
            .set_blocks(&[(at(1, 2, 3), red), (at(96, 0, 0), red)])
            .unwrap();
        let mut cache = new_cache(&world);
        let mut previous = None;
        for drawing in [
            ChunkDrawing::Cubes,
            ChunkDrawing::NaiveMesh,
            ChunkDrawing::CullingMesh,
            ChunkDrawing::Cubes,
        ] {
            assert_eq!(update(&mut cache, &world, drawing), 2, "{drawing:?}");
            assert_eq!(update(&mut cache, &world, drawing), 0, "{drawing:?}");
            // What the renderer is given is of the new kind.
            for chunk in cache.scene_chunks() {
                let is_cubes = matches!(chunk.geometry, ChunkGeometry::Cubes(_));
                assert_eq!(is_cubes, drawing == ChunkDrawing::Cubes, "{drawing:?}");
            }
            let now = versions(&cache);
            assert_ne!(Some(&now), previous.as_ref(), "{drawing:?}");
            previous = Some(now);
        }
    }

    #[test]
    fn a_world_of_more_than_eight_chunks_draws_cubes_and_naive_as_greedy_until_it_shrinks() {
        let (mut world, red, _) = world();
        // Two touching blocks in each chunk, none of the chunks neighbours: 12
        // quads in `naive`, 10 in `culling`, 6 in `greedy`.
        let pair = |i: i64| [(at(i * 64, 0, 0), red), (at(i * 64 + 1, 0, 0), red)];
        for i in 0..8 {
            world.set_blocks(&pair(i)).unwrap();
        }
        let mut cache = new_cache(&world);
        let drawn = |cache: &ChunkCache| -> Vec<Option<usize>> {
            cache
                .scene_chunks()
                .iter()
                .map(|chunk| match chunk.geometry {
                    ChunkGeometry::Cubes(_) => None,
                    ChunkGeometry::Mesh(mesh) => Some(mesh.quad_count()),
                })
                .collect()
        };
        let asked = [
            (ChunkDrawing::Cubes, None),
            (ChunkDrawing::NaiveMesh, Some(12)),
            (ChunkDrawing::CullingMesh, Some(10)),
            (ChunkDrawing::GreedyMesh, Some(6)),
        ];
        // Eight chunks: each mode is as asked.
        for (drawing, quads) in asked {
            update(&mut cache, &world, drawing);
            assert_eq!(drawn(&cache), [quads; 8], "{drawing:?}");
        }

        // A ninth: `culling` stays and the rest are `greedy`.
        world.set_blocks(&pair(8)).unwrap();
        for (drawing, _) in asked {
            update(&mut cache, &world, drawing);
            let quads = if drawing == ChunkDrawing::CullingMesh {
                10
            } else {
                6
            };
            assert_eq!(drawn(&cache), [Some(quads); 9], "{drawing:?}");
            // The mode asked for is not the mode built: nothing is stale.
            assert_eq!(update(&mut cache, &world, drawing), 0, "{drawing:?}");
        }

        // Eight again (all air removes a chunk): the choice returns.
        let ninth = ChunkPos::new(16, 0, 0).unwrap();
        assert!(world.replace_chunk(ninth, &ChunkBlocks::new()).unwrap());
        assert_eq!(update(&mut cache, &world, ChunkDrawing::NaiveMesh), 8);
        assert_eq!(drawn(&cache), [Some(12); 8]);
    }

    #[test]
    fn a_new_drawing_gives_back_the_memory_of_the_old_mesh() {
        let (mut world, red, _) = world();
        let line: Vec<_> = (0..32).map(|x| (at(x, 0, 0), red)).collect();
        world.set_blocks(&line).unwrap();
        let mut cache = new_cache(&world);
        update(&mut cache, &world, ChunkDrawing::NaiveMesh);
        let naive = cache.entries.values().next().unwrap().geometry.heap_bytes();
        update(&mut cache, &world, ChunkDrawing::GreedyMesh);
        let greedy = cache.entries.values().next().unwrap().geometry.heap_bytes();
        // 6 rectangles where there were 192 quads.
        assert!(greedy * 8 < naive, "{greedy} of {naive} bytes");
    }

    #[test]
    fn the_bytes_of_the_geometry_stay_the_sum_over_the_entries() {
        let (mut world, red, blue) = world();
        let line: Vec<_> = (0..32).map(|x| (at(x, 0, 0), red)).collect();
        world.set_blocks(&line).unwrap();
        world.set_block(at(40, 0, 0), blue).unwrap();
        let mut cache = new_cache(&world);
        let check = |cache: &ChunkCache, step: &str| {
            let added_up = cache.entries.added_up();
            assert_eq!(cache.entries.heap_bytes(), added_up, "{step}");
            added_up
        };
        for drawing in MODES.into_iter().chain([ChunkDrawing::Cubes]) {
            update(&mut cache, &world, drawing);
            assert!(check(&cache, "a new drawing") > 0);
            let edits: Vec<_> = (0..16).map(|x| (at(2 * x, 2, 2), blue)).collect();
            world.set_blocks(&edits).unwrap();
            update(&mut cache, &world, drawing);
            check(&cache, "an edit that grows the geometry");
            let erased: Vec<_> = edits.iter().map(|&(pos, _)| (pos, BlockId::AIR)).collect();
            world.set_blocks(&erased).unwrap();
            update(&mut cache, &world, drawing);
            check(&cache, "an edit that shrinks it");
        }
        let second = ChunkPos::new(1, 0, 0).unwrap();
        let before = check(&cache, "two chunks");
        assert!(world.replace_chunk(second, &ChunkBlocks::new()).unwrap());
        update(&mut cache, &world, ChunkDrawing::Cubes);
        assert!(check(&cache, "a chunk that left") < before);
    }

    #[test]
    fn remeshing_every_frame_rebuilds_every_chunk_every_frame() {
        for drawing in MODES {
            let (mut world, red, _) = world();
            world
                .set_blocks(&[(at(1, 2, 3), red), (at(96, 0, 0), red)])
                .unwrap();
            let mut cache = new_cache(&world);
            let settings = ChunkSettings {
                drawing,
                remesh_every_frame: true,
            };
            for _ in 0..3 {
                assert_eq!(frame(&mut cache, &world, settings).0, 2, "{drawing:?}");
            }
            // Turned off, it stops.
            assert_eq!(update(&mut cache, &world, drawing), 0, "{drawing:?}");
        }
    }

    #[test]
    fn a_remesh_keeps_the_allocations_of_the_geometry() {
        for drawing in MODES {
            let (mut world, red, _) = world();
            world.set_block(at(1, 2, 3), red).unwrap();
            let mut cache = new_cache(&world);
            let settings = ChunkSettings {
                drawing,
                remesh_every_frame: true,
            };
            frame(&mut cache, &world, settings);
            let address = |cache: &ChunkCache| {
                let chunks = cache.scene_chunks();
                match chunks[0].geometry {
                    ChunkGeometry::Cubes(cubes) => cubes.as_ptr() as usize,
                    ChunkGeometry::Mesh(mesh) => mesh.quads.as_ptr() as usize,
                }
            };
            let before = address(&cache);
            frame(&mut cache, &world, settings);
            assert_eq!(address(&cache), before, "{drawing:?}");
        }
    }

    #[test]
    fn a_version_handed_to_the_renderer_is_never_handed_again_for_its_origin() {
        let (mut world, red, blue) = world();
        world
            .set_blocks(&[(at(1, 2, 3), red), (at(96, 0, 0), red)])
            .unwrap();
        let mut cache = new_cache(&world);
        let mut seen: Vec<Vec<u64>> = vec![Vec::new(); 2];
        let mut push = |cache: &ChunkCache| {
            for (history, version) in seen.iter_mut().zip(versions(cache)) {
                // The same version in two frames is the same geometry (nothing
                // was rebuilt); it must not come back after a different one.
                if history.last() != Some(&version) {
                    assert!(
                        !history.contains(&version),
                        "{version} was handed twice: {history:?}"
                    );
                    history.push(version);
                }
            }
        };
        let remeshing = ChunkSettings {
            remesh_every_frame: true,
            ..ChunkSettings::default()
        };
        for step in 0..4 {
            for settings in [
                ChunkSettings::drawing(ChunkDrawing::Cubes),
                ChunkSettings::drawing(ChunkDrawing::CullingMesh),
                remeshing,
                remeshing,
                ChunkSettings::drawing(ChunkDrawing::Cubes),
            ] {
                frame(&mut cache, &world, settings);
                push(&cache);
            }
            world
                .set_block(at(1, 2, 4 + step), if step % 2 == 0 { blue } else { red })
                .unwrap();
        }
        assert!(seen.iter().all(|history| history.len() > 10), "{seen:?}");
    }

    #[test]
    fn a_chunk_that_returns_to_an_origin_does_not_reuse_a_version() {
        let (mut world, red, _) = world();
        world.set_block(at(0, 0, 0), red).unwrap();
        let mut cache = new_cache(&world);
        update(&mut cache, &world, ChunkDrawing::Cubes);
        let first = versions(&cache)[0];

        // Another world stands for this one with chunks dropped.
        let (empty, _, _) = self::world();
        update(&mut cache, &empty, ChunkDrawing::Cubes);
        assert!(cache.scene_chunks().is_empty());
        update(&mut cache, &world, ChunkDrawing::Cubes);
        assert_ne!(versions(&cache)[0], first);
    }

    #[test]
    fn mesh_chunks_counts_the_chunks_built_and_mesh_is_timed_only_when_some_were() {
        let (mut world, red, _) = world();
        world
            .set_blocks(&[(at(1, 2, 3), red), (at(96, 0, 0), red)])
            .unwrap();
        let mut cache = new_cache(&world);
        let defaults = ChunkSettings::default();

        // The first frame builds both chunks.
        assert_eq!(frame(&mut cache, &world, defaults), (2, 2, true));
        // Nothing changed: a gauge of 0, no time.
        assert_eq!(frame(&mut cache, &world, defaults), (0, 0, false));
        // One chunk was edited.
        world.set_block(at(1, 2, 4), red).unwrap();
        assert_eq!(frame(&mut cache, &world, defaults), (1, 1, true));
        // A switch of mode builds all of them again.
        let naive = ChunkSettings::drawing(ChunkDrawing::NaiveMesh);
        assert_eq!(frame(&mut cache, &world, naive), (2, 2, true));
        assert_eq!(frame(&mut cache, &world, naive), (0, 0, false));
    }

    #[test]
    fn an_empty_world_builds_nothing_and_still_sets_the_gauge() {
        let (world, _, _) = world();
        let mut cache = new_cache(&world);
        assert_eq!(frame(&mut cache, &world, cubes_settings()), (0, 0, false));
        assert!(cache.scene_chunks().is_empty());
    }

    #[test]
    fn a_chunk_the_world_does_not_have_is_dropped() {
        let (mut world, red, _) = world();
        world
            .set_blocks(&[(at(0, 0, 0), red), (at(64, 0, 0), red)])
            .unwrap();
        let mut cache = new_cache(&world);
        assert_eq!(update(&mut cache, &world, ChunkDrawing::Cubes), 2);
        assert_eq!(cache.scene_chunks().len(), 2);

        // Another world stands for this one with chunks dropped.
        let (mut other, red, _) = self::world();
        other.set_block(at(0, 0, 0), red).unwrap();
        update(&mut cache, &other, ChunkDrawing::Cubes);
        let chunks = cache.scene_chunks();
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].origin, [0, 0, 0]);
    }

    #[test]
    fn chunks_come_in_chunk_position_order() {
        let (mut world, red, _) = world();
        world
            .set_blocks(&[(at(0, 0, 64), red), (at(-1, 0, 0), red), (at(0, 0, 0), red)])
            .unwrap();
        let mut cache = new_cache(&world);
        update(&mut cache, &world, ChunkDrawing::CullingMesh);
        let origins: Vec<[i64; 3]> = cache.scene_chunks().iter().map(|c| c.origin).collect();
        assert_eq!(origins, [[-32, 0, 0], [0, 0, 0], [0, 0, 64]]);
    }
}
