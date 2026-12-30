//! How the meshes of an edit reach the screen together (ADR 0046).
//!
//! The pass of a streamed world ([`streamed`](super::streamed)) collects the
//! chunks the game's writes put out of date. At most
//! [`EDIT_MESHES_PER_FRAME`] that need meshing are done at once, on the
//! frame's thread; more become a *swap*: jobs mesh them all, from snapshots of
//! one moment, while the old meshes are drawn, and the pass that finds none
//! missing replaces them all. A chunk of air or a buried one needs no job, but
//! waits for the others.
//!
//! There is one swap at a time. While it runs, a write that can put out of
//! date a chunk of the swap, or of a write that already waits, waits too, and
//! so do edits elsewhere that would make a second swap. The chunks of the swap
//! and those around a waiting write are *held*: nothing looks at them, so their
//! meshes do not change one by one. When the swap ends, the writes that waited
//! are read again and the chunks passed over are looked at again.

use std::collections::BTreeSet;

use hive_diagnostics::Stopwatch;
use hive_mesh::{ChunkMesh, ChunkSnapshot, ChunkView, Face};
use hive_world::{BlockId, ChunkPos};

use super::streamed::{
    EDIT_MESHES_PER_FRAME, MeshChunk, Meshed, Taken, mesher, neighbour, surrounded,
    written_since_arrival,
};
use super::{ChunkCache, Entry, Geometry, SeenVersions, seen_versions};

/// The swap that runs and what waits for it.
#[derive(Debug, Default)]
pub(super) struct Swaps {
    current: Option<Swap>,
    /// The swaps started, so that the number of one tells its results from
    /// those of an older one.
    started: u64,
    /// The written chunks whose writes wait for the swap to end.
    waiting: BTreeSet<ChunkPos>,
    /// The chunks of the swap and those around the writes that wait.
    held: BTreeSet<ChunkPos>,
    /// The held chunks that were to be looked at, to look at when released.
    met: BTreeSet<ChunkPos>,
}

#[derive(Debug)]
struct Swap {
    number: u64,
    /// That of the table its snapshots hold.
    registry_number: u64,
    /// The chunks whose job's result has not been taken.
    missing: BTreeSet<ChunkPos>,
    /// The meshes that are ready, with the versions they show.
    ready: Vec<(ChunkPos, SeenVersions, ChunkMesh)>,
    /// The written chunks it came from, read again if a reload starts it over.
    writes: BTreeSet<ChunkPos>,
    /// Since the pass that started it.
    stopwatch: Stopwatch,
}

/// What the end of a swap gives back to look at.
#[derive(Debug, Default)]
pub(super) struct Released {
    /// The writes that waited, to read again with the new ones.
    pub(super) writes: Vec<ChunkPos>,
    /// The chunks passed over while held.
    pub(super) again: Vec<ChunkPos>,
}

/// A chunk that a write of the game's put out of date.
struct Edit {
    pos: ChunkPos,
    /// No face of it can show, so it needs no mesher.
    buried: bool,
    /// The written chunks that put it out of date.
    writes: Vec<ChunkPos>,
}

/// The chunk at `pos` and the six a write to it can put out of date.
fn around(pos: ChunkPos) -> impl Iterator<Item = ChunkPos> {
    std::iter::once(pos).chain(
        Face::ALL
            .into_iter()
            .filter_map(move |face| neighbour(pos, face)),
    )
}

impl Swaps {
    /// Whether the chunk at `pos` is held; if so, it will be looked at again.
    pub(super) fn holds(&mut self, pos: ChunkPos) -> bool {
        let held = self.held.contains(&pos);
        if held {
            self.met.insert(pos);
        }
        held
    }

