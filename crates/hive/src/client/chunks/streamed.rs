//! The geometry of a streamed world, meshed by jobs (ADR 0020, 0025), so that
//! no frame waits for a mesher, except for the chunks a write of the game's put
//! out of date: up to [`EDIT_MESHES_PER_FRAME`] of them are meshed on the
//! frame's thread, so that an edit is drawn by the next frame (ADR 0023).
//! Those are told from what streaming brought by version
//! ([`World::arrived`](crate::World::arrived)).
//!
//! A chunk is meshed once it and its six neighbours are loaded, stale or not, so that the faces at a border are decided once and not drawn and
//! then removed. Until its new mesh arrives a chunk keeps the one it has, and
//! the frame takes meshes up to [`UPLOAD_BYTES_PER_FRAME`], since each is an
//! upload to the GPU. The meshes are always culling ones.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use hive_diagnostics::{Metrics, Stopwatch};
use hive_jobs::{Finished, JobGroup, Jobs};
use hive_mesh::{
    ChunkMesh, ChunkSnapshot, ChunkView, CullingMesher, MESH, MESH_CHUNKS, MeshVertex, Mesher,
};
use hive_world::{ChunkPos, Face};

use super::{ChunkCache, Entry, Geometry, SeenVersions, seen_versions};
use crate::client::drawing::ChunkDrawing;
use crate::client::panel::{JOBS_IN_FLIGHT, MESH_EDITS};

/// The bytes of mesh a frame takes, after which the rest wait for the next:
/// about 18 average chunks and 3 ms of uploading at view distance 12, where
/// the recorded flight needs about 1 MB a frame (the M7 plan's prototype). The
/// last mesh taken may pass it, so a frame takes at least one.
pub(super) const UPLOAD_BYTES_PER_FRAME: usize = 3 << 20;

/// The meshing jobs in flight, at most, one per chunk; a result waiting to be
/// taken counts. Enough to keep the workers busy between frames, and few
/// enough that what is nearest is not queued behind what was nearest before.
const MAX_MESHING: usize = 64;

/// The chunks meshed on the frame's thread in one frame, at most (ADR 0023):
/// one block puts at most 4 out of date, and at 1 ms for the worst mesh
/// measured, 8 bound the frame at about 8 ms.
const EDIT_MESHES_PER_FRAME: usize = 8;

/// What a job makes: the mesh of one chunk.
struct Meshed {
    pos: ChunkPos,
    /// The versions the snapshot it was made from held.
    seen: SeenVersions,
    mesh: ChunkMesh,
}

/// What [`ChunkCache`] keeps for a streamed world besides its entries.
pub(super) struct Streamed {
    group: JobGroup<Meshed>,
    /// The chunks with a job whose result has not been taken.
    in_flight: BTreeSet<ChunkPos>,
    /// The chunks to mesh, nearest first. One in flight stays listed, so that
    /// it is submitted again if its result is out of date. The flag says that
    /// a write of the game's is among its versions, so that it may be meshed
    /// in the frame: only those are asked again every frame.
    pending: Vec<(ChunkPos, bool)>,
    /// The chunks with a job in flight that was submitted before the mesh the
    /// frame made of them: its result is dropped.
    overtaken: BTreeSet<ChunkPos>,
    /// The world's version and count of loaded-chunk changes when `pending` was
    /// made.
    listed: Option<(u64, u64)>,
    /// How many times every chunk of the world was looked at.
    #[cfg(test)]
    scans: u32,
}

impl Streamed {
    pub(super) fn new(jobs: &Jobs) -> Self {
        Self {
            group: jobs.group(),
            in_flight: BTreeSet::new(),
            pending: Vec::new(),
            overtaken: BTreeSet::new(),
            listed: None,
            #[cfg(test)]
            scans: 0,
        }
    }
}

impl fmt::Debug for Streamed {
    // Not the job group, which has nothing to show.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Streamed")
            .field("in_flight", &self.in_flight)
            .field("pending", &self.pending)
            .field("overtaken", &self.overtaken)
            .field("listed", &self.listed)
            .finish_non_exhaustive()
    }
}

/// What the results taken so far came to.
#[derive(Default)]
struct Taken {
    /// The meshes stored.
    built: usize,
    /// The bytes of those meshes.
    bytes: usize,
    /// The time of the jobs of every result taken, stored or not; `None` if
    /// none was.
    time: Option<Duration>,
    /// The time spent meshing edited chunks on this thread; `None` if none
    /// was.
    edit_time: Option<Duration>,
}

/// The bytes the renderer uploads for `mesh`.
fn upload_bytes(mesh: &ChunkMesh) -> usize {
    mesh.vertices.len() * size_of::<MeshVertex>() + mesh.indices.len() * size_of::<u32>()
}

/// The chunk beside `pos` across `face`, or `None` past the edge of the world.
fn neighbour(pos: ChunkPos, face: Face) -> Option<ChunkPos> {
    let [dx, dy, dz] = face.normal();
    // Cannot overflow: a chunk's coordinates are within 2^58.
    ChunkPos::new(
        pos.x() + i64::from(dx),
        pos.y() + i64::from(dy),
        pos.z() + i64::from(dz),
    )
}

/// Whether the chunk at `pos` and its six neighbours are loaded. A neighbour
/// past the edge of the world has nothing to wait for, so counts as loaded.
fn surrounded(world: &crate::World, pos: ChunkPos) -> bool {
    world.is_chunk_loaded(pos)
        && Face::ALL.into_iter().all(|face| {
            neighbour(pos, face).is_none_or(|neighbour| world.is_chunk_loaded(neighbour))
        })
}

