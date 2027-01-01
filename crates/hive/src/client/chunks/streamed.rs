//! The geometry of a streamed world, meshed by jobs (ADR 0020, 0025), so that
//! no frame waits for a mesher, except for the chunks a write of the game's put
//! out of date: up to [`EDIT_MESHES_PER_FRAME`] of them are meshed on the
//! frame's thread, so that an edit is drawn by the next frame (ADR 0023). More
//! are drawn all at once, when jobs have meshed them all: a swap (ADR 0046,
//! [`swap`](super::swap)). Those are told from what streaming brought by version
//! ([`WorldState::arrived`](crate::WorldState::arrived)).
//!
//! A chunk is meshed once it and its six neighbours are loaded, stale or not,
//! so that the faces at a border are decided once and not drawn and then
//! removed. A buried one ([`ChunkView::is_buried`]) gets its empty mesh with no
//! job. Until its new mesh arrives a chunk keeps the one it has, and the frame
//! takes meshes up to [`UPLOAD_BYTES_PER_FRAME`], since each is an upload to
//! the GPU. The meshes are those of the drawing the settings ask for, culling
//! or greedy ([`ChunkDrawing::in_large_world`]).
//!
//! When that drawing changes, every chunk is listed again, as after a changed
//! look (below), and keeps its old mesh until the new one arrives. A job
//! carries its drawing, and the result of another is dropped and its chunk
//! looked at again.
//! Only the chunks that changed are looked at, and their six neighbours: the
//! world keeps a log of what streaming brought and took away and one of what
//! the game wrote, and the cache the number it has read of each, so any number
//! of ticks a frame is fine. A frame reads the writes whole, and, when the
//! cache has a limit of time (the window's has, ADR 0044), the other log in
//! shares: what it has not read is looked at in the frames after. A chunk that
//! left keeps its mesh until then, and a listed one is asked again whether it
//! is surrounded before it is meshed.
//!
//! Every chunk is looked at only the first
//! time, when a log no longer reaches back to that number, and when a reload
//! changed the look of a block (ADR 0036): every chunk is then listed again,
//! nearest first, and keeps its mesh until the new one arrives. A job carries
//! the number of the registry its table was made from, and the result of an
//! older one is dropped and its chunk looked at again. A chunk not surrounded
//! then (one that lost a neighbour since it was meshed, such as beyond the
//! radius) cannot be meshed: it is drawn with its old look until its
//! neighbours load again.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use hive_diagnostics::{Metrics, Stopwatch};
use hive_jobs::{Finished, JobGroup, Jobs, PortableJob};
use hive_mesh::{
    BinaryGreedyMesher, ChunkMesh, ChunkSnapshot, ChunkView, MESH, MESH_CHUNKS, MeshQuad, Mesher,
};
use hive_world::{ChunkPos, Face};

use super::swap::{Released, Swaps};
use super::{ChunkCache, Entry, Geometry, SeenVersions, seen_versions};
use crate::client::drawing::ChunkDrawing;
use crate::client::panel::{CHUNKS_WAITING, JOBS_IN_FLIGHT, MESH_EDITS, MESH_SWAP};

/// The bytes of mesh a frame takes, after which the rest wait for the next.
/// The last mesh taken may pass it, so a frame takes at least one.
///
/// It is some 393 000 faces at 8 bytes a face (ADR 0042). At 152 bytes a face
/// it held about 18 average chunks (view distance 12), so it now holds over
/// 340: more than the [`MAX_MESHING`] results that can wait, which are the
/// limit, and this one only stops extreme meshes. The recorded flight needed
/// about 1 MB a frame at 152 bytes a face (the M7 plan's prototype).
pub(super) const UPLOAD_BYTES_PER_FRAME: usize = 3 << 20;

/// The meshing jobs in flight, at most, one per chunk; a result waiting to be
/// taken counts. Enough to keep the workers busy between frames, and few
/// enough that what is nearest is not queued behind what was nearest before.
const MAX_MESHING: usize = 64;

/// The entries of the log of streamed chunks looked at together: a frame reads
/// at least one such part (ADR 0044's 64 changes), and asks the clock between
/// two of them.
const CHANGES_PER_PART: usize = 64;

/// A frame with a limit of time reads this fraction of the unread entries of
/// the log of streamed chunks, if that is more than one part (ADR 0044): a long
/// queue, as at the first load or a jump, empties fast.
const CHANGE_SHARE: u64 = 8;

/// The chunks meshed on the frame's thread in one frame, at most (ADR 0023):
/// one block puts at most 4 out of date, and at 1 ms for the worst mesh
/// measured, 8 bound the frame at about 8 ms. More make a swap (ADR 0046).
pub(super) const EDIT_MESHES_PER_FRAME: usize = 8;

/// The job that meshes one chunk, portable (ADR 0043).
pub(super) struct MeshChunk {
    pub(super) snapshot: ChunkSnapshot,
    pub(super) drawing: ChunkDrawing,
}

impl PortableJob for MeshChunk {
    type Output = ChunkMesh;

    fn run(&self) -> ChunkMesh {
        let mut mesh = ChunkMesh::new();
        mesher(self.drawing).mesh(&self.snapshot.view(), &mut mesh);
        mesh
    }

    fn encode(&self, out: &mut Vec<u8>) {
        // One of four.
        out.push(self.drawing.index() as u8);
        self.snapshot.encode(out);
    }

    fn decode(bytes: &[u8]) -> Self {
        let (&drawing, mut bytes) = bytes.split_first().expect("bytes that `encode` wrote");
        Self {
            drawing: ChunkDrawing::from_index(usize::from(drawing)),
            snapshot: ChunkSnapshot::decode(&mut bytes),
        }
    }

    fn encode_output(mesh: &ChunkMesh, out: &mut Vec<u8>) {
        mesh.encode(out);
    }

    fn decode_output(mut bytes: &[u8]) -> ChunkMesh {
        ChunkMesh::decode(&mut bytes)
    }
}

/// What a job makes: the mesh of one chunk.
pub(super) struct Meshed {
    pub(super) pos: ChunkPos,
    /// The versions the snapshot it was made from held.
    pub(super) seen: SeenVersions,
    /// The registry number of the table it was made with.
    pub(super) registry_number: u64,
    /// The drawing it was made for.
    pub(super) drawing: ChunkDrawing,
    /// The number of the swap it was made for, if it was for one.
    pub(super) swap: Option<u64>,
    pub(super) mesh: ChunkMesh,
}

/// The numbers of the world's two logs of changes read up to.
#[derive(Clone, Copy, Debug)]
struct Read {
    /// Of [`WorldState::streamed_log`](crate::WorldState::streamed_log), which
    /// a frame may read only a share of.
    streamed: u64,
    /// Of [`WorldState::written_log`](crate::WorldState::written_log), which
    /// every frame reads whole.
    written: u64,
}

/// What [`ChunkCache`] keeps for a streamed world besides its entries.
pub(super) struct Streamed {
    pub(super) group: JobGroup<Meshed>,
    /// The drawing the meshes are built in: `culling` or `greedy`.
    pub(super) drawing: ChunkDrawing,
    /// The chunks with a job whose result has not been taken, but for those
    /// of a swap, which it keeps.
    pub(super) in_flight: BTreeSet<ChunkPos>,
    /// The chunks to mesh, nearest first, none buried. One submitted leaves
    /// the list; if it changes while in flight, it is listed again and stays
    /// until its job's result is taken. The flag says that a write of the
    /// game's is among its versions, so that it may be meshed in the frame:
    /// only those are asked again every frame.
    pub(super) pending: Vec<(ChunkPos, bool)>,
    /// The chunks with a job in flight that was submitted before the mesh the
    /// frame made of them, or before the swap they are in: its result is
    /// dropped.
    pub(super) overtaken: BTreeSet<ChunkPos>,
    /// The swap that runs, and what waits for it.
    pub(super) swaps: Swaps,
    /// The chunks whose result was dropped for being of an older table or of
    /// another drawing, to be looked at again.
    outdated: Vec<ChunkPos>,
    /// How far the entries and `pending` have followed the world's changes;
    /// `None` before the first pass.
    read: Option<Read>,
    /// The centre `pending` is sorted around.
    center: Option<ChunkPos>,
    /// How many times every chunk of the world was looked at.
    #[cfg(test)]
    scans: u32,
}

impl Streamed {
    pub(super) fn new(jobs: &Jobs) -> Self {
        Self {
            group: jobs.group(),
            drawing: ChunkDrawing::default().in_large_world(),
            in_flight: BTreeSet::new(),
            pending: Vec::new(),
            overtaken: BTreeSet::new(),
            swaps: Swaps::default(),
            outdated: Vec::new(),
            read: None,
            center: None,
            #[cfg(test)]
            scans: 0,
        }
    }

    /// Has the next pass look at every chunk of the world, as the first does,
    /// and forgets the swap and the writes that wait: what they hold is looked
    /// at again with everything else.
    pub(super) fn look_at_everything(&mut self) {
        self.read = None;
        self.swaps.forget();
    }
}

impl fmt::Debug for Streamed {
    // Not the job group, which has nothing to show.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Streamed")
            .field("drawing", &self.drawing)
            .field("in_flight", &self.in_flight)
            .field("pending", &self.pending)
            .field("overtaken", &self.overtaken)
            .field("read", &self.read)
            .finish_non_exhaustive()
    }
}