    /// Of `writes`, those to read now; the others, which overlap the swap or
    /// a write that waits, directly or through one another, wait.
    pub(super) fn admit(&mut self, writes: impl Iterator<Item = ChunkPos>) -> Vec<ChunkPos> {
        let mut free: Vec<ChunkPos> = writes.collect();
        if self.current.is_none() {
            return free;
        }
        loop {
            let before = free.len();
            free.retain(|&write| {
                let waits = around(write).any(|pos| self.held.contains(&pos));
                if waits {
                    self.wait(write);
                }
                !waits
            });
            if free.len() == before {
                return free;
            }
        }
    }

    fn wait(&mut self, write: ChunkPos) {
        self.waiting.insert(write);
        self.held.extend(around(write));
    }

    /// Keeps a job's result, unless it is of an older swap.
    pub(super) fn keep(&mut self, number: u64, pos: ChunkPos, seen: SeenVersions, mesh: ChunkMesh) {
        if let Some(swap) = &mut self.current
            && swap.number == number
            && swap.missing.remove(&pos)
        {
            swap.ready.push((pos, seen, mesh));
        }
    }

    /// The jobs of the swap whose results have not been taken.
    pub(super) fn missing(&self) -> usize {
        self.current.as_ref().map_or(0, |swap| swap.missing.len())
    }

    #[cfg(test)]
    pub(super) fn is_running(&self) -> bool {
        self.current.is_some()
    }

    /// Drops the swap and all that waits, when every chunk is looked at again.
    pub(super) fn forget(&mut self) {
        self.current = None;
        self.waiting.clear();
        self.held.clear();
        self.met.clear();
    }

    /// Gives back what waited and was passed over, once no swap runs.
    fn release(&mut self) -> Released {
        self.held.clear();
        Released {
            writes: std::mem::take(&mut self.waiting).into_iter().collect(),
            again: std::mem::take(&mut self.met).into_iter().collect(),
        }
    }
}

impl ChunkCache {
    /// Ends the swap if none of its meshes is missing, replacing all their
    /// entries, and gives what it held back. A swap made with another table,
    /// after a reload that changed no look (one that did forgot it), is
    /// dropped, and its writes and chunks given back too.
    pub(super) fn end_swap(&mut self, world: &crate::WorldState, taken: &mut Taken) -> Released {
        let registry_number = self.registry_number;
        let swaps = &mut self.streamed.swaps;
        let Some(swap) = swaps
            .current
            .take_if(|swap| swap.registry_number != registry_number || swap.missing.is_empty())
        else {
            return Released::default();
        };
        if swap.registry_number == registry_number {
            taken.swap_time = Some(swap.stopwatch.elapsed());
            taken.built += self.replace(world, swap.ready);
        } else {
            swaps.waiting.extend(swap.writes);
            swaps.met.extend(swaps.held.iter().copied());
        }
        self.streamed.swaps.release()
    }

    /// Stores the meshes `ready`, but those of chunks the world no longer
    /// holds, whose entries go. Says how many it stored.
    fn replace(
        &mut self,
        world: &crate::WorldState,
        ready: Vec<(ChunkPos, SeenVersions, ChunkMesh)>,
    ) -> usize {
        let mut stored = 0;
        for (pos, seen, mesh) in ready {
            if !world.is_chunk_loaded(pos) {
                self.entries.remove(pos);
                continue;
            }
            self.last_version += 1;
            let entry = Entry {
                drawing: self.streamed.drawing,
                seen,
                look: self.look,
                version: self.last_version,
                geometry: Geometry::Mesh(mesh),
            };
            self.entries.insert(pos, entry);
            stored += 1;
        }
        stored
    }