/// For each of the versions `seen` of the chunk at `pos`, whether it is above
/// the world's version when the chunk it comes from arrived: only a write of
/// the game's can be (ADR 0023).
fn written_since_arrival(world: &crate::World, pos: ChunkPos, seen: SeenVersions) -> [bool; 7] {
    let mut sources = [Some(pos); 7];
    for (source, face) in sources[1..].iter_mut().zip(Face::ALL) {
        *source = neighbour(pos, face);
    }
    std::array::from_fn(|slot| {
        sources[slot]
            .and_then(|source| world.arrived(source))
            .is_some_and(|arrived| seen[slot] > arrived)
    })
}

impl ChunkCache {
    /// One frame's pass for a streamed world, centred on `center`: takes
    /// finished meshes until they reach `budget` bytes, meshes up to
    /// [`EDIT_MESHES_PER_FRAME`] edited chunks itself, which do not count
    /// towards `budget`, and submits jobs for the nearest other chunks that
    /// are out of date. Says how many meshes came into the cache.
    ///
    /// Records `mesh.chunks` (those, every call), `mesh` (the time the jobs of
    /// the results taken in the call ran, not this call's; only if any),
    /// `mesh.edits` (the time the call took to mesh edited chunks; only if
    /// any) and `jobs.in_flight` (generating and meshing).
    pub(super) fn update_streamed(
        &mut self,
        world: &crate::World,
        center: ChunkPos,
        budget: usize,
        metrics: &mut Metrics,
    ) -> usize {
        let mut taken = Taken::default();
        self.pass(world, center, budget, &mut taken);
        self.record(world, &taken, metrics);
        taken.built
    }

    /// Passes with no budget until every chunk that can be meshed is up to
    /// date, waiting for the jobs. Records as
    /// [`update_streamed`](Self::update_streamed), once for all of them.
    pub(super) fn finish_streamed(
        &mut self,
        world: &crate::World,
        center: ChunkPos,
        metrics: &mut Metrics,
    ) -> usize {
        let mut taken = Taken::default();
        loop {
            self.pass(world, center, usize::MAX, &mut taken);
            // Nothing is left in flight only when nothing is left pending.
            let Some(finished) = self.streamed.group.wait_next() else {
                break;
            };
            self.accept(world, finished, &mut taken);
        }
        self.record(world, &taken, metrics);
        taken.built
    }

    fn record(&self, world: &crate::World, taken: &Taken, metrics: &mut Metrics) {
        metrics.gauge(MESH_CHUNKS, taken.built as u64);
        if let Some(time) = taken.time {
            metrics.record(MESH, time);
        }
        if let Some(time) = taken.edit_time {
            metrics.record(MESH_EDITS, time);
        }
        let in_flight = world.generating() + self.streamed.in_flight.len();
        metrics.gauge(JOBS_IN_FLIGHT, in_flight as u64);
    }

    fn pass(&mut self, world: &crate::World, center: ChunkPos, budget: usize, taken: &mut Taken) {
        let inner = world.inner();
        let key = (inner.version(), world.loaded_changes());
        let changed = self.streamed.listed != Some(key);
        // A chunk leaves the world only with a new version.
        if self
            .streamed
            .listed
            .is_none_or(|(version, _)| version != key.0)
        {
            self.entries.retain(|pos, _| inner.chunk(*pos).is_some());
        }
        while taken.bytes < budget {
            let Some(finished) = self.streamed.group.try_next() else {
                break;
            };
            self.accept(world, finished, taken);
        }
        if changed {
            self.list(world, center);
            self.streamed.listed = Some(key);
        }
        self.mesh_edits(world, taken);
        self.submit(world);
    }

    /// Stores a result, unless the world no longer has its chunk. A result that
    /// is out of date is stored too: it is drawn while the newer one is made.
    ///
    /// But not over a mesh that shows the world as it is now. A neighbour that
    /// came and went while the job ran leaves the chunk as its entry has it,
    /// so it is not listed, and nothing would replace the older mesh.
    fn accept(&mut self, world: &crate::World, finished: Finished<Meshed>, taken: &mut Taken) {
        let Meshed { pos, seen, mesh } = finished.value;
        self.streamed.in_flight.remove(&pos);
        *taken.time.get_or_insert_default() += finished.time;
        // Older than the mesh the frame made: the check below would not see
        // that once streaming changed a neighbour again, and the edit would
        // be undone on screen until the next job.
        if self.streamed.overtaken.remove(&pos) {
            return;
        }
        let Some(view) = ChunkView::new(world.inner(), &self.table, pos) else {
            return;
        };
        let now = seen_versions(view.chunk(), Some(&view));
        if seen != now && self.is_current(pos, now) {
            return;
        }
        taken.built += 1;
        taken.bytes += upload_bytes(&mesh);
        self.last_version += 1;
        self.entries.insert(
            pos,
            Entry {
                drawing: ChunkDrawing::CullingMesh,
                seen,
                version: self.last_version,
                geometry: Geometry::Mesh(mesh),
            },
        );
    }

    /// Whether the geometry of the chunk at `pos` shows the versions `seen`.
    fn is_current(&self, pos: ChunkPos, seen: SeenVersions) -> bool {
        self.entries
            .get(&pos)
            .is_some_and(|entry| entry.drawing == ChunkDrawing::CullingMesh && entry.seen == seen)
    }