/// What the results taken so far came to.
#[derive(Default)]
pub(super) struct Taken {
    /// The meshes stored.
    pub(super) built: usize,
    /// The bytes of those meshes.
    bytes: usize,
    /// The time of the jobs of every result taken, stored or not; `None` if
    /// none was.
    time: Option<Duration>,
    /// The time spent meshing edited chunks on this thread; `None` if none
    /// was.
    pub(super) edit_time: Option<Duration>,
    /// How long the swap that ended took, from the pass that started it;
    /// `None` if none ended.
    pub(super) swap_time: Option<Duration>,
}

/// The bytes the renderer uploads for `mesh`.
fn upload_bytes(mesh: &ChunkMesh) -> usize {
    mesh.quads.len() * size_of::<MeshQuad>()
}

/// The chunk beside `pos` across `face`, or `None` past the edge of the world.
pub(super) fn neighbour(pos: ChunkPos, face: Face) -> Option<ChunkPos> {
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
pub(super) fn surrounded(world: &crate::WorldState, pos: ChunkPos) -> bool {
    world.is_chunk_loaded(pos)
        && Face::ALL.into_iter().all(|face| {
            neighbour(pos, face).is_none_or(|neighbour| world.is_chunk_loaded(neighbour))
        })
}

/// For each of the versions `seen` of the chunk at `pos`, whether it is above
/// the world's version when the chunk it comes from arrived: only a write of
/// the game's can be (ADR 0023).
pub(super) fn written_since_arrival(
    world: &crate::WorldState,
    pos: ChunkPos,
    seen: SeenVersions,
) -> [bool; 7] {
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

/// The mesher of a streamed world's drawing.
pub(super) fn mesher(drawing: ChunkDrawing) -> &'static dyn Mesher {
    // [`ChunkDrawing::in_large_world`] gives no `cubes`, which alone has none.
    drawing.mesher().unwrap_or(&BinaryGreedyMesher)
}

impl ChunkCache {
    /// Has the streamed meshes built as `drawing` is in a large world, and if
    /// that is new, every chunk listed again. What is held stays drawn.
    pub(super) fn follow_drawing(&mut self, drawing: ChunkDrawing) {
        let drawing = drawing.in_large_world();
        if drawing != self.streamed.drawing {
            self.streamed.drawing = drawing;
            self.streamed.look_at_everything();
        }
    }

    /// One frame's pass for a streamed world, centred on `center`: takes
    /// finished meshes until they reach `budget` bytes, meshes up to
    /// [`EDIT_MESHES_PER_FRAME`] edited chunks itself, which do not count
    /// towards `budget`, and submits jobs for the nearest other chunks that
    /// are out of date. Says how many meshes came into the cache.
    ///
    /// Records `mesh.chunks` (those, every call), `mesh` (the time the jobs of
    /// the results taken in the call ran, not this call's; only if any),
    /// `mesh.edits` (the time the call took to mesh edited chunks; only if
    /// any), `mesh.swap` (from the call that started a swap to the one that
    /// ends it; in the latter), `jobs.in_flight` (generating and meshing),
    /// `chunks.waiting` (the
    /// chunks that wait to be unloaded plus the entries of the streamed log not
    /// read yet) and the two `memory.*` gauges.
    ///
    /// With a time limit set, a call reads only a share of the streamed log,
    /// at least a [`CHANGE_SHARE`] of what was unread and more while the time
    /// lasts; the rest waits for the next call.
    pub(super) fn update_streamed(
        &mut self,
        world: &crate::WorldState,
        center: ChunkPos,
        budget: usize,
        metrics: &mut Metrics,
    ) -> usize {
        let mut taken = Taken::default();
        self.pass(world, center, budget, self.change_time, &mut taken);
        self.record(world, &taken, metrics);
        taken.built
    }

    /// Passes with no budget and no limit of time until every chunk that can
    /// be meshed is up to date, waiting for the jobs. Records as
    /// [`update_streamed`](Self::update_streamed), once for all of them.
    pub(super) fn finish_streamed(
        &mut self,
        world: &crate::WorldState,
        center: ChunkPos,
        metrics: &mut Metrics,
    ) -> usize {
        let mut taken = Taken::default();
        loop {
            self.pass(world, center, usize::MAX, None, &mut taken);
            // Nothing is left in flight only when nothing is left pending.
            let Some(finished) = self.streamed.group.wait_next() else {
                break;
            };
            self.accept(world, finished, &mut taken);
        }
        self.record(world, &taken, metrics);
        taken.built
    }

    fn record(&mut self, world: &crate::WorldState, taken: &Taken, metrics: &mut Metrics) {
        self.record_memory(world.inner(), metrics);
        metrics.gauge(MESH_CHUNKS, taken.built as u64);
        if let Some(time) = taken.time {
            metrics.record(MESH, time);
        }
        if let Some(time) = taken.edit_time {
            metrics.record(MESH_EDITS, time);
        }
        if let Some(time) = taken.swap_time {
            metrics.record(MESH_SWAP, time);
        }
        let in_flight =
            world.generating() + self.streamed.in_flight.len() + self.streamed.swaps.missing();
        metrics.gauge(JOBS_IN_FLIGHT, in_flight as u64);
        let waiting = self.unread(world) + world.waiting() as u64;
        metrics.gauge(CHUNKS_WAITING, waiting);
    }

    /// The entries of the log of streamed chunks not read yet; 0 before the
    /// first pass.
    fn unread(&self, world: &crate::WorldState) -> u64 {
        let end = world.streamed_log().end();
        self.streamed.read.map_or(0, |read| end - read.streamed)
    }

    /// Whether the cache looks for chunks to mesh by itself, as it has from
    /// the first pass over a streamed world on. A world never stops streaming.
    pub(super) fn is_streaming(&self) -> bool {
        self.streamed.read.is_some()
    }

    fn pass(
        &mut self,
        world: &crate::WorldState,
        center: ChunkPos,
        budget: usize,
        time: Option<Duration>,
        taken: &mut Taken,
    ) {
        while taken.bytes < budget {
            let Some(finished) = self.streamed.group.try_next() else {
                break;
            };
            self.accept(world, finished, taken);
        }
        let released = self.end_swap(world, taken);
        self.refresh(world, center, time, released);
        self.draw_edits(world, taken);
        self.submit(world);
    }

    /// Stores a result, unless the world no longer has its chunk. A result that
    /// is out of date is stored too: it is drawn while the newer one is made.
    ///
    /// But not over a mesh that shows the world as it is now. A neighbour that
    /// came and went while the job ran leaves the chunk as its entry has it,
    /// so it is not listed, and nothing would replace the older mesh.
    fn accept(&mut self, world: &crate::WorldState, finished: Finished<Meshed>, taken: &mut Taken) {
        let Meshed {
            pos,
            seen,
            registry_number,
            drawing,
            swap,
            mesh,
        } = finished.value;
        *taken.time.get_or_insert_default() += finished.time;
        // A swap's are kept in it until it has them all, and do not count
        // towards the frame's bytes.
        if let Some(number) = swap {
            self.streamed.swaps.keep(number, pos, seen, mesh);
            return;
        }
        self.streamed.in_flight.remove(&pos);
        // A reload came while it ran, and its table may lack the look of a
        // block; or the drawing changed.
        if registry_number != self.registry_number || drawing != self.streamed.drawing {
            self.streamed.overtaken.remove(&pos);
            self.streamed.outdated.push(pos);
            return;
        }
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
                drawing,
                seen,
                look: self.look,
                version: self.last_version,
                geometry: Geometry::Mesh(mesh),
            },
        );
    }

    /// Whether the geometry of the chunk at `pos` shows the versions `seen`.
    fn is_current(&self, pos: ChunkPos, seen: SeenVersions) -> bool {
        self.entries.get(&pos).is_some_and(|entry| {
            entry.drawing == self.streamed.drawing && entry.seen == seen && entry.look == self.look
        })
    }

    /// Brings `pending` and the entries up to what changed in the world, and
    /// sorts `pending` if that rechecked a chunk or the centre moved. The
    /// writes and the chunks `released` by a swap are looked at again.
    ///
    /// A write beside a swap waits (ADR 0046): its chunks are not looked at.
    ///
    /// The game's writes and the outdated results are looked at whole. What
    /// streaming changed is too with no `time`; with one, only until a
    /// [`CHANGE_SHARE`] of what was unread has been looked at and `time` has
    /// passed since the call began, and the rest waits for the next call (ADR
    /// 0044). Until then a chunk that left keeps its entry, and `pending` may
    /// hold one that is not surrounded any more.
    fn refresh(
        &mut self,
        world: &crate::WorldState,
        center: ChunkPos,
        time: Option<Duration>,
        released: Released,
    ) {
        let clock = time.map(|limit| (Stopwatch::start(), limit));
        let (streamed_log, written_log) = (world.streamed_log(), world.written_log());
        let ends = Read {
            streamed: streamed_log.end(),
            written: written_log.end(),
        };
        let unread = self.streamed.read.and_then(|read| {
            let streamed = streamed_log.since(read.streamed)?;
            Some((read, streamed, written_log.since(read.written)?))
        });
        let outdated = std::mem::take(&mut self.streamed.outdated);
        let (rechecked, read) = match unread {
            // Which looks at the outdated ones too.
            None => {
                // A log overrun too.
                self.streamed.swaps.forget();
                self.scan(world);
                (true, ends)
            }
            Some((read, mut streamed, written)) => {
                let writes = self.streamed.swaps.admit(written.chain(released.writes));
                // A chunk listed before its write had to wait must not be
                // drawn, here or by a job.
                self.unlist_held();
                let changes = writes.into_iter().chain(outdated).chain(released.again);
                let mut rechecked = self.recheck(world, changes);
                let share = (ends.streamed - read.streamed) / CHANGE_SHARE;
                let mut next = read.streamed;
                while next < ends.streamed {
                    let part = (ends.streamed - next).min(CHANGES_PER_PART as u64);
                    rechecked |= self.recheck(world, streamed.by_ref().take(part as usize));
                    next += part;
                    if next - read.streamed >= share
                        && clock
                            .as_ref()
                            .is_some_and(|(clock, limit)| clock.elapsed() >= *limit)
                    {
                        break;
                    }
                }
                let read = Read {
                    streamed: next,
                    ..ends
                };
                (rechecked, read)
            }
        };
        self.streamed.read = Some(read);
        if rechecked || self.streamed.center != Some(center) {
            self.streamed.center = Some(center);
            self.streamed.pending.sort_unstable_by_key(|&(pos, _)| {
                // In `i128`: the world may still hold chunks far from a centre
                // that has just jumped, and the squares pass `i64`.
                let dx = i128::from(pos.x() - center.x());
                let dy = i128::from(pos.y() - center.y());
                let dz = i128::from(pos.z() - center.z());
                (dx * dx + dy * dy + dz * dz, pos)
            });
        }
    }

    /// Looks at every chunk of the world, and drops the entry of every one it
    /// does not hold.
    fn scan(&mut self, world: &crate::WorldState) {
        #[cfg(test)]
        {
            self.streamed.scans += 1;
        }
        let inner = world.inner();
        self.entries.retain(|pos| inner.chunk(pos).is_some());
        self.streamed.pending.clear();
        for (pos, _) in inner.chunks() {
            self.check(world, pos);
        }
    }

    /// Looks again at each of `changes` and its six neighbours, which are all
    /// a change to a chunk can put out of date, or make ready or not. Says
    /// whether there was any.
    fn recheck(
        &mut self,
        world: &crate::WorldState,
        changes: impl Iterator<Item = ChunkPos>,
    ) -> bool {
        let mut positions = Vec::new();
        for pos in changes {
            positions.push(pos);
            positions.extend(
                Face::ALL
                    .into_iter()
                    .filter_map(|face| neighbour(pos, face)),
            );
        }
        if positions.is_empty() {
            return false;
        }
        positions.sort_unstable();
        positions.dedup();
        self.streamed
            .pending
            .retain(|(pos, _)| positions.binary_search(pos).is_err());
        for pos in positions {
            self.check(world, pos);
        }
        true
    }

    /// Looks at the chunk at `pos`, which is not in `pending`: drops its entry
    /// if the world holds none, and if it is surrounded and out of date, gives
    /// it its empty mesh when buried or lists it otherwise. One not surrounded
    /// keeps what it has. So does one a swap or a waiting write holds, which
    /// is looked at again when the swap ends, but not its entry if the world
    /// holds no chunk. A buried chunk that a write of the game's changed is
    /// listed, so that it waits for the others that write put out of date.
    fn check(&mut self, world: &crate::WorldState, pos: ChunkPos) {
        let inner = world.inner();
        let Some(chunk) = inner.chunk(pos) else {
            self.entries.remove(pos);
            return;
        };
        if self.streamed.swaps.holds(pos) || !surrounded(world, pos) {
            return;
        }
        let view = ChunkView::new(inner, &self.table, pos);
        let seen = seen_versions(chunk, view.as_ref());
        if self.is_current(pos, seen) {
            return;
        }
        let written = written_since_arrival(world, pos, seen);
        if view.is_some_and(|view| view.is_buried())
            && !self.changed_by_writes(pos, seen, written).contains(&true)
        {
            // A new version, with nothing to mesh: what the entry held goes.
            self.last_version += 1;
            let entry = Entry {
                drawing: self.streamed.drawing,
                seen,
                look: self.look,
                version: self.last_version,
                geometry: Geometry::Mesh(ChunkMesh::new()),
            };
            self.entries.insert(pos, entry);
            // A job from before would bring back what is hidden now.
            if self.streamed.in_flight.contains(&pos) {
                self.streamed.overtaken.insert(pos);
            }
            return;
        }
        self.streamed.pending.push((pos, written.contains(&true)));
    }

    /// For each of the versions `seen` of the chunk at `pos`, whether a write
    /// of the game's (`written`, from [`written_since_arrival`]) is what its
    /// geometry lacks: the version differs from what it shows and is the
    /// game's, or, with no geometry yet, the game wrote to the chunk itself. A
    /// chunk that streaming brought and that is not drawn is left to the jobs,
    /// even beside an edited one (ADR 0023).
    pub(super) fn changed_by_writes(
        &self,
        pos: ChunkPos,
        seen: SeenVersions,
        written: [bool; 7],
    ) -> [bool; 7] {
        match self.entries.get(&pos) {
            Some(entry) => std::array::from_fn(|i| written[i] && seen[i] != entry.seen[i]),
            None => std::array::from_fn(|i| i == 0 && written[0]),
        }
    }

    /// Submits jobs for the pending chunks, up to [`MAX_MESHING`] in flight.
    fn submit(&mut self, world: &crate::WorldState) {
        let mut pending = std::mem::take(&mut self.streamed.pending);
        pending.retain(|&(pos, _)| {
            if self.streamed.in_flight.len() >= MAX_MESHING
                || self.streamed.in_flight.contains(&pos)
            {
                return true;
            }
            // Asked again: a neighbour may have left since the chunk was
            // listed, with its entry not read yet, and the mesh would show
            // the faces between them for good. The neighbour's return lists
            // the chunk again.
            if !surrounded(world, pos) {
                return false;
            }
            let table = Arc::clone(&self.table);
            let Some(snapshot) = ChunkSnapshot::new(world.inner(), table, pos) else {
                return false;
            };
            let view = snapshot.view();
            let seen = seen_versions(view.chunk(), Some(&view));
            if !self.is_current(pos, seen) {
                self.streamed.in_flight.insert(pos);
                let registry_number = self.registry_number;
                let drawing = self.streamed.drawing;
                let job = MeshChunk { snapshot, drawing };
                self.streamed
                    .group
                    .submit_portable(job, move |mesh| Meshed {
                        pos,
                        seen,
                        registry_number,
                        drawing,
                        swap: None,
                        mesh,
                    });
            }
            false
        });
        self.streamed.pending = pending;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use hive_diagnostics::Instant;
    use hive_mesh::{BlockTable, CullingMesher, FaceLook, NO_TEXTURE};
    use hive_render::{ChunkGeometry, SceneChunk};
    use hive_world::{BlockProperties, RegistryBuilder};

    use super::*;
    use crate::client::drawing::ChunkSettings;
    use crate::client::panel::{CHUNKS, MEMORY_BLOCKS_KIB, MEMORY_MESHES_KIB};
    use crate::convert::api_block;
    use crate::{BlockId, Land, StreamArea, TerrainDef, WorldGenDef, WorldPos};

    /// A streamed world and its cache, on two inline pools, so that a test
    /// decides when a chunk is generated and when it is meshed.
    pub(in crate::client::chunks) struct Fixture {
        pub(in crate::client::chunks) world_jobs: Jobs,
        pub(in crate::client::chunks) mesh_jobs: Jobs,
        pub(in crate::client::chunks) world: crate::WorldState,
        pub(in crate::client::chunks) cache: ChunkCache,
        pub(in crate::client::chunks) rocks: [BlockId; 2],
    }

    /// Terrain of `rock` with its top at about `base` blocks.
    pub(in crate::client::chunks) fn terrain(
        rock: BlockId,
        base: f32,
        amplitude: f32,
    ) -> WorldGenDef {
        WorldGenDef {
            seed: 1,
            land: Land::Hills(TerrainDef {
                base_height: base,
                amplitude,
                wavelength: 64.0,
                octaves: 2,
                roughness: 0.5,
                soil_depth: 3,
                surface: rock,
                soil: rock,
                rock,
            }),
            stages: Vec::new(),
        }
    }

    /// Flat terrain far above the centre, so that every chunk is full, and so
    /// buried: none needs a job.
    pub(in crate::client::chunks) fn solid(rock: BlockId) -> WorldGenDef {
        terrain(rock, 1000.0, 0.0)
    }

    /// Flat ground through the middle of the chunks of height 0: those have a
    /// surface to draw, the ones below are rock and the ones above air.
    pub(in crate::client::chunks) fn ground(rock: BlockId) -> WorldGenDef {
        terrain(rock, 15.0, 0.0)
    }

    /// Hills through the chunks of height 0, so that there are borders to get
    /// wrong.
    fn hills(rock: BlockId) -> WorldGenDef {
        terrain(rock, 24.0, 16.0)
    }

    /// An area around the chunk `(x, y, z)`.
    pub(in crate::client::chunks) fn around(x: i64, y: i64, z: i64, radius: u32) -> StreamArea {
        StreamArea {
            center: WorldPos::new(x * 32 + 1, y * 32, z * 32 + 1),
            radius,
        }
    }

    pub(in crate::client::chunks) fn chunk(x: i64, y: i64, z: i64) -> ChunkPos {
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
    pub(in crate::client::chunks) fn inside(reach: i64) -> Vec<ChunkPos> {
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
        pub(in crate::client::chunks) fn new() -> Self {
            let mut builder = RegistryBuilder::new();
            let rocks = ["test:red", "test:blue"].map(|name| {
                let properties = BlockProperties {
                    color: [0.5; 3],
                    opaque: true,
                    textures: None,
                };
                api_block(builder.register(name, properties).expect("a new name"))
            });
            let registry = builder.build();
            let world_jobs = Jobs::inline();
            let mesh_jobs = Jobs::inline();
            let cache = ChunkCache::new(&registry, &mesh_jobs);
            Self {
                world: crate::WorldState::new(registry, &world_jobs),
                world_jobs,
                mesh_jobs,
                cache,
                rocks,
            }
        }

        /// What a tick does around `Game::tick`, which here streams `def`.
        pub(in crate::client::chunks) fn tick(&mut self, def: &WorldGenDef, area: StreamArea) {
            self.world.receive_chunks();
            self.world.stream(def, &area).expect("valid");
            self.world.update_stream();
        }

        /// Streams and loads everything.
        pub(in crate::client::chunks) fn load(&mut self, def: &WorldGenDef, area: StreamArea) {
            self.tick(def, area);
            self.world.finish_loading();
        }

        /// One frame's update of the cache.
        pub(in crate::client::chunks) fn update(&mut self) -> usize {
            self.update_within(UPLOAD_BYTES_PER_FRAME)
        }

        fn update_within(&mut self, budget: usize) -> usize {
            let center = self.world.stream_center().expect("streaming");
            let mut metrics = Metrics::new();
            self.cache
                .update_streamed(&self.world, center, budget, &mut metrics)
        }

        /// The entries of the log of streamed chunks not read yet.
        fn unread(&self) -> u64 {
            self.cache.unread(&self.world)
        }

        /// How far the world's two logs go.
        fn log_ends(&self) -> [u64; 2] {
            [
                self.world.streamed_log().end(),
                self.world.written_log().end(),
            ]
        }

        /// Whether a swap waits for its jobs.
        pub(in crate::client::chunks) fn swapping(&self) -> bool {
            self.cache.streamed.swaps.is_running()
        }

        /// Runs frames, meshing all that is submitted, until nothing is left,
        /// and says how many meshes came in.
        pub(in crate::client::chunks) fn mesh_all(&mut self) -> usize {
            let mut built = 0;
            loop {
                built += self.update_within(usize::MAX);
                if self.cache.streamed.in_flight.is_empty()
                    && !self.swapping()
                    && self.unread() == 0
                {
                    assert!(self.cache.streamed.pending.is_empty());
                    return built;
                }
                self.mesh_jobs.run_pending(Duration::MAX);
            }
        }

        pub(in crate::client::chunks) fn cached(&self) -> Vec<ChunkPos> {
            self.cache.entries.keys().copied().collect()
        }

        /// The chunks with an entry whose mesh has something to draw.
        fn drawn(&self) -> Vec<ChunkPos> {
            let mut chunks = self.cached();
            chunks.retain(|&pos| !self.mesh_of(pos).is_empty());
            chunks
        }

        pub(in crate::client::chunks) fn buried(&self, pos: ChunkPos) -> bool {
            ChunkView::new(self.world.inner(), &self.cache.table, pos)
                .expect("the chunk")
                .is_buried()
        }

        /// The chunks of `ball(reach)` that the world holds.
        fn held(&self, chunks: Vec<ChunkPos>) -> Vec<ChunkPos> {
            let world = self.world.inner();
            chunks
                .into_iter()
                .filter(|&pos| world.chunk(pos).is_some())
                .collect()
        }

        fn version_of(&self, pos: ChunkPos) -> Option<u64> {
            self.cache.entries.get(&pos).map(|entry| entry.version)
        }

        /// The mesh of the chunk at `pos` as the world is now, in the
        /// cache's drawing.
        pub(in crate::client::chunks) fn mesh_in_place(&self, pos: ChunkPos) -> ChunkMesh {
            self.mesh_by(mesher(self.cache.streamed.drawing), pos)
        }

        fn mesh_by(&self, mesher: &dyn Mesher, pos: ChunkPos) -> ChunkMesh {
            let table = BlockTable::new(self.world.inner().registry());
            let view = ChunkView::new(self.world.inner(), &table, pos).expect("the chunk");
            let mut mesh = ChunkMesh::new();
            mesher.mesh(&view, &mut mesh);
            mesh
        }

        pub(in crate::client::chunks) fn mesh_of(&self, pos: ChunkPos) -> &ChunkMesh {
            match &self.cache.entries[&pos].geometry {
                Geometry::Mesh(mesh) => mesh,
                Geometry::Cubes(_) => panic!("cubes in a streamed world"),
            }
        }
    }

    /// The registry of the fixture's two rocks in these colors, and with
    /// `extra` blocks after them.
    pub(in crate::client::chunks) fn rocks_colored(
        colors: [f32; 2],
        extra: &[&str],
    ) -> hive_world::BlockRegistry {
        let mut builder = RegistryBuilder::new();
        let names = ["test:red", "test:blue"].into_iter().zip(colors);
        for (name, color) in names.chain(extra.iter().map(|&name| (name, 0.25))) {
            let properties = BlockProperties {
                color: [color; 3],
                opaque: true,
                textures: None,
            };
            builder.register(name, properties).expect("a new name");
        }
        builder.build()
    }

    /// One frame of the window's update, which follows the registry.
    pub(in crate::client::chunks) fn frame(f: &mut Fixture) -> usize {
        f.cache
            .update(&f.world, ChunkSettings::default(), &mut Metrics::new())
    }

    /// One frame of the window's update with the panel asking for `drawing`.
    pub(in crate::client::chunks) fn frame_as(f: &mut Fixture, drawing: ChunkDrawing) -> usize {
        let settings = ChunkSettings::drawing(drawing);
        f.cache.update(&f.world, settings, &mut Metrics::new())
    }

    /// Frames until nothing is left to mesh.
    pub(in crate::client::chunks) fn settle(f: &mut Fixture) {
        settle_as(f, ChunkDrawing::default());
    }

    pub(in crate::client::chunks) fn settle_as(f: &mut Fixture, drawing: ChunkDrawing) {
        frame_as(f, drawing);
        while !f.cache.streamed.in_flight.is_empty() || f.swapping() {
            f.mesh_jobs.run_pending(Duration::MAX);
            frame_as(f, drawing);
        }
        assert!(f.cache.streamed.pending.is_empty());
    }

    /// Every chunk with something to draw shows the world as it is.
    pub(in crate::client::chunks) fn assert_all_fresh(f: &Fixture) {
        for pos in f.drawn() {
            assert_eq!(f.mesh_of(pos), &f.mesh_in_place(pos), "{pos:?}");
        }
    }

    #[test]
    fn a_meshing_job_from_its_bytes_gives_what_running_it_gives() {
        let mut f = Fixture::new();
        let rock = f.rocks[0];
        f.load(&hills(rock), around(0, 0, 0, 2));
        let world = f.world.inner();
        let table = Arc::new(BlockTable::new(world.registry()));
        // Chunks stored as one block, mixed ones, and ones with a neighbour
        // missing, all of which the loaded ball has.
        let (mut uniform, mut mixed, mut missing, mut quads) = (0, 0, 0, 0);
        for (pos, chunk) in world.chunks() {
            match chunk.uniform() {
                Some(_) => uniform += 1,
                None => mixed += 1,
            }
            for drawing in [ChunkDrawing::CullingMesh, ChunkDrawing::GreedyMesh] {
                let snapshot = ChunkSnapshot::new(world, Arc::clone(&table), pos).expect("loaded");
                let view = snapshot.view();
                missing += usize::from(Face::ALL.iter().any(|&f| view.neighbour(f).is_none()));
                let job = MeshChunk { snapshot, drawing };
                let mut bytes = Vec::new();
                job.encode(&mut bytes);
                let sent = MeshChunk::decode(&bytes);
                assert_eq!(sent.drawing, drawing);

                let mesh = sent.run();
                bytes.clear();
                MeshChunk::encode_output(&mesh, &mut bytes);
                let back = MeshChunk::decode_output(&bytes);
                // Not `assert_eq!`: it would print thousands of quads.
                assert!(back == job.run(), "{drawing:?} at {pos:?}");
                quads += back.quad_count();
            }
        }
        assert!(uniform > 0 && mixed > 0 && missing > 0 && quads > 0);
    }

    #[test]
    fn a_changed_look_remeshes_everything_while_the_old_meshes_are_drawn() {
        let mut f = Fixture::new();
        f.load(&hills(f.rocks[0]), around(0, 0, 0, 2));
        settle(&mut f);
        let drawn = f.drawn();
        assert!(drawn.len() > 3, "{drawn:?}");
        let old: Vec<ChunkMesh> = drawn.iter().map(|&pos| f.mesh_of(pos).clone()).collect();

        f.world.reload(rocks_colored([0.75, 0.5], &[]), 0, &[], &[]);
        frame(&mut f);
        // No job has run: everything is drawn as before.
        assert_eq!(f.drawn(), drawn);
        for (&pos, old) in drawn.iter().zip(&old) {
            assert_eq!(f.mesh_of(pos), old, "{pos:?}");
        }
        assert!(!f.cache.streamed.in_flight.is_empty());

        settle(&mut f);
        assert_all_fresh(&f);
        assert_ne!(f.mesh_of(drawn[0]), &old[0]);
    }

    #[test]
    fn a_new_mesher_remeshes_everything_while_every_chunk_is_drawn() {
        let mut f = Fixture::new();
        f.load(&hills(f.rocks[0]), around(0, 0, 0, 2));
        // Not the default, so that the first change below is one.
        settle_as(&mut f, ChunkDrawing::CullingMesh);
        let drawn = f.drawn();
        assert!(drawn.len() > 3, "{drawn:?}");
        let surrounded = f.held(inside(3));

        // There and back, so that each mesher replaces the other. `cubes` and
        // `naive` are `greedy` here.
        for (asked, mesher) in [
            (ChunkDrawing::GreedyMesh, &BinaryGreedyMesher as &dyn Mesher),
            (ChunkDrawing::CullingMesh, &CullingMesher),
            (ChunkDrawing::Cubes, &BinaryGreedyMesher),
            (ChunkDrawing::CullingMesh, &CullingMesher),
            (ChunkDrawing::NaiveMesh, &BinaryGreedyMesher),
        ] {
            let old: Vec<ChunkMesh> = drawn.iter().map(|&pos| f.mesh_of(pos).clone()).collect();
            frame_as(&mut f, asked);
            // No job of the new mesher has run: all is drawn as before.
            for (&pos, old) in drawn.iter().zip(&old) {
                assert_eq!(f.mesh_of(pos), old, "{asked:?} {pos:?}");
            }
            // A job a frame: each chunk has its old mesh or the new one.
            while !f.cache.streamed.in_flight.is_empty() {
                f.mesh_jobs.run_one();
                frame_as(&mut f, asked);
                for (&pos, old) in drawn.iter().zip(&old) {
                    let mesh = f.mesh_of(pos);
                    assert!(
                        mesh == old || *mesh == f.mesh_by(mesher, pos),
                        "{asked:?} {pos:?}"
                    );
                    assert!(!mesh.is_empty(), "{asked:?} {pos:?}");
                }
            }
            assert!(f.cache.streamed.pending.is_empty());
            for &pos in &surrounded {
                assert_eq!(*f.mesh_of(pos), f.mesh_by(mesher, pos), "{asked:?} {pos:?}");
            }
            // The two meshers differ on hills, so the change was seen.
            assert!(
                drawn
                    .iter()
                    .zip(&old)
                    .all(|(&pos, old)| f.mesh_of(pos) != old)
            );
        }
    }

    #[test]
    fn a_job_of_the_old_mesher_finishing_late_is_dropped_and_made_again() {
        let mut f = Fixture::new();
        f.load(&hills(f.rocks[0]), around(0, 0, 0, 2));
        frame_as(&mut f, ChunkDrawing::CullingMesh);
        // Meshed by the old mesher, and not taken yet.
        f.mesh_jobs.run_pending(Duration::MAX);
        while f.mesh_jobs.run_one() {}
        let in_flight = f.cache.streamed.in_flight.clone();
        assert!(!in_flight.is_empty());

        assert_eq!(frame_as(&mut f, ChunkDrawing::GreedyMesh), 0);
        // Nothing of those results is drawn, and each has a new job.
        for &pos in &in_flight {
            assert!(!f.cache.entries.contains_key(&pos), "{pos:?}");
            assert!(f.cache.streamed.in_flight.contains(&pos), "{pos:?}");
        }
        settle_as(&mut f, ChunkDrawing::GreedyMesh);
        assert_all_fresh(&f);
        assert!(in_flight.iter().all(|pos| f.cached().contains(pos)));
    }

    #[test]
    fn an_edit_is_meshed_in_the_frame_by_the_current_mesher() {
        let mut f = Fixture::new();
        f.load(&ground(f.rocks[0]), around(0, 0, 0, 2));
        settle(&mut f);
        // A block placed above the ground, and then removed.
        for (drawing, id) in [
            (ChunkDrawing::GreedyMesh, f.rocks[1]),
            (ChunkDrawing::CullingMesh, BlockId::AIR),
        ] {
            settle_as(&mut f, drawing);
            let pos = chunk(0, 0, 0);
            let version = f.version_of(pos);
            f.world
                .set_block(WorldPos::new(5, 20, 5), id)
                .expect("loaded");
            // The frame's own mesh: no job has run.
            assert_eq!(frame_as(&mut f, drawing), 1, "{drawing:?}");
            assert_ne!(f.version_of(pos), version);
            let mesher = drawing.mesher().expect("a mesh");
            assert_eq!(*f.mesh_of(pos), f.mesh_by(mesher, pos), "{drawing:?}");
        }
    }

    #[test]
    fn a_mesh_made_with_the_old_table_is_not_kept() {
        for colors in [[0.75, 0.5], [0.5, 0.5]] {
            let mut f = Fixture::new();
            f.load(&hills(f.rocks[0]), around(0, 0, 0, 2));
            frame(&mut f);
            // Made with the old table, and not taken yet.
            f.mesh_jobs.run_pending(Duration::MAX);
            let in_flight = f.cache.streamed.in_flight.clone();
            assert!(!in_flight.is_empty());

            f.world
                .reload(rocks_colored(colors, &["test:new"]), 0, &[], &[]);
            frame(&mut f);
            // Nothing of those results is drawn, and each has a new job.
            for &pos in &in_flight {
                assert!(!f.cache.entries.contains_key(&pos), "{pos:?}");
                assert!(f.cache.streamed.in_flight.contains(&pos), "{pos:?}");
            }
            settle(&mut f);
            assert_all_fresh(&f);
            assert!(in_flight.iter().all(|pos| f.cached().contains(pos)));
        }
    }

    #[test]
    fn a_block_only_added_has_its_look_and_nothing_else_is_meshed() {
        let mut f = Fixture::new();
        f.load(&ground(f.rocks[0]), around(0, 0, 0, 2));
        settle(&mut f);
        let versions: Vec<_> = f.cached().iter().map(|&pos| f.version_of(pos)).collect();

        let registry = rocks_colored([0.5, 0.5], &["test:new"]);
        let new = api_block(registry.id("test:new").expect("declared"));
        f.world.reload(registry, 0, &[], &[]);
        assert_eq!(frame(&mut f), 0);
        assert!(f.cache.streamed.in_flight.is_empty());
        let after: Vec<_> = f.cached().iter().map(|&pos| f.version_of(pos)).collect();
        assert_eq!(after, versions);

        f.world
            .set_block(WorldPos::new(5, 20, 5), new)
            .expect("loaded");
        assert_eq!(frame(&mut f), 1);
        let mesh = f.mesh_of(chunk(0, 0, 0));
        assert_eq!(mesh, &f.mesh_in_place(chunk(0, 0, 0)));
        // As the mesh holds it (ADR 0042).
        let color = FaceLook::new([0.25; 3], NO_TEXTURE).color();
        assert!(
            mesh.quads
                .iter()
                .any(|quad| quad.look().color().map(f32::to_bits) == color.map(f32::to_bits)),
            "the new block is drawn in its color"
        );
    }

    #[test]
    fn each_chunk_of_a_view_is_meshed_once_while_it_loads() {
        let mut f = Fixture::new();
        let def = hills(f.rocks[0]);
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
        assert_eq!(f.cached(), f.held(inside(3)));
        // Every one by a job but the buried ones, which take none.
        let meshed = f.cached().into_iter().filter(|&pos| !f.buried(pos));
        assert_eq!(built, meshed.count());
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
        // As below: the chunk above the centre is absent in one and holds
        // ground in the other.
        let low = terrain(f.rocks[0], 31.0, 0.0);
        let area = around(0, 0, 0, 2);
        let centre = chunk(0, 0, 0);
        f.load(&low, area);
        f.update();
        let before = f.mesh_in_place(centre);
        // The job has the neighbours as they were.
        f.load(&terrain(f.rocks[0], 47.0, 0.0), area);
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
        // Full to the top of the centre's chunk with air above, and ground in
        // the chunk above too: the centre is the same in both, and only its
        // neighbour above comes and goes.
        let low = terrain(f.rocks[0], 31.0, 0.0);
        let high = terrain(f.rocks[0], 47.0, 0.0);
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
        // A write is looked at alone, with no scan either.
        f.world
            .set_block(WorldPos::new(5, 31, 5), BlockId::AIR)
            .expect("loaded");
        assert!(f.update() > 0);
        assert_eq!(f.cache.streamed.scans, scans);
    }

    #[test]
    fn a_finished_cache_holds_the_meshes_made_in_place() {
        let mut f = Fixture::new();
        let def = hills(f.rocks[0]);
        f.load(&def, around(0, 0, 0, 3));
        let settings = ChunkSettings::drawing(ChunkDrawing::Cubes);
        let mut metrics = Metrics::new();
        let built = f.cache.finish(&f.world, settings, &mut metrics);
        metrics.end_frame(Instant::now());
        assert!(metrics.timing(CHUNKS).is_some());
        let expected = f.held(inside(4));
        assert!(expected.iter().any(|pos| pos.y() < 0));
        assert!(expected.iter().any(|pos| pos.y() >= 0));
        assert_eq!(f.cached(), expected);
        let jobs = expected.iter().filter(|&&pos| !f.buried(pos)).count();
        assert!(jobs < expected.len(), "some are buried");
        assert_eq!(built, jobs);
        for pos in expected {
            assert_eq!(f.mesh_of(pos), &f.mesh_in_place(pos), "{pos:?}");
        }
        // Greedy meshes, though the settings ask for cubes.
        let drawing = f.cache.streamed.drawing;
        assert_eq!(drawing, ChunkDrawing::GreedyMesh);
        let is_mesh = |c: &SceneChunk<'_>| matches!(c.geometry, ChunkGeometry::Mesh(_));
        assert!(f.cache.scene_chunks().iter().all(is_mesh));
    }

    #[test]
    fn a_chunk_that_left_the_world_is_dropped_with_its_late_mesh() {
        let mut f = Fixture::new();
        let rocks = f.rocks;
        f.load(&ground(rocks[0]), around(0, 0, 0, 2));
        f.mesh_all();
        assert!(f.cached().contains(&chunk(0, 0, 0)));
        // A job for the centre, then the world moves away before it is taken.
        f.load(&ground(rocks[1]), around(0, 0, 0, 2));
        f.update();
        assert!(f.cache.streamed.in_flight.contains(&chunk(0, 0, 0)));
        f.load(&ground(rocks[1]), around(20, 0, 0, 2));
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
        f.load(&ground(f.rocks[0]), around(0, 0, 0, 1));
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
        assert_eq!(gauge(&metrics, CHUNKS_WAITING), Some(0));
        // `ground` has its surface inside the chunks of height 0, some of which
        // the area holds, so a mesh has faces and the gauge is above 0.
        assert!(gauge(&metrics, MEMORY_MESHES_KIB) > Some(0));
        let arrays = f.world.inner().chunks().map(|(_, c)| c.heap_bytes());
        let blocks = arrays.sum::<usize>().div_ceil(1024) as u64;
        assert_eq!(gauge(&metrics, MEMORY_BLOCKS_KIB), Some(blocks));
    }

    #[test]
    fn the_bytes_of_the_geometry_follow_meshing_editing_drawing_and_unloading() {
        let mut f = Fixture::new();
        let rocks = f.rocks;
        let ground = ground(rocks[0]);
        let check = |f: &Fixture, step: &str| {
            let added_up = f.cache.entries.added_up();
            assert_eq!(f.cache.entries.heap_bytes(), added_up, "{step}");
            added_up
        };
        f.load(&ground, around(0, 0, 0, 3));
        f.update();
        check(&f, "jobs in flight");
        f.mesh_all();
        let meshed = check(&f, "meshed");
        assert!(meshed > 0);

        // Blocks apart from each other: more faces, in the frame's own mesh.
        for x in 0..8 {
            f.world
                .set_block(WorldPos::new(2 * x, 30, 5), rocks[1])
                .expect("loaded");
        }
        assert!(f.update() > 0);
        assert!(check(&f, "edited") > meshed);

        frame_as(&mut f, ChunkDrawing::CullingMesh);
        check(&f, "a changed drawing, its jobs in flight");
        settle_as(&mut f, ChunkDrawing::CullingMesh);
        check(&f, "a changed drawing");

        // Some chunks leave a tick at a time, and their entries with them.
        let entries = f.cache.entries.len();
        f.tick(&ground, around(100, 0, 0, 3));
        f.update();
        assert!(f.cache.entries.len() < entries);
        check(&f, "some unloaded");
        f.world.finish_loading();
        f.mesh_all();
        check(&f, "all unloaded");
        assert!(f.cached().iter().all(|pos| pos.x() > 90));
    }

    #[test]
    fn a_frame_records_how_many_chunks_wait_to_leave() {
        let mut f = Fixture::new();
        let ground = ground(f.rocks[0]);
        f.load(&ground, around(0, 0, 0, 4));
        // One tick after a jump: some have left and the rest wait.
        f.tick(&ground, around(100, 0, 0, 4));
        let waiting = f.world.waiting() as u64;
        assert!(waiting > 0);
        let mut metrics = Metrics::new();
        f.cache
            .update(&f.world, ChunkSettings::default(), &mut metrics);
        metrics.end_frame(Instant::now());
        let recorded = metrics
            .gauges()
            .find(|&(metric, _)| metric == CHUNKS_WAITING)
            .map(|(_, stats)| stats.last);
        assert_eq!(recorded, Some(waiting));
    }

    /// One frame's update that is allowed no meshing job: how many meshes came
    /// in, and whether `mesh.edits` was timed.
    pub(in crate::client::chunks) fn edit_frame(f: &mut Fixture) -> (usize, bool) {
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
    pub(in crate::client::chunks) fn rebuilt(
        f: &Fixture,
        before: &[(ChunkPos, u64)],
    ) -> Vec<ChunkPos> {
        f.cached()
            .into_iter()
            .filter(|&pos| !before.contains(&(pos, f.version_of(pos).expect("cached"))))
            .collect()
    }

    pub(in crate::client::chunks) fn versions(f: &Fixture) -> Vec<(ChunkPos, u64)> {
        f.cache
            .entries
            .iter()
            .map(|(&pos, entry)| (pos, entry.version))
            .collect()
    }

    pub(in crate::client::chunks) fn assert_fresh(f: &Fixture) {
        for pos in f.cached() {
            assert_eq!(f.mesh_of(pos), &f.mesh_in_place(pos), "{pos:?}");
        }
    }

    pub(in crate::client::chunks) fn edit(f: &mut Fixture, x: i64, y: i64, z: i64, id: BlockId) {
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
        f.load(&ground(f.rocks[0]), around(0, 0, 0, 2));
        // No entry yet, and the edit is on the border of two chunks.
        edit(&mut f, 0, 14, 5, BlockId::AIR);
        assert_eq!(edit_frame(&mut f), (1, true));
        assert_eq!(f.drawn(), [chunk(0, 0, 0)]);
        assert!(f.cache.streamed.in_flight.contains(&chunk(-1, 0, 0)));
        f.mesh_all();
        assert_fresh(&f);
    }

    #[test]
    fn a_job_from_before_an_edit_does_not_replace_the_newer_mesh() {
        let mut f = Fixture::new();
        let def = ground(f.rocks[0]);
        let area = around(0, 0, 0, 2);
        f.load(&def, area);
        f.update();
        // The one whose neighbour along x can leave while it stays loaded.
        let edge = chunk(2, 0, 0);
        assert!(f.cache.streamed.in_flight.contains(&edge));
        let before = f.mesh_in_place(edge);
        edit(&mut f, 2 * 32 + 5, 14, 5, BlockId::AIR);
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

        // The job of `edge` in flight is older than the edit, and no newer one
        // exists when its result is taken.
        f.mesh_jobs.run_pending(Duration::MAX);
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

    /// What the cache holds: each entry and its version, and the listed chunks.
    type Held = (Vec<(ChunkPos, u64)>, Vec<(ChunkPos, bool)>);

    /// What [`ChunkCache`] holds once it has rechecked what changed, and what
    /// it would hold had it looked at every chunk instead.
    fn rechecked_and_scanned(f: &mut Fixture) -> [Held; 2] {
        // No job is left to take, so that both list from the same entries.
        f.mesh_jobs.run_pending(Duration::MAX);
        while f.mesh_jobs.run_one() {}
        let mut taken = Taken::default();
        while let Some(finished) = f.cache.streamed.group.try_next() {
            f.cache.accept(&f.world, finished, &mut taken);
        }
        let center = f.world.stream_center().expect("streaming");
        let held = |f: &Fixture| {
            let mut pending = f.cache.streamed.pending.clone();
            // One listed while in flight that its result brought up to date:
            // the next submission drops it.
            pending.retain(|&(pos, _)| {
                let view = ChunkView::new(f.world.inner(), &f.cache.table, pos).expect("listed");
                !f.cache
                    .is_current(pos, seen_versions(view.chunk(), Some(&view)))
            });
            (versions(f), pending)
        };
        f.cache.refresh(&f.world, center, None, Released::default());
        let rechecked = held(f);
        f.cache.streamed.read = None;
        f.cache.refresh(&f.world, center, None, Released::default());
        [rechecked, held(f)]
    }

    #[test]
    fn what_is_rechecked_is_what_a_scan_of_every_chunk_finds() {
        let mut f = Fixture::new();
        let rocks = f.rocks;
        let defs = [
            hills(rocks[0]),
            ground(rocks[1]),
            terrain(rocks[0], -100.0, 0.0),
            solid(rocks[1]),
        ];
        // A xorshift: the same run every time, with no dependency.
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut random = move |below: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % below
        };
        let (mut def, mut centre) = (0, [0_i64; 3]);
        let mut listed = 0;
        for round in 0..150 {
            for _ in 0..=random(3) {
                if random(12) == 0 {
                    def = random(defs.len() as u64) as usize;
                }
                if random(4) == 0 {
                    let axis = random(3) as usize;
                    centre[axis] = (centre[axis] + random(3) as i64 - 1).clamp(-2, 2);
                }
                let [x, y, z] = centre;
                f.tick(&defs[def], around(x, y, z, 2));
                for _ in 0..random(60) {
                    f.world_jobs.run_one();
                }
                for _ in 0..random(4) {
                    let mut at = |c: i64| c * 32 + random(64) as i64 - 16;
                    let pos = WorldPos::new(at(x), at(y), at(z));
                    let id = [BlockId::AIR, rocks[0]][random(2) as usize];
                    // Refused where nothing is loaded.
                    let _ = f.world.set_block(pos, id);
                }
            }
            // Frames that submit and take jobs, so that entries are stale and
            // in flight across the changes.
            if random(2) == 0 {
                f.update();
                for _ in 0..random(40) {
                    f.mesh_jobs.run_one();
                }
            }
            if random(3) == 0 {
                let [rechecked, scanned] = rechecked_and_scanned(&mut f);
                listed += scanned.1.len();
                assert_eq!(rechecked, scanned, "round {round}");
            }
        }
        assert!(listed > 0);
        f.world.finish_loading();
        let mut metrics = Metrics::new();
        let center = f.world.stream_center().expect("streaming");
        f.cache.finish_streamed(&f.world, center, &mut metrics);
        for pos in f.held(ball_around(centre, 3)) {
            let surrounded = surrounded(&f.world, pos);
            if surrounded {
                assert_eq!(f.mesh_of(pos), &f.mesh_in_place(pos), "{pos:?}");
            }
        }
    }

    /// The chunks of `ball(reach)`, around `centre`.
    fn ball_around(centre: [i64; 3], reach: i64) -> Vec<ChunkPos> {
        let [x, y, z] = centre;
        ball(reach)
            .into_iter()
            .map(|c| chunk(c.x() + x, c.y() + y, c.z() + z))
            .collect()
    }

    #[test]
    fn a_hill_regenerated_as_air_leaves_the_screen() {
        let mut f = Fixture::new();
        let area = around(0, 0, 0, 2);
        f.load(&hills(f.rocks[0]), area);
        f.mesh_all();
        assert!(!f.cache.scene_chunks().is_empty());
        f.load(&terrain(f.rocks[0], -1000.0, 0.0), area);
        f.update();
        assert!(f.cache.scene_chunks().is_empty());
        assert!(f.cached().is_empty());
    }

    #[test]
    fn a_cache_too_far_behind_looks_at_every_chunk() {
        let mut f = Fixture::new();
        f.load(&ground(f.rocks[0]), around(0, 0, 0, 2));
        f.mesh_all();
        let scans = f.cache.streamed.scans;
        // More writes than the log keeps (8192), the first in a chunk that no
        // later one touches.
        let rock = f.rocks[0];
        edit(&mut f, 37, 14, 5, BlockId::AIR);
        for i in 0..8192 {
            edit(&mut f, 5, 14, 5, [BlockId::AIR, rock][i % 2]);
        }
        f.mesh_all();
        assert_eq!(f.cache.streamed.scans, scans + 1);
        assert_fresh(&f);
    }

    #[test]
    fn several_ticks_between_two_frames_lose_nothing() {
        let mut f = Fixture::new();
        let def = ground(f.rocks[0]);
        f.load(&def, around(0, 0, 0, 2));
        f.mesh_all();
        let scans = f.cache.streamed.scans;
        // An edit, then the world moves on over several ticks: chunks arrive
        // and leave, and more are edited.
        edit(&mut f, 5, 14, 5, BlockId::AIR);
        for x in 1..=3 {
            f.load(&def, around(x, 0, 0, 2));
            edit(&mut f, x * 32 + 5, 14, 5, BlockId::AIR);
        }
        f.mesh_all();
        assert_eq!(f.cache.streamed.scans, scans);
        for pos in f.held(ball_around([3, 0, 0], 2)) {
            assert_eq!(f.mesh_of(pos), &f.mesh_in_place(pos), "{pos:?}");
        }
    }

    #[test]
    fn a_world_written_before_its_first_stream_leaves_no_chunk_on_screen() {
        let mut f = Fixture::new();
        let rock = f.rocks[0];
        edit(&mut f, 5, 5, 5, rock);
        let settings = ChunkSettings::default();
        let mut metrics = Metrics::new();
        assert_eq!(f.cache.update(&f.world, settings, &mut metrics), 1);
        assert_eq!(f.cache.scene_chunks().len(), 1);
        // No job has run: nothing has arrived.
        f.tick(&ground(rock), around(0, 0, 0, 2));
        f.cache.update(&f.world, settings, &mut metrics);
        assert!(f.cached().is_empty());
        assert!(f.cache.scene_chunks().is_empty());
    }

    #[test]
    fn a_chunk_whose_neighbour_left_is_no_longer_pending() {
        let mut f = Fixture::new();
        let def = ground(f.rocks[0]);
        f.load(&def, around(0, 0, 0, 2));
        f.update();
        // Listed, and not submitted: the jobs are full.
        let far = chunk(-2, 0, 0);
        f.cache.streamed.in_flight = (0..MAX_MESHING as i64)
            .map(|i| chunk(100 + i, 0, 0))
            .collect();
        f.cache.streamed.read = None;
        f.update();
        let listed = |f: &Fixture| f.cache.streamed.pending.iter().any(|&(pos, _)| pos == far);
        assert!(listed(&f));
        // Its neighbour at x = -3 is 5 from the new centre, past the margin of
        // 4; it is 4 from it, and stays.
        f.load(&def, around(2, 0, 0, 2));
        assert!(f.world.inner().chunk(far).is_some());
        f.update();
        assert!(!listed(&f));
    }

    #[test]
    fn a_centre_that_moves_alone_sorts_the_pending_chunks_again() {
        let mut f = Fixture::new();
        f.load(&ground(f.rocks[0]), around(0, 0, 0, 2));
        // The jobs are full, so that every chunk listed stays listed.
        f.cache.streamed.in_flight = (0..MAX_MESHING as i64)
            .map(|i| chunk(100 + i, 0, 0))
            .collect();
        f.update();
        let listed = |f: &Fixture| -> Vec<ChunkPos> {
            f.cache.streamed.pending.iter().map(|p| p.0).collect()
        };
        let sorted_around = |mut chunks: Vec<ChunkPos>, x: i64| {
            chunks.sort_by_key(|pos| {
                let dx = pos.x() - x;
                (dx * dx + pos.y() * pos.y() + pos.z() * pos.z(), *pos)
            });
            chunks
        };
        let before = listed(&f);
        assert_eq!(before, sorted_around(before.clone(), 0));
        let expected = sorted_around(before.clone(), 2);
        assert_ne!(before, expected);

        // Another centre, and nothing in the world changed.
        let ends = f.log_ends();
        let mut metrics = Metrics::new();
        f.cache
            .update_streamed(&f.world, chunk(2, 0, 0), usize::MAX, &mut metrics);
        assert_eq!(f.log_ends(), ends);
        assert_eq!(listed(&f), expected);
    }

    #[test]
    fn a_buried_chunk_takes_no_job_and_no_empty_mesh_reaches_the_scene() {
        let mut f = Fixture::new();
        f.load(&solid(f.rocks[0]), around(0, 0, 0, 2));
        let mut metrics = Metrics::new();
        let center = f.world.stream_center().expect("streaming");
        assert_eq!(
            f.cache.update_streamed(&f.world, center, 1, &mut metrics),
            0
        );
        // All of them at once, with no job and whatever the budget.
        assert!(f.cache.streamed.in_flight.is_empty());
        assert!(f.cache.streamed.pending.is_empty());
        assert_eq!(f.cached(), inside(3));
        assert!(f.drawn().is_empty());
        assert!(f.cache.scene_chunks().is_empty());

        // Ground: the chunks under the surface have empty meshes from jobs.
        f.load(&ground(f.rocks[0]), around(0, 0, 0, 2));
        f.mesh_all();
        assert!(f.cached().len() > f.drawn().len());
        let origins: Vec<[i64; 3]> = f.cache.scene_chunks().iter().map(|c| c.origin).collect();
        let drawn: Vec<[i64; 3]> = f
            .drawn()
            .iter()
            .map(|pos| {
                let origin = pos.origin();
                [origin.x, origin.y, origin.z]
            })
            .collect();
        assert_eq!(origins, drawn);
        assert!(!origins.is_empty());
    }

    #[test]
    fn a_chunk_buried_by_a_change_drops_the_job_it_had() {
        let mut f = Fixture::new();
        let area = around(0, 0, 0, 2);
        f.load(&ground(f.rocks[0]), area);
        f.update();
        let centre = chunk(0, 0, 0);
        assert!(f.cache.streamed.in_flight.contains(&centre));
        f.load(&solid(f.rocks[0]), area);
        f.update();
        let version = f.version_of(centre);
        // Its neighbour leaves and it is not surrounded any more, so that the
        // old result could not be told from a newer mesh by the versions.
        f.load(&solid(f.rocks[0]), around(0, -4, 0, 2));
        assert!(f.world.inner().chunk(centre).is_some());
        assert!(f.world.inner().chunk(chunk(0, 1, 0)).is_none());
        f.mesh_jobs.run_pending(Duration::MAX);
        while f.mesh_jobs.run_one() {}
        f.update_within(usize::MAX);
        assert_eq!(f.version_of(centre), version);
        assert!(f.mesh_of(centre).is_empty());
    }

    /// Has every frame from here on read the least share of what streamed: no
    /// time is left after it.
    fn read_in_shares(f: &mut Fixture) {
        f.cache.limit_change_time(Duration::ZERO);
    }

    /// Loads `def` far away and back around the origin, so that the log holds
    /// the unloading and the arrival of everything twice.
    fn there_and_back(f: &mut Fixture, def: &WorldGenDef, radius: u32) {
        f.load(def, around(50, 0, 0, radius));
        f.load(def, around(0, 0, 0, radius));
    }

    #[test]
    fn a_frame_with_no_time_reads_the_least_share_or_an_eighth_of_a_long_queue() {
        let mut f = Fixture::new();
        let def = solid(f.rocks[0]);
        f.load(&def, around(0, 0, 0, 2));
        f.mesh_all();
        read_in_shares(&mut f);

        // A queue of a few parts: one part, though an eighth of it is less.
        f.load(&def, around(3, 0, 0, 2));
        let unread = f.unread();
        assert!(unread > 64 && unread < 8 * 64, "{unread}");
        f.update();
        assert_eq!(f.unread(), unread - 64);
        f.mesh_all();

        // A long one: an eighth, in whole parts.
        for _ in 0..3 {
            there_and_back(&mut f, &def, 4);
        }
        let unread = f.unread();
        assert!(unread / 8 > 2 * 64, "{unread}");
        f.update();
        assert_eq!(unread - f.unread(), (unread / 8).div_ceil(64) * 64);

        // With no limit a frame reads all.
        f.cache.change_time = None;
        f.update();
        assert_eq!(f.unread(), 0);
    }

    #[test]
    fn a_frame_records_the_unread_changes_as_chunks_waiting() {
        let mut f = Fixture::new();
        let ground = ground(f.rocks[0]);
        f.load(&ground, around(0, 0, 0, 4));
        f.mesh_all();
        read_in_shares(&mut f);
        // Some ticks after a jump: more has left than a frame reads, and more
        // waits to.
        for _ in 0..3 {
            f.tick(&ground, around(100, 0, 0, 4));
        }
        let leaving = f.world.waiting() as u64;
        assert!(leaving > 0 && f.unread() > 64);
        let mut metrics = Metrics::new();
        f.cache
            .update(&f.world, ChunkSettings::default(), &mut metrics);
        metrics.end_frame(Instant::now());
        let recorded = metrics
            .gauges()
            .find(|&(metric, _)| metric == CHUNKS_WAITING)
            .map(|(_, stats)| stats.last);
        assert_eq!(recorded, Some(leaving + f.unread()));
        assert!(f.unread() > 0);
    }

    #[test]
    fn an_edit_made_while_thousands_of_changes_wait_shows_in_the_next_frame() {
        let mut f = Fixture::new();
        let rock = f.rocks[0];
        let def = ground(rock);
        f.load(&def, around(0, 0, 0, 4));
        f.mesh_all();
        read_in_shares(&mut f);
        for _ in 0..2 {
            there_and_back(&mut f, &def, 4);
        }
        assert!(f.unread() > 2000);

        // On the border with the chunk at x = 1, on the ground's surface.
        edit(&mut f, 31, 15, 5, BlockId::AIR);
        let (built, edited) = edit_frame(&mut f);
        assert!(edited && built >= 2, "{built}");
        assert!(f.unread() > 1000, "the rest still waits");
        for pos in [chunk(0, 0, 0), chunk(1, 0, 0)] {
            assert_eq!(f.mesh_of(pos), &f.mesh_in_place(pos), "{pos:?}");
        }
    }

    #[test]
    fn a_chunk_keeps_its_mesh_until_its_unloading_is_read() {
        let mut f = Fixture::new();
        let def = ground(f.rocks[0]);
        f.load(&def, around(0, 0, 0, 6));
        f.mesh_all();
        // After a jump the unloadings are logged nearest the old centre first,
        // so one far from it is read after the first share.
        let far = chunk(6, 0, 0);
        let version = f.version_of(far);
        assert!(version.is_some());
        read_in_shares(&mut f);
        f.load(&def, around(100, 0, 0, 6));
        f.update();
        assert!(f.world.inner().chunk(far).is_none());
        assert!(f.unread() > 0);
        assert_eq!(f.version_of(far), version, "not read yet");
        assert!(
            f.cache
                .scene_chunks()
                .iter()
                .any(|c| c.origin == [6 * 32, 0, 0])
        );
        f.mesh_all();
        assert!(f.version_of(far).is_none());
        assert!(f.cached().iter().all(|pos| pos.x() > 90));
    }

    #[test]
    fn a_listed_chunk_that_lost_a_neighbour_unread_is_not_meshed_until_it_returns() {
        let mut f = Fixture::new();
        let rock = f.rocks[0];
        let def = ground(rock);
        f.load(&def, around(0, 0, 0, 2));
        // The jobs are full, so that the chunk is listed and not submitted.
        let far = chunk(-2, 0, 0);
        let full: BTreeSet<ChunkPos> = (0..MAX_MESHING as i64)
            .map(|i| chunk(100 + i, 0, 0))
            .collect();
        // Once for a job and once for the frame.
        for written in [false, true] {
            f.cache.streamed.in_flight = full.clone();
            f.cache.streamed.look_at_everything();
            f.update();
            f.load(&def, around(2, 0, 0, 2));
            assert!(f.world.inner().chunk(far).is_some());
            assert!(!surrounded(&f.world, far), "its neighbour left");
            if written {
                edit(&mut f, -59, 15, 5, BlockId::AIR);
            }
            let entry = f
                .cache
                .streamed
                .pending
                .iter_mut()
                .find(|p| p.0 == far)
                .expect("listed, the log not read");
            entry.1 = written;
            f.cache.streamed.in_flight.clear();
            if written {
                f.cache.draw_edits(&f.world, &mut Taken::default());
            } else {
                f.cache.submit(&f.world);
            }
            assert!(f.version_of(far).is_none(), "written: {written}");
            assert!(!f.cache.streamed.in_flight.contains(&far));
            assert!(f.cache.streamed.pending.iter().all(|p| p.0 != far));

            f.mesh_jobs.run_pending(Duration::MAX);
            while f.mesh_jobs.run_one() {}
            f.load(&def, around(0, 0, 0, 2));
            f.mesh_all();
            assert_eq!(f.mesh_of(far), &f.mesh_in_place(far), "written: {written}");
            // Gone, to be listed anew.
            f.cache.entries.retain(|_| false);
        }
    }

    #[test]
    fn reading_in_shares_ends_with_the_meshes_of_reading_at_once() {
        let mut at_once = Fixture::new();
        let mut in_shares = Fixture::new();
        read_in_shares(&mut in_shares);
        // A xorshift: the same run every time, with no dependency.
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut random = move |below: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % below
        };
        let mut x = 0;
        let mut behind = 0;
        for _ in 0..60 {
            x = (x + random(5) as i64 - 2).clamp(-4, 4);
            let jobs = random(60);
            let write = random(2) == 0;
            let at = [x * 32 + random(32) as i64, random(32) as i64, 3];
            for f in [&mut at_once, &mut in_shares] {
                let def = hills(f.rocks[0]);
                f.tick(&def, around(x, 0, 0, 2));
                for _ in 0..jobs {
                    f.world_jobs.run_one();
                }
                if write {
                    // Refused where nothing is loaded.
                    let _ = f
                        .world
                        .set_block(WorldPos::new(at[0], at[1], at[2]), BlockId::AIR);
                }
                f.update();
                for _ in 0..jobs / 2 {
                    f.mesh_jobs.run_one();
                }
            }
            behind += u64::from(in_shares.unread() > 0);
        }
        assert!(behind > 0);
        for f in [&mut at_once, &mut in_shares] {
            f.world.finish_loading();
            f.mesh_all();
        }
        let surrounded_of = |f: &Fixture| {
            let mut chunks = f.held(ball_around([x, 0, 0], 3));
            chunks.retain(|&pos| surrounded(&f.world, pos));
            chunks
        };
        let chunks = surrounded_of(&at_once);
        assert!(!chunks.is_empty());
        assert_eq!(surrounded_of(&in_shares), chunks);
        for pos in chunks {
            assert_eq!(in_shares.mesh_of(pos), at_once.mesh_of(pos), "{pos:?}");
        }
        let world = in_shares.world.inner();
        assert!(
            in_shares
                .cached()
                .iter()
                .all(|&pos| world.chunk(pos).is_some())
        );
    }

    #[test]
    fn a_jump_at_view_distance_16_looks_at_no_chunk_twice_over() {
        let mut f = Fixture::new();
        // Buried: no mesh job, only the reading.
        let def = solid(f.rocks[0]);
        f.load(&def, around(0, 0, 0, 16));
        f.update();
        assert_eq!(f.cache.streamed.scans, 1);
        read_in_shares(&mut f);
        // The slowest reader there is, a frame with no time a tick.
        let area = around(100, 0, 0, 16);
        let mut ticks = 0;
        loop {
            f.tick(&def, area);
            f.world_jobs.run_pending(Duration::MAX);
            while f.world_jobs.run_one() {}
            f.update();
            ticks += 1;
            assert!(ticks < 1000);
            if f.world.waiting() == 0 && f.world.generating() == 0 && f.unread() == 0 {
                break;
            }
        }
        assert_eq!(f.cache.streamed.scans, 1);
        assert!(f.cached().iter().all(|pos| pos.x() > 80));
        assert!(!f.cached().is_empty());
    }

    #[test]
    fn a_log_of_streamed_chunks_that_was_overrun_leads_to_one_look_at_everything() {
        let mut f = Fixture::new();
        // All air, which is quick to make and is no chunk of the world, but
        // one edited chunk: its entries are logged all the same.
        let air = terrain(f.rocks[0], -1000.0, 0.0);
        f.load(&air, around(0, 0, 0, 16));
        let rock = f.rocks[0];
        edit(&mut f, 5, 5, 5, rock);
        f.update();
        read_in_shares(&mut f);
        let scans = f.cache.streamed.scans;
        let start = f.world.streamed_log().end();
        f.load(&air, around(100, 0, 0, 16));
        assert!(f.world.streamed_log().since(start).is_none(), "overrun");
        f.update();
        assert_eq!(f.cache.streamed.scans, scans + 1);
        assert_eq!(f.unread(), 0);
        f.update();
        assert_eq!(f.cache.streamed.scans, scans + 1);
        assert_fresh(&f);
    }
}