    /// Draws the pending chunks that writes of the game's put out of date: at
    /// once if at most [`EDIT_MESHES_PER_FRAME`] need meshing, else by a swap,
    /// or, if one runs, after it.
    pub(super) fn draw_edits(&mut self, world: &crate::WorldState, taken: &mut Taken) {
        let stopwatch = Stopwatch::start();
        let edits = self.take_edits(world);
        let to_mesh = edits.iter().filter(|edit| !edit.buried).count();
        if to_mesh <= EDIT_MESHES_PER_FRAME {
            for edit in &edits {
                self.draw_edit(world, edit);
            }
            if to_mesh > 0 {
                taken.built += to_mesh;
                *taken.edit_time.get_or_insert_default() += stopwatch.elapsed();
            }
        } else if self.streamed.swaps.current.is_some() {
            let swaps = &mut self.streamed.swaps;
            for write in edits.into_iter().flat_map(|edit| edit.writes) {
                swaps.wait(write);
            }
            self.unlist_held();
            // These writes may have been read before (a chunk surrounded
            // only now), and a job submitted since then would show them.
            let swaps = &mut self.streamed.swaps;
            for &pos in &self.streamed.in_flight {
                if swaps.holds(pos) {
                    self.streamed.overtaken.insert(pos);
                }
            }
        } else {
            self.start_swap(world, edits, taken);
        }
    }

    /// Takes the held chunks off the list, to be looked at when released:
    /// neither the frame nor a job may mesh one with a write that waits.
    pub(super) fn unlist_held(&mut self) {
        let swaps = &mut self.streamed.swaps;
        self.streamed.pending.retain(|&(pos, _)| !swaps.holds(pos));
    }

    /// Takes off the list the chunks that writes of the game's put out of
    /// date, nearest first.
    fn take_edits(&mut self, world: &crate::WorldState) -> Vec<Edit> {
        let mut edits = Vec::new();
        let mut pending = std::mem::take(&mut self.streamed.pending);
        pending.retain(|&(pos, written)| {
            if !written {
                return true;
            }
            // Asked again, as in `submit`.
            if !surrounded(world, pos) {
                return false;
            }
            let Some(view) = ChunkView::new(world.inner(), &self.table, pos) else {
                return true;
            };
            let seen = seen_versions(view.chunk(), Some(&view));
            let changed =
                self.changed_by_writes(pos, seen, written_since_arrival(world, pos, seen));
            if !changed.contains(&true) {
                return true;
            }
            let sources = std::iter::once(Some(pos))
                .chain(Face::ALL.into_iter().map(|face| neighbour(pos, face)));
            edits.push(Edit {
                pos,
                buried: view.is_buried(),
                writes: sources
                    .zip(changed)
                    .filter_map(|(source, changed)| source.filter(|_| changed))
                    .collect(),
            });
            false
        });
        self.streamed.pending = pending;
        edits
    }

    /// Meshes the chunk of `edit` here and stores it.
    fn draw_edit(&mut self, world: &crate::WorldState, edit: &Edit) {
        let pos = edit.pos;
        let Some(view) = ChunkView::new(world.inner(), &self.table, pos) else {
            return;
        };
        let seen = seen_versions(view.chunk(), Some(&view));
        self.last_version += 1;
        let drawing = self.streamed.drawing;
        let new = || Entry {
            drawing,
            seen,
            look: self.look,
            version: 0,
            geometry: Geometry::Mesh(ChunkMesh::new()),
        };
        self.entries.change(pos, new, |entry| {
            entry.drawing = drawing;
            entry.seen = seen;
            entry.look = self.look;
            entry.version = self.last_version;
            if edit.buried {
                entry.geometry = Geometry::Mesh(ChunkMesh::new());
            } else {
                entry.geometry.fill_mesh(mesher(drawing), &view);
            }
        });
        if self.streamed.in_flight.contains(&pos) {
            self.streamed.overtaken.insert(pos);
        }
    }