    /// Lists again, nearest first, the chunks that are out of date and can be
    /// meshed. The others keep what they have.
    fn list(&mut self, world: &crate::World, center: ChunkPos) {
        #[cfg(test)]
        {
            self.streamed.scans += 1;
        }
        let inner = world.inner();
        let mut found: Vec<(i128, ChunkPos, bool)> = inner
            .chunks()
            .filter_map(|(pos, chunk)| {
                if !surrounded(world, pos) {
                    return None;
                }
                let view = ChunkView::new(inner, &self.table, pos);
                let seen = seen_versions(chunk, view.as_ref());
                if self.is_current(pos, seen) {
                    return None;
                }
                let written = written_since_arrival(world, pos, seen).contains(&true);
                // In `i128`: the world may still hold chunks far from a
                // centre that has just jumped, and the squares pass `i64`.
                let dx = i128::from(pos.x() - center.x());
                let dy = i128::from(pos.y() - center.y());
                let dz = i128::from(pos.z() - center.z());
                Some((dx * dx + dy * dy + dz * dz, pos, written))
            })
            .collect();
        found.sort_unstable();
        self.streamed.pending.clear();
        self.streamed
            .pending
            .extend(found.into_iter().map(|(_, pos, written)| (pos, written)));
    }

    /// Meshes on this thread the pending chunks a write of the game's put out
    /// of date, nearest first, up to [`EDIT_MESHES_PER_FRAME`], and takes them
    /// off the list.
    fn mesh_edits(&mut self, world: &crate::World, taken: &mut Taken) {
        let stopwatch = Stopwatch::start();
        let mut meshed = 0;
        let mut pending = std::mem::take(&mut self.streamed.pending);
        pending.retain(|&(pos, written)| {
            if !written || meshed == EDIT_MESHES_PER_FRAME || !self.mesh_edit(world, pos) {
                return true;
            }
            meshed += 1;
            false
        });
        self.streamed.pending = pending;
        if meshed > 0 {
            taken.built += meshed;
            *taken.edit_time.get_or_insert_default() += stopwatch.elapsed();
        }
    }

    /// Meshes the chunk at `pos` here and says so, if a write of the game's is
    /// what its geometry lacks: some version differs from what it shows and is
    /// the game's, or, with no geometry yet, the game wrote to the chunk
    /// itself. A chunk that streaming brought and that is not drawn is left to
    /// the jobs, even beside an edited one (ADR 0023).
    fn mesh_edit(&mut self, world: &crate::World, pos: ChunkPos) -> bool {
        let Some(view) = ChunkView::new(world.inner(), &self.table, pos) else {
            return false;
        };
        let seen = seen_versions(view.chunk(), Some(&view));
        let written = written_since_arrival(world, pos, seen);
        let edited = match self.entries.get(&pos) {
            Some(entry) => (0..seen.len()).any(|i| written[i] && seen[i] != entry.seen[i]),
            None => written[0],
        };
        if !edited {
            return false;
        }
        self.last_version += 1;
        let entry = self.entries.entry(pos).or_insert_with(|| Entry {
            drawing: ChunkDrawing::CullingMesh,
            seen,
            version: 0,
            geometry: Geometry::Mesh(ChunkMesh::new()),
        });
        entry.drawing = ChunkDrawing::CullingMesh;
        entry.seen = seen;
        entry.version = self.last_version;
        entry.geometry.fill_mesh(&CullingMesher, &view);
        if self.streamed.in_flight.contains(&pos) {
            self.streamed.overtaken.insert(pos);
        }
        true
    }

    /// Submits jobs for the pending chunks, up to [`MAX_MESHING`] in flight.
    fn submit(&mut self, world: &crate::World) {
        let mut pending = std::mem::take(&mut self.streamed.pending);
        pending.retain(|&(pos, _)| {
            if self.streamed.in_flight.len() >= MAX_MESHING
                || self.streamed.in_flight.contains(&pos)
            {
                return true;
            }
            let table = Arc::clone(&self.table);
            let Some(snapshot) = ChunkSnapshot::new(world.inner(), table, pos) else {
                return false;
            };
            let view = snapshot.view();
            let seen = seen_versions(view.chunk(), Some(&view));
            if !self.is_current(pos, seen) {
                self.streamed.in_flight.insert(pos);
                self.streamed.group.submit(move || {
                    let mut mesh = ChunkMesh::new();
                    CullingMesher.mesh(&snapshot.view(), &mut mesh);
                    Meshed { pos, seen, mesh }
                });
            }
            false
        });
        self.streamed.pending = pending;
    }
}

#[cfg(test)]
mod tests {
    use hive_diagnostics::Instant;
    use hive_mesh::BlockTable;
    use hive_render::{ChunkGeometry, SceneChunk};
    use hive_world::{BlockId, BlockProperties, RegistryBuilder, WorldPos};
    use hive_worldgen::{TerrainDef, WorldGenDef};

    use super::*;
    use crate::StreamArea;
    use crate::client::drawing::ChunkSettings;
    use crate::client::panel::CHUNKS;

    /// A streamed world and its cache, on two inline pools, so that a test
    /// decides when a chunk is generated and when it is meshed.
    struct Fixture {
        world_jobs: Jobs,
        mesh_jobs: Jobs,
        world: crate::World,
        cache: ChunkCache,
        rocks: [BlockId; 2],
    }

    /// Terrain of `rock` with its top at about `base` blocks.
    fn terrain(rock: BlockId, base: f32, amplitude: f32) -> WorldGenDef {
        WorldGenDef {
            seed: 1,
            terrain: TerrainDef {
                base_height: base,
                amplitude,
                wavelength: 64.0,
                octaves: 2,
                roughness: 0.5,
                soil_depth: 3,
                surface: rock,
                soil: rock,
                rock,
            },
        }
    }

    /// Flat terrain far above the centre, so that every chunk is full.
    fn solid(rock: BlockId) -> WorldGenDef {
        terrain(rock, 1000.0, 0.0)
    }

    /// An area around the chunk `(x, y, z)`.
    fn around(x: i64, y: i64, z: i64, radius: u32) -> StreamArea {
        StreamArea {
            center: WorldPos::new(x * 32 + 1, y * 32, z * 32 + 1),
            radius,
        }
    }

    fn chunk(x: i64, y: i64, z: i64) -> ChunkPos {
        ChunkPos::new(x, y, z).expect("in range")
    }

    /// The chunks within `reach` of the origin's, in `ChunkPos` order.
    fn ball(reach: i64) -> Vec<ChunkPos> {
        let mut chunks = Vec::new();
        for x in -reach..=reach {
            for y in -reach..=reach {
                for z in -reach..=reach {
                    if x * x + y * y + z * z <= reach * reach {
                        chunks.push(chunk(x, y, z));
                    }
                }
            }
        }
        chunks
    }

    /// The chunks of `ball(reach)` whose six neighbours are in it too.
    fn inside(reach: i64) -> Vec<ChunkPos> {
        let all = ball(reach);
        all.iter()
            .copied()
            .filter(|&pos| {
                Face::ALL
                    .into_iter()
                    .all(|face| all.contains(&neighbour(pos, face).expect("in range")))
            })
            .collect()
    }

    impl Fixture {
        fn new() -> Self {
            let mut builder = RegistryBuilder::new();
            let rocks = ["test:red", "test:blue"].map(|name| {
                let properties = BlockProperties {
                    color: [0.5; 3],
                    opaque: true,
                    textures: None,
                };
                builder.register(name, properties).expect("a new name")
            });
            let registry = builder.build();
            let world_jobs = Jobs::inline();
            let mesh_jobs = Jobs::inline();
            let cache = ChunkCache::new(&registry, &mesh_jobs);
            Self {
                world: crate::World::new(registry, &world_jobs),
                world_jobs,
                mesh_jobs,
                cache,
                rocks,
            }
        }

        /// What a tick does around `Game::tick`, which here streams `def`.
        fn tick(&mut self, def: &WorldGenDef, area: StreamArea) {
            self.world.receive_chunks();
            self.world.stream(def, &area).expect("valid");
            self.world.update_stream();
        }

        /// Streams and loads everything.
        fn load(&mut self, def: &WorldGenDef, area: StreamArea) {
            self.tick(def, area);
            self.world.finish_loading();
        }

        /// One frame's update of the cache.
        fn update(&mut self) -> usize {
            self.update_within(UPLOAD_BYTES_PER_FRAME)
        }

        fn update_within(&mut self, budget: usize) -> usize {
            let center = self.world.stream_center().expect("streaming");
            let mut metrics = Metrics::new();
            self.cache
                .update_streamed(&self.world, center, budget, &mut metrics)
        }

        /// Runs frames, meshing all that is submitted, until nothing is left,
        /// and says how many meshes came in.
        fn mesh_all(&mut self) -> usize {
            let mut built = 0;
            loop {
                built += self.update_within(usize::MAX);
                if self.cache.streamed.in_flight.is_empty() {
                    assert!(self.cache.streamed.pending.is_empty());
                    return built;
                }
                self.mesh_jobs.run_pending(Duration::MAX);
            }
        }

        fn cached(&self) -> Vec<ChunkPos> {
            self.cache.entries.keys().copied().collect()
        }

        fn version_of(&self, pos: ChunkPos) -> Option<u64> {
            self.cache.entries.get(&pos).map(|entry| entry.version)
        }

        /// The mesh of the chunk at `pos` as the world is now.
        fn mesh_in_place(&self, pos: ChunkPos) -> ChunkMesh {
            let table = BlockTable::new(self.world.inner().registry());
            let view = ChunkView::new(self.world.inner(), &table, pos).expect("the chunk");
            let mut mesh = ChunkMesh::new();
            CullingMesher.mesh(&view, &mut mesh);
            mesh
        }

        fn mesh_of(&self, pos: ChunkPos) -> &ChunkMesh {
            match &self.cache.entries[&pos].geometry {
                Geometry::Mesh(mesh) => mesh,
                Geometry::Cubes(_) => panic!("cubes in a streamed world"),
            }
        }
    }

    #[test]
    fn each_chunk_of_a_view_is_meshed_once_while_it_loads() {
        let mut f = Fixture::new();
        let def = solid(f.rocks[0]);
        let area = around(0, 0, 0, 2);
        f.tick(&def, area);
        let mut built = 0;
        // A chunk a frame, and its meshes at once.
        while f.world_jobs.run_one() {
            f.tick(&def, area);
            built += f.update();
            f.mesh_jobs.run_pending(Duration::MAX);
        }
        built += f.mesh_all();
        assert_eq!(f.cached(), inside(3));
        assert_eq!(built, f.cached().len());
    }