    /// Takes a snapshot of every chunk of `edits` and submits a job for each
    /// that has something to mesh, all at once. If none has, they are replaced
    /// now.
    fn start_swap(&mut self, world: &crate::WorldState, edits: Vec<Edit>, taken: &mut Taken) {
        let stopwatch = Stopwatch::start();
        self.streamed.swaps.started += 1;
        let number = self.streamed.swaps.started;
        let registry_number = self.registry_number;
        let drawing = self.streamed.drawing;
        let mut swap = Swap {
            number,
            registry_number,
            missing: BTreeSet::new(),
            ready: Vec::new(),
            writes: BTreeSet::new(),
            stopwatch,
        };
        let mut held = BTreeSet::new();
        for Edit {
            pos,
            buried,
            writes,
        } in edits
        {
            let table = std::sync::Arc::clone(&self.table);
            let Some(snapshot) = ChunkSnapshot::new(world.inner(), table, pos) else {
                continue;
            };
            swap.writes.extend(writes);
            held.insert(pos);
            if self.streamed.in_flight.contains(&pos) {
                self.streamed.overtaken.insert(pos);
            }
            let view = snapshot.view();
            let seen = seen_versions(view.chunk(), Some(&view));
            if buried || view.chunk().uniform() == Some(BlockId::AIR) {
                swap.ready.push((pos, seen, ChunkMesh::new()));
                continue;
            }
            swap.missing.insert(pos);
            let job = MeshChunk { snapshot, drawing };
            self.streamed
                .group
                .submit_portable(job, move |mesh| Meshed {
                    pos,
                    seen,
                    registry_number,
                    drawing,
                    swap: Some(number),
                    mesh,
                });
        }
        if swap.missing.is_empty() {
            taken.built += self.replace(world, swap.ready);
        } else {
            self.streamed.swaps.held = held;
            self.streamed.swaps.current = Some(swap);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use hive_diagnostics::{Instant, Metrics};

    use super::super::streamed::tests::{
        Fixture, around, assert_all_fresh, assert_fresh, chunk, edit, frame_as, ground,
        rocks_colored, settle, settle_as, solid, terrain, versions,
    };
    use super::*;
    use crate::client::drawing::{ChunkDrawing, ChunkSettings};
    use crate::client::panel::MESH_SWAP;
    use crate::{BlockId, Fill, Over, Shape, WorldGenDef, WorldPos};

    type Meshes = BTreeMap<ChunkPos, ChunkMesh>;

    /// A streamed world of `def` with all within `radius` chunks of the origin's
    /// loaded and drawn.
    fn loaded(def: fn(BlockId) -> WorldGenDef, radius: u32) -> Fixture {
        let mut f = Fixture::new();
        let def = def(f.rocks[0]);
        f.load(&def, around(0, 0, 0, radius));
        f.mesh_all();
        f
    }

    /// Terrain far below, so that every chunk is air.
    fn air(rock: BlockId) -> WorldGenDef {
        terrain(rock, -1000.0, 0.0)
    }

    /// What the cache has on screen: the meshes with something to draw.
    fn drawn(f: &Fixture) -> Meshes {
        f.cached()
            .into_iter()
            .map(|pos| (pos, f.mesh_of(pos).clone()))
            .filter(|(_, mesh)| !mesh.is_empty())
            .collect()
    }

    /// What should be on screen for the world as it is: the mesh of every
    /// chunk that can be meshed.
    fn meshed_now(f: &Fixture) -> Meshes {
        f.world
            .inner()
            .chunks()
            .map(|(pos, _)| pos)
            .filter(|&pos| surrounded(&f.world, pos))
            .map(|pos| (pos, f.mesh_in_place(pos)))
            .filter(|(_, mesh)| !mesh.is_empty())
            .collect()
    }

    /// The meshes of `meshes` whose chunk `keep` says yes to.
    fn only(meshes: &Meshes, keep: impl Fn(ChunkPos) -> bool) -> Meshes {
        meshes
            .iter()
            .filter(|&(&pos, _)| keep(pos))
            .map(|(&pos, mesh)| (pos, mesh.clone()))
            .collect()
    }

    /// One pass, and whether it recorded the end of a swap.
    fn pass(f: &mut Fixture) -> bool {
        let center = f.world.stream_center().expect("streaming");
        let mut metrics = Metrics::new();
        f.cache
            .update_streamed(&f.world, center, usize::MAX, &mut metrics);
        metrics.end_frame(Instant::now());
        metrics.timing(MESH_SWAP).is_some()
    }

    /// Passes, with one job run between each two, until nothing is left,
    /// checking after each that `check` accepts what is drawn. Says how many
    /// swaps ended.
    fn passes(f: &mut Fixture, check: impl Fn(&Meshes)) -> usize {
        let mut swaps = 0;
        loop {
            swaps += usize::from(pass(f));
            check(&drawn(f));
            if f.cache.streamed.in_flight.is_empty() && !f.swapping() {
                return swaps;
            }
            assert!(f.mesh_jobs.run_one(), "a job is waited for");
        }
    }

    /// Asserts that each pass until the end draws all of `before` or all of
    /// `after`, and ends with `after`.
    fn whole(f: &mut Fixture, before: &Meshes, after: &Meshes) -> usize {
        let swaps = passes(f, |now| {
            assert!(now == before || now == after, "a mix of old and new");
        });
        assert!(drawn(f) == *after);
        swaps
    }

    /// Writes `id` at the middle of the surface, at y = 14, of each of the
    /// chunks of height 0 at `x` and `z`.
    fn dig(f: &mut Fixture, xs: std::ops::RangeInclusive<i64>, id: BlockId) {
        let edits: Vec<(WorldPos, BlockId)> = xs
            .flat_map(|x| (-1..=1).map(move |z| (x, z)))
            .map(|(x, z)| (WorldPos::new(x * 32 + 9, 14, z * 32 + 9), id))
            .collect();
        f.world.set_blocks(&edits).expect("loaded");
    }

    /// Writes `id` in the middle of each of the chunks `(x, 0, 0)` for `x` in
    /// `0..count`, so that each write puts one chunk out of date.
    fn in_middles(f: &mut Fixture, count: i64, id: BlockId) {
        let edits: Vec<(WorldPos, BlockId)> = (0..count)
            .map(|i| (WorldPos::new((i % 3) * 32 + 9, 9, (i / 3) * 32 + 9), id))
            .collect();
        f.world.set_blocks(&edits).expect("loaded");
    }

    fn ball(f: &mut Fixture, radius: u32, block: BlockId) {
        let shape = Shape::Ball {
            center: WorldPos::new(5, 15, 5),
            radius,
        };
        f.world
            .fill(&Fill {
                shape,
                block,
                over: Over::Any,
            })
            .expect("within the limit");
    }

    #[test]
    fn an_order_appears_whole() {
        let mut f = loaded(ground, 5);
        let before = drawn(&f);
        assert!(before == meshed_now(&f));
        ball(&mut f, 40, BlockId::AIR);
        let after = meshed_now(&f);
        assert!(!pass(&mut f));
        assert!(f.swapping() && drawn(&f) == before);
        assert_eq!(whole(&mut f, &before, &after), 1);
        assert_all_fresh(&f);
    }

    #[test]
    fn eight_chunks_are_drawn_by_the_next_frame_and_nine_by_a_swap() {
        for count in [8, 9] {
            let mut f = loaded(solid, 4);
            let before = versions(&f);
            in_middles(&mut f, count, BlockId::AIR);
            let after = meshed_now(&f);
            let ended = pass(&mut f);
            assert!(!ended);
            if count == 8 {
                assert!(!f.swapping() && f.cache.streamed.in_flight.is_empty());
                assert!(drawn(&f) == after);
                continue;
            }
            assert!(f.swapping());
            assert_eq!(versions(&f), before);
            assert_eq!(f.cache.streamed.swaps.missing(), 9);
            f.mesh_jobs.run_pending(Duration::MAX);
            assert!(pass(&mut f));
            assert!(!f.swapping() && drawn(&f) == after);
            assert_fresh(&f);
        }
    }

    #[test]
    fn nine_chunks_of_air_need_no_job_and_are_drawn_at_once() {
        let mut f = loaded(air, 4);
        let rock = f.rocks[0];
        in_middles(&mut f, 9, rock);
        f.mesh_all();
        assert_eq!(drawn(&f).len(), 9);
        // By orders, which store an emptied chunk as one block of air.
        for i in 0..9 {
            let block = WorldPos::new((i % 3) * 32 + 9, 9, (i / 3) * 32 + 9);
            let shape = Shape::Box {
                from: block,
                to: block,
            };
            f.world
                .fill(&Fill {
                    shape,
                    block: BlockId::AIR,
                    over: Over::Any,
                })
                .expect("within the limit");
        }
        pass(&mut f);
        assert!(!f.swapping() && f.cache.streamed.in_flight.is_empty());
        assert!(drawn(&f).is_empty());
    }

    #[test]
    fn an_edit_inside_or_beside_a_swap_waits_while_neighbours_stream_in() {
        let mut f = loaded(ground, 4);
        let def = ground(f.rocks[0]);
        let near = |pos: ChunkPos| pos.y() == 0 && pos.x().abs() <= 2 && pos.z().abs() <= 1;
        let before = only(&drawn(&f), near);
        dig(&mut f, -1..=1, BlockId::AIR);
        let first = only(&meshed_now(&f), near);
        pass(&mut f);
        assert!(f.swapping());
        // Inside the swap, and beside it: (2, 0, 0) puts (1, 0, 0) out of date
        // by nothing, but is one of those around it.
        edit(&mut f, 20, 14, 20, BlockId::AIR);
        edit(&mut f, 2 * 32 + 20, 14, 20, BlockId::AIR);
        let second = only(&meshed_now(&f), near);
        let held = versions(&f);
        pass(&mut f);
        assert_eq!(versions(&f), held);
        // A neighbour of the swap leaves and comes back.
        f.load(&def, around(5, 0, 0, 4));
        assert!(f.world.inner().chunk(chunk(-2, 0, 0)).is_none());
        f.load(&def, around(0, 0, 0, 4));
        pass(&mut f);
        for pos in [chunk(-1, 0, 0), chunk(0, 0, 0), chunk(2, 0, 0)] {
            assert!(only(&drawn(&f), |p| p == pos) == only(&before, |p| p == pos));
        }
        passes(&mut f, |now| {
            let now = only(now, |pos| near(pos) && pos.x() > -2);
            let shown = [&before, &first, &second]
                .iter()
                .any(|meshes| now == only(meshes, |pos| pos.x() > -2));
            assert!(shown, "a mix of old and new");
        });
        assert!(only(&drawn(&f), near) == second);
        settle(&mut f);
        assert_all_fresh(&f);
    }

    #[test]
    fn a_waiting_write_is_not_drawn_through_a_chunk_listed_before_it() {
        // Listed for the frame, as one edited before is, or for a job.
        for edited_before in [true, false] {
            let mut f = loaded(ground, 5);
            let def = ground(f.rocks[0]);
            let (beside, listed) = (chunk(2, 0, 2), chunk(3, 0, 2));
            if edited_before {
                edit(&mut f, 3 * 32 + 9, 14, 2 * 32 + 9, BlockId::AIR);
                f.mesh_all();
            }
            dig(&mut f, 1..=3, BlockId::AIR);
            pass(&mut f);
            assert!(f.swapping());
            // Neighbours of `listed` leave and come back, with no job run.
            for _ in 0..2 {
                f.load(&def, around(-3, 0, 0, 5));
                pass(&mut f);
                f.load(&def, around(0, 0, 0, 5));
                pass(&mut f);
            }
            assert!(f.swapping());
            assert!(f.cache.streamed.pending.iter().any(|p| p.0 == listed));
            let pair = |f: &Fixture| only(&drawn(f), |pos| pos == beside || pos == listed);
            let before = pair(&f);
            // One write across the two, which waits for the swap.
            let edits = [95, 96].map(|x| (WorldPos::new(x, 14, 73), BlockId::AIR));
            f.world.set_blocks(&edits).expect("loaded");
            let after = only(&meshed_now(&f), |pos| pos == beside || pos == listed);
            pass(&mut f);
            assert!(f.cache.streamed.swaps.waiting.contains(&listed));
            assert!(pair(&f) == before, "drawn while waiting: {edited_before}");
            let held = &f.cache.streamed.swaps.held;
            assert!(
                f.cache
                    .streamed
                    .pending
                    .iter()
                    .all(|p| !held.contains(&p.0))
            );
            passes(&mut f, |now| {
                let now = only(now, |pos| pos == beside || pos == listed);
                assert!(now == before || now == after, "a half-drawn edit");
            });
            settle(&mut f);
            assert!(pair(&f) == after);
        }
    }

    #[test]
    fn a_job_in_flight_for_a_chunk_that_a_late_write_holds_is_dropped() {
        let mut f = loaded(ground, 6);
        dig(&mut f, -4..=-2, BlockId::AIR);
        pass(&mut f);
        dig(&mut f, 2..=4, BlockId::AIR);
        // As if submitted once the write had been read, before its chunks could
        // all be meshed; above the written ones, so not collected.
        let above = chunk(3, 1, 0);
        f.cache.streamed.in_flight.insert(above);
        pass(&mut f);
        assert!(f.cache.streamed.swaps.held.contains(&above));
        assert!(f.cache.streamed.overtaken.contains(&above));
        assert!(f.cache.streamed.swaps.met.contains(&above));
    }

    #[test]
    fn a_small_edit_far_away_does_not_wait_and_a_large_one_does() {
        let mut f = loaded(ground, 6);
        let (west, east) = (
            |pos: ChunkPos| pos.x() <= -2 && pos.z().abs() <= 1,
            |pos: ChunkPos| pos.x() >= 2 && pos.z().abs() <= 1,
        );
        let far = chunk(0, 0, 4);
        let (west_before, east_before) = (only(&drawn(&f), west), only(&drawn(&f), east));
        dig(&mut f, -4..=-2, BlockId::AIR);
        pass(&mut f);
        dig(&mut f, 2..=4, BlockId::AIR);
        pass(&mut f);
        assert!(f.swapping());
        // With the large one waiting, the small one is drawn at once.
        edit(&mut f, 9, 14, 4 * 32 + 9, BlockId::AIR);
        pass(&mut f);
        assert_eq!(f.mesh_of(far), &f.mesh_in_place(far));
        // Beside the waiting one, so it waits too.
        edit(&mut f, 2 * 32 + 20, 14, 20, BlockId::AIR);
        pass(&mut f);
        let (west_after, east_after) = (only(&meshed_now(&f), west), only(&meshed_now(&f), east));
        assert!(only(&drawn(&f), east) == east_before);
        let swaps = passes(&mut f, |now| {
            let now_west = only(now, west);
            let now_east = only(now, east);
            assert!(now_west == west_before || now_west == west_after);
            assert!(now_east == east_before || now_east == east_after);
        });
        assert_eq!(swaps, 2);
        assert!(only(&drawn(&f), west) == west_after && only(&drawn(&f), east) == east_after);
        assert_all_fresh(&f);
    }

    #[test]
    fn a_reload_with_the_same_looks_ends_the_swap_and_draws_what_waited() {
        let mut f = loaded(ground, 4);
        let before = drawn(&f);
        dig(&mut f, -1..=1, BlockId::AIR);
        pass(&mut f);
        edit(&mut f, 20, 14, 20, BlockId::AIR);
        pass(&mut f);
        let old = f.cache.streamed.swaps.current.as_ref().map(|s| s.number);
        f.world
            .reload(rocks_colored([0.5, 0.5], &["test:new"]), 0, &[], &[]);
        f.cache
            .update(&f.world, ChunkSettings::default(), &mut Metrics::new());
        let new = f.cache.streamed.swaps.current.as_ref().map(|s| s.number);
        assert!(new.is_some() && new != old, "a new swap in the same pass");
        assert!(f.cache.streamed.swaps.waiting.is_empty());
        let after = meshed_now(&f);
        assert_eq!(whole(&mut f, &before, &after), 1);
        assert_all_fresh(&f);
    }

    #[test]
    fn orders_on_every_tick_end_swap_after_swap() {
        let mut f = loaded(ground, 4);
        let def = ground(f.rocks[0]);
        let area = around(0, 0, 0, 4);
        let rock = f.rocks[0];
        let mut swaps = 0;
        for frame in 0..60 {
            let id = [BlockId::AIR, rock][frame % 2];
            ball(&mut f, 40, id);
            f.tick(&def, area);
            // Meshing takes some frames.
            if frame % 3 == 2 {
                f.mesh_jobs.run_pending(Duration::MAX);
            }
            swaps += usize::from(pass(&mut f));
        }
        assert!(swaps >= 15, "{swaps}");
        settle(&mut f);
        assert!(drawn(&f) == meshed_now(&f));
    }

    /// A swap over the 9 chunks around the origin's, and an edit that waits.
    fn swapping() -> Fixture {
        let mut f = loaded(ground, 4);
        dig(&mut f, -1..=1, BlockId::AIR);
        pass(&mut f);
        edit(&mut f, 20, 14, 20, BlockId::AIR);
        pass(&mut f);
        assert!(f.swapping());
        f
    }

    #[test]
    fn a_chunk_of_a_swap_that_unloads_leaves_no_mesh() {
        let mut f = swapping();
        let def = ground(f.rocks[0]);
        // Far enough to unload the western chunks of the swap alone.
        f.load(&def, around(6, 0, 0, 4));
        let gone = chunk(-1, 0, 0);
        assert!(f.world.inner().chunk(gone).is_none());
        f.mesh_all();
        assert!(!f.cached().contains(&gone));
        assert!(
            f.cached()
                .iter()
                .all(|&pos| f.world.inner().chunk(pos).is_some())
        );
        f.load(&def, around(0, 0, 0, 4));
        f.mesh_all();
        // One no longer surrounded keeps what it has, as ever.
        let surrounded = |pos| surrounded(&f.world, pos);
        assert!(only(&drawn(&f), surrounded) == meshed_now(&f));
    }

    #[test]
    fn a_changed_drawing_or_look_during_a_swap_leaves_no_old_mesh() {
        let mut f = swapping();
        let other = ChunkDrawing::CullingMesh;
        assert_ne!(other.in_large_world(), f.cache.streamed.drawing);
        frame_as(&mut f, other);
        settle_as(&mut f, other);
        assert!(drawn(&f) == meshed_now(&f));

        let mut f = swapping();
        f.world.reload(rocks_colored([0.9, 0.1], &[]), 0, &[], &[]);
        settle(&mut f);
        assert!(!f.swapping());
        assert!(drawn(&f) == meshed_now(&f));
    }

    #[test]
    fn chunks_that_stream_in_during_a_swap_are_right_after_it() {
        let mut f = loaded(ground, 3);
        let def = ground(f.rocks[0]);
        dig(&mut f, -1..=1, BlockId::AIR);
        pass(&mut f);
        assert!(f.swapping());
        f.load(&def, around(0, 0, 0, 5));
        pass(&mut f);
        f.mesh_all();
        assert!(drawn(&f) == meshed_now(&f));
    }

    #[test]
    fn a_fill_that_buries_chunks_shows_no_gap() {
        let mut f = loaded(ground, 5);
        let before = drawn(&f);
        let rock = f.rocks[0];
        f.world
            .fill(&Fill {
                shape: Shape::Box {
                    from: WorldPos::new(-64, 0, -64),
                    to: WorldPos::new(63, 63, 63),
                },
                block: rock,
                over: Over::Any,
            })
            .expect("within the limit");
        let after = meshed_now(&f);
        let middle = chunk(0, 0, 0);
        assert!(before.contains_key(&middle) && !after.contains_key(&middle));
        assert!(f.buried(middle));
        assert_eq!(whole(&mut f, &before, &after), 1);
        assert_all_fresh(&f);
    }
}