    #[test]
    fn a_chunk_waits_for_its_six_neighbours() {
        let mut f = Fixture::new();
        let def = solid(f.rocks[0]);
        let area = around(0, 0, 0, 1);
        f.tick(&def, area);
        // The centre, then its six neighbours, then the rest.
        for chunks in 1..=7 {
            assert!(f.world_jobs.run_one());
            f.tick(&def, area);
            f.mesh_all();
            let expected: &[ChunkPos] = if chunks < 7 { &[] } else { &[chunk(0, 0, 0)] };
            assert_eq!(f.cached(), expected, "after {chunks} chunks");
        }
    }

    #[test]
    fn a_chunk_past_the_edge_of_the_world_is_not_waited_for() {
        let mut f = Fixture::new();
        let def = solid(f.rocks[0]);
        // The lowest y, where the terrain is full.
        let (max, min) = (ChunkPos::MAX, ChunkPos::MIN);
        f.load(&def, around(max, min, max, 1));
        f.mesh_all();
        assert!(f.cached().contains(&chunk(max, min, max)));
    }

    /// Between a request and the tick's unload, the world still holds the
    /// chunks around the old centre, however far the new one is.
    #[test]
    fn chunks_far_from_a_new_centre_are_still_listed() {
        let mut f = Fixture::new();
        let def = solid(f.rocks[0]);
        f.load(&def, around(0, 0, 0, 1));
        let far = StreamArea {
            center: WorldPos::new(i64::MAX, i64::MIN, 0),
            radius: 1,
        };
        f.world.stream(&def, &far).expect("valid");
        f.mesh_all();
        assert!(f.cached().contains(&chunk(0, 0, 0)));
    }

    #[test]
    fn a_definition_that_changes_on_every_tick_still_remeshes_the_centre() {
        let mut f = Fixture::new();
        let area = around(0, 0, 0, 1);
        let rocks = f.rocks;
        f.load(&solid(rocks[0]), area);
        f.mesh_all();
        let centre = chunk(0, 0, 0);
        let mut versions = vec![f.version_of(centre)];
        for tick in 0..200 {
            f.tick(&solid(rocks[tick % 2]), area);
            // Fewer jobs a tick than the view has, so both fall behind.
            for _ in 0..3 {
                f.world_jobs.run_one();
                f.mesh_jobs.run_one();
            }
            f.update();
            let version = f.version_of(centre);
            if versions.last() != Some(&version) {
                versions.push(version);
            }
        }
        assert!(versions.len() > 5, "{versions:?}");
    }

    #[test]
    fn a_late_mesh_is_followed_by_a_newer_one() {
        let mut f = Fixture::new();
        // As below: the chunk above the centre is absent in one and full in
        // the other.
        let low = terrain(f.rocks[0], 31.0, 0.0);
        let area = around(0, 0, 0, 2);
        let centre = chunk(0, 0, 0);
        f.load(&low, area);
        f.update();
        let before = f.mesh_in_place(centre);
        // The job has the neighbours as they were.
        f.load(&solid(f.rocks[0]), area);
        f.mesh_jobs.run_pending(Duration::MAX);
        f.update();
        assert_eq!(
            f.mesh_of(centre),
            &before,
            "the old mesh is drawn meanwhile"
        );
        let first = f.version_of(centre);
        f.mesh_jobs.run_pending(Duration::MAX);
        f.update();
        assert_ne!(f.version_of(centre), first);
        assert_eq!(f.mesh_of(centre), &f.mesh_in_place(centre));
        assert_ne!(f.mesh_of(centre), &before);
    }

    #[test]
    fn a_late_mesh_does_not_replace_one_that_shows_the_world_as_it_is() {
        let mut f = Fixture::new();
        // Full to the top of the centre's chunk with air above, and full above
        // too: the centre is the same in both, and only its neighbour above
        // comes and goes.
        let low = terrain(f.rocks[0], 31.0, 0.0);
        let high = solid(f.rocks[0]);
        let area = around(0, 0, 0, 2);
        let (centre, above) = (chunk(0, 0, 0), chunk(0, 1, 0));
        f.load(&low, area);
        f.mesh_all();
        let version = f.world.inner().chunk(centre).expect("full").version();
        assert!(f.world.inner().chunk(above).is_none());
        let first = f.version_of(centre);

        f.load(&high, area);
        assert!(f.world.inner().chunk(above).is_some());
        // A job for the centre with the chunk above it.
        f.update();
        assert!(f.cache.streamed.in_flight.contains(&centre));
        f.load(&low, area);
        assert!(f.world.inner().chunk(above).is_none());
        // The chunks are listed while the job runs: the centre is up to date,
        // so it is not among them, and nothing would mesh it again if the
        // late mesh took its place.
        f.update();
        assert!(f.cache.streamed.in_flight.contains(&centre));
        assert!(
            f.cache
                .streamed
                .pending
                .iter()
                .all(|&(pos, _)| pos != centre)
        );
        let now = f.world.inner().chunk(centre).expect("full").version();
        assert_eq!(now, version, "the centre never changed");

        f.mesh_jobs.run_pending(Duration::MAX);
        while f.mesh_jobs.run_one() {}
        f.mesh_all();
        assert_eq!(f.mesh_of(centre), &f.mesh_in_place(centre));
        assert_eq!(f.version_of(centre), first, "the late mesh was dropped");
    }

    #[test]
    fn a_chunk_that_arrives_all_air_is_waited_for_no_longer() {
        let mut f = Fixture::new();
        // Far below: no chunk of this terrain holds a block.
        let air = terrain(f.rocks[0], -1000.0, 0.0);
        let area = around(0, 0, 0, 1);
        let centre = chunk(0, 0, 0);
        f.tick(&air, area);
        assert!(f.world_jobs.run_one());
        f.tick(&air, area);
        f.world
            .set_block(WorldPos::new(5, 5, 5), f.rocks[0])
            .expect("the centre is loaded");
        f.mesh_all();
        assert!(f.cached().is_empty(), "the neighbours are missing");

        let version = f.world.inner().version();
        for _ in 0..6 {
            assert!(f.world_jobs.run_one());
        }
        f.tick(&air, area);
        assert_eq!(f.world.inner().version(), version, "air changes nothing");
        f.mesh_all();
        assert_eq!(f.cached(), [centre]);
    }

    #[test]
    fn a_frame_takes_meshes_up_to_the_budget_and_at_least_one() {
        let mut f = Fixture::new();
        // Flat ground at the top of the centre's chunk: a chunk of that height
        // has its top face to draw, one below it nothing, and every mesh with
        // something in it is the same.
        f.load(&terrain(f.rocks[0], 31.0, 0.0), around(0, 0, 0, 5));
        assert!(inside(6).len() > MAX_MESHING);
        f.update();
        assert_eq!(f.cache.streamed.in_flight.len(), MAX_MESHING);
        f.mesh_jobs.run_pending(Duration::MAX);
        while f.mesh_jobs.run_one() {}

        let size = upload_bytes(&f.mesh_in_place(chunk(0, 0, 0)));
        assert!(size > 0);
        // How many meshes with something in them came in within `budget`.
        let drawn = |f: &mut Fixture, budget| {
            let before = f.cached();
            f.update_within(budget);
            f.cached()
                .into_iter()
                .filter(|pos| !before.contains(pos) && upload_bytes(f.mesh_of(*pos)) > 0)
                .count()
        };
        assert_eq!(drawn(&mut f, 1), 1);
        assert_eq!(drawn(&mut f, size), 1);
        assert_eq!(drawn(&mut f, size + 1), 2);
        assert_eq!(drawn(&mut f, 3 * size), 3);
        // What was taken made room for more.
        assert_eq!(f.cache.streamed.in_flight.len(), MAX_MESHING);
    }

    #[test]
    fn nothing_is_scanned_when_nothing_changed() {
        let mut f = Fixture::new();
        f.load(&solid(f.rocks[0]), around(0, 0, 0, 2));
        f.mesh_all();
        let scans = f.cache.streamed.scans;
        let versions: Vec<u64> = f.cache.scene_chunks().iter().map(|c| c.version).collect();
        for _ in 0..3 {
            assert_eq!(f.update(), 0);
        }
        assert_eq!(f.cache.streamed.scans, scans);
        let after: Vec<u64> = f.cache.scene_chunks().iter().map(|c| c.version).collect();
        assert_eq!(after, versions);
        // A write is a change.
        f.world
            .set_block(WorldPos::new(5, 31, 5), BlockId::AIR)
            .expect("loaded");
        f.update();
        assert_eq!(f.cache.streamed.scans, scans + 1);
    }

    #[test]
    fn a_finished_cache_holds_the_meshes_made_in_place() {
        let mut f = Fixture::new();
        // Hills through the centre's chunks, so that there are borders to get
        // wrong.
        let def = terrain(f.rocks[0], 24.0, 16.0);
        f.load(&def, around(0, 0, 0, 3));
        let settings = ChunkSettings::drawing(ChunkDrawing::Cubes);
        let mut metrics = Metrics::new();
        let built = f.cache.finish(&f.world, settings, &mut metrics);
        metrics.end_frame(Instant::now());
        assert!(metrics.timing(CHUNKS).is_some());
        let in_world: Vec<ChunkPos> = f.world.inner().chunks().map(|(pos, _)| pos).collect();
        let expected: Vec<ChunkPos> = inside(4)
            .into_iter()
            .filter(|pos| in_world.contains(pos))
            .collect();
        assert!(expected.iter().any(|pos| pos.y() < 0));
        assert!(expected.iter().any(|pos| pos.y() >= 0));
        assert_eq!(f.cached(), expected);
        assert_eq!(built, expected.len());
        for pos in expected {
            assert_eq!(f.mesh_of(pos), &f.mesh_in_place(pos), "{pos:?}");
        }
        // Meshes, though the settings ask for cubes.
        let is_mesh = |c: &SceneChunk<'_>| matches!(c.geometry, ChunkGeometry::Mesh(_));
        assert!(f.cache.scene_chunks().iter().all(is_mesh));
    }

    #[test]
    fn a_chunk_that_left_the_world_is_dropped_with_its_late_mesh() {
        let mut f = Fixture::new();
        let rocks = f.rocks;
        f.load(&solid(rocks[0]), around(0, 0, 0, 2));
        f.mesh_all();
        assert!(f.cached().contains(&chunk(0, 0, 0)));
        // A job for the centre, then the world moves away before it is taken.
        f.load(&solid(rocks[1]), around(0, 0, 0, 2));
        f.update();
        assert!(f.cache.streamed.in_flight.contains(&chunk(0, 0, 0)));
        f.load(&solid(rocks[1]), around(20, 0, 0, 2));
        f.mesh_jobs.run_pending(Duration::MAX);
        f.mesh_all();
        let cached = f.cached();
        assert!(!cached.is_empty());
        assert!(cached.iter().all(|pos| pos.x() >= 17), "{cached:?}");
    }

    #[test]
    fn a_frame_records_the_jobs_time_and_how_many_are_in_flight() {
        let mut f = Fixture::new();
        // Few enough chunks that one frame's budget takes them all.
        f.load(&solid(f.rocks[0]), around(0, 0, 0, 1));
        let mut metrics = Metrics::new();
        let settings = ChunkSettings::default();
        let gauge = |metrics: &Metrics, wanted| {
            metrics
                .gauges()
                .find(|&(metric, _)| metric == wanted)
                .map(|(_, stats)| stats.last)
        };

        // Submits: nothing is built yet, so no `mesh` time.
        assert_eq!(f.cache.update(&f.world, settings, &mut metrics), 0);
        metrics.end_frame(Instant::now());
        let submitted = f.cache.streamed.in_flight.len() as u64;
        assert!(submitted > 0);
        assert_eq!(gauge(&metrics, JOBS_IN_FLIGHT), Some(submitted));
        assert_eq!(gauge(&metrics, MESH_CHUNKS), Some(0));
        assert!(metrics.timing(MESH).is_none());
        assert!(metrics.timing(CHUNKS).is_some());

        f.mesh_jobs.run_pending(Duration::MAX);
        while f.mesh_jobs.run_one() {}
        let built = f.cache.update(&f.world, settings, &mut metrics) as u64;
        metrics.end_frame(Instant::now());
        assert_eq!(built, submitted);
        assert_eq!(gauge(&metrics, MESH_CHUNKS), Some(built));
        assert!(metrics.timing(MESH).is_some());
        assert_eq!(gauge(&metrics, JOBS_IN_FLIGHT), Some(0));
    }

    /// One frame's update that is allowed no meshing job: how many meshes came
    /// in, and whether `mesh.edits` was timed.
    fn edit_frame(f: &mut Fixture) -> (usize, bool) {
        let center = f.world.stream_center().expect("streaming");
        let mut metrics = Metrics::new();
        let built = f
            .cache
            .update_streamed(&f.world, center, UPLOAD_BYTES_PER_FRAME, &mut metrics);
        metrics.end_frame(Instant::now());
        let gauge = metrics
            .gauges()
            .find(|&(metric, _)| metric == MESH_CHUNKS)
            .map(|(_, stats)| stats.last);
        assert_eq!(gauge, Some(built as u64));
        (built, metrics.timing(MESH_EDITS).is_some())
    }

    /// The chunks whose entry's version differs from that in `before`.
    fn rebuilt(f: &Fixture, before: &[(ChunkPos, u64)]) -> Vec<ChunkPos> {
        f.cached()
            .into_iter()
            .filter(|&pos| !before.contains(&(pos, f.version_of(pos).expect("cached"))))
            .collect()
    }

    fn versions(f: &Fixture) -> Vec<(ChunkPos, u64)> {
        f.cache
            .entries
            .iter()
            .map(|(&pos, entry)| (pos, entry.version))
            .collect()
    }

    fn assert_fresh(f: &Fixture) {
        for pos in f.cached() {
            assert_eq!(f.mesh_of(pos), &f.mesh_in_place(pos), "{pos:?}");
        }
    }

    fn edit(f: &mut Fixture, x: i64, y: i64, z: i64, id: BlockId) {
        f.world
            .set_block(WorldPos::new(x, y, z), id)
            .expect("loaded");
    }

    #[test]
    fn an_edit_on_a_border_shows_in_the_next_update_with_every_chunk_it_touched() {
        let mut f = Fixture::new();
        f.load(&solid(f.rocks[0]), around(0, 0, 0, 2));
        f.mesh_all();
        let before = versions(&f);
        // A corner of the centre: its chunk and three neighbours.
        edit(&mut f, 0, 31, 0, BlockId::AIR);
        assert_eq!(edit_frame(&mut f), (4, true));
        assert_eq!(
            rebuilt(&f, &before),
            [
                chunk(-1, 0, 0),
                chunk(0, 0, -1),
                chunk(0, 0, 0),
                chunk(0, 1, 0)
            ]
        );
        assert!(f.cache.streamed.in_flight.is_empty());
        assert_fresh(&f);
        // Nothing is left for the next.
        assert_eq!(edit_frame(&mut f), (0, false));
    }

    #[test]
    fn a_chunk_the_game_creates_shows_in_the_next_update() {
        let mut f = Fixture::new();
        // Full up to the top of the centre's chunk: there is none above.
        f.load(&terrain(f.rocks[0], 31.0, 0.0), around(0, 0, 0, 2));
        f.mesh_all();
        let new = chunk(0, 1, 0);
        assert!(f.world.inner().chunk(new).is_none());
        let before = versions(&f);
        let rock = f.rocks[0];
        edit(&mut f, 5, 32, 5, rock);
        assert_eq!(edit_frame(&mut f), (2, true));
        assert_eq!(rebuilt(&f, &before), [chunk(0, 0, 0), new]);
        assert_fresh(&f);
    }

    #[test]
    fn a_chunk_not_drawn_yet_waits_for_its_job_beside_an_edited_one() {
        let mut f = Fixture::new();
        f.load(&solid(f.rocks[0]), around(0, 0, 0, 2));
        // No entry yet, and the edit is on the border of two chunks.
        edit(&mut f, 0, 31, 5, BlockId::AIR);
        assert_eq!(edit_frame(&mut f), (1, true));
        assert_eq!(f.cached(), [chunk(0, 0, 0)]);
        assert!(f.cache.streamed.in_flight.contains(&chunk(-1, 0, 0)));
        f.mesh_all();
        assert_fresh(&f);
    }

    #[test]
    fn a_job_from_before_an_edit_does_not_replace_the_newer_mesh() {
        let mut f = Fixture::new();
        let def = solid(f.rocks[0]);
        let area = around(0, 0, 0, 2);
        f.load(&def, area);
        f.update();
        // The one whose neighbour along x can leave while it stays loaded.
        let edge = chunk(2, 0, 0);
        assert!(f.cache.streamed.in_flight.contains(&edge));
        let before = f.mesh_in_place(edge);
        edit(&mut f, 2 * 32 + 5, 31, 5, BlockId::AIR);
        assert_eq!(edit_frame(&mut f), (1, true));
        let version = f.version_of(edge);
        // The neighbour is unloaded and comes back, so that the mesh made here
        // is out of date again when the job's result is taken.
        f.load(&def, around(-2, 0, 0, 2));
        f.load(&def, area);
        assert_eq!(edit_frame(&mut f), (0, false));
        assert!(!f.cache.is_current(edge, {
            let view = ChunkView::new(f.world.inner(), &f.cache.table, edge).expect("the chunk");
            seen_versions(view.chunk(), Some(&view))
        }));

        // Only the jobs submitted before the edit: their results are taken
        // before any later one exists.
        f.mesh_jobs.run_pending(Duration::MAX);
        while f.mesh_jobs.run_one() {}
        f.update_within(usize::MAX);
        assert_eq!(f.version_of(edge), version, "the old mesh was dropped");
        assert_ne!(f.mesh_of(edge), &before);
        f.mesh_all();
        assert_eq!(f.mesh_of(edge), &f.mesh_in_place(edge));
    }

    #[test]
    fn chunks_that_arrive_are_meshed_by_jobs_kept_edits_included() {
        let mut f = Fixture::new();
        let def = solid(f.rocks[0]);
        let area = around(0, 0, 0, 2);
        f.load(&def, area);
        // `stays` remains loaded while `leaves`, beside it, does not.
        let (stays, leaves) = (chunk(1, 0, 0), chunk(2, 0, 0));
        edit(&mut f, 32 + 5, 31, 5, BlockId::AIR);
        edit(&mut f, 2 * 32 + 5, 31, 5, BlockId::AIR);
        f.mesh_all();
        assert!(f.version_of(leaves).is_some());
        f.load(&def, around(-3, 0, 0, 2));
        assert!(f.world.inner().chunk(leaves).is_none());
        assert!(f.world.inner().chunk(stays).is_some());
        f.mesh_all();
        let version = f.version_of(stays);
        assert!(version.is_some() && f.version_of(leaves).is_none());

        f.load(&def, area);
        assert_eq!(edit_frame(&mut f), (0, false));
        assert!(f.cache.streamed.in_flight.contains(&stays));
        assert!(f.cache.streamed.in_flight.contains(&leaves));
        assert_eq!(f.version_of(stays), version);
        assert_eq!(f.version_of(leaves), None);
        f.mesh_all();
        assert_eq!(
            f.world.block(WorldPos::new(2 * 32 + 5, 31, 5)),
            BlockId::AIR,
            "the edit was kept"
        );
        // Those further out, not surrounded any more, keep what they had.
        for pos in inside(3) {
            assert_eq!(f.mesh_of(pos), &f.mesh_in_place(pos), "{pos:?}");
        }
    }

    #[test]
    fn a_frame_meshes_the_nearest_8_chunks_of_a_large_edit_and_submits_the_rest() {
        let mut f = Fixture::new();
        f.load(&solid(f.rocks[0]), around(0, 0, 0, 3));
        f.mesh_all();
        let mut chunks = inside(4);
        chunks.sort_by_key(|pos| {
            let squared = pos.x() * pos.x() + pos.y() * pos.y() + pos.z() * pos.z();
            (squared, *pos)
        });
        chunks.truncate(12);
        assert_eq!(chunks.len(), 12);
        // In the middle of each chunk, where one block is one chunk out of date.
        let edits: Vec<(WorldPos, BlockId)> = chunks
            .iter()
            .map(|pos| {
                let origin = pos.origin();
                let middle = WorldPos::new(origin.x + 9, origin.y + 9, origin.z + 9);
                (middle, BlockId::AIR)
            })
            .collect();
        f.world.set_blocks(&edits).expect("loaded");
        let before = versions(&f);

        assert_eq!(edit_frame(&mut f), (EDIT_MESHES_PER_FRAME, true));
        let mut nearest = chunks[..8].to_vec();
        nearest.sort_unstable();
        assert_eq!(rebuilt(&f, &before), nearest);
        assert_eq!(f.cache.streamed.in_flight.len(), 4);
        assert_eq!(f.mesh_all(), 4);
        assert_fresh(&f);
    }

    #[test]
    fn edits_of_two_ticks_show_in_one_frame() {
        let mut f = Fixture::new();
        let def = solid(f.rocks[0]);
        let area = around(0, 0, 0, 2);
        f.load(&def, area);
        f.mesh_all();
        let before = versions(&f);
        edit(&mut f, 5, 9, 5, BlockId::AIR);
        f.tick(&def, area);
        edit(&mut f, 37, 9, 5, BlockId::AIR);
        f.tick(&def, area);
        assert_eq!(edit_frame(&mut f), (2, true));
        assert_eq!(rebuilt(&f, &before), [chunk(0, 0, 0), chunk(1, 0, 0)]);
        assert_fresh(&f);
    }
}
