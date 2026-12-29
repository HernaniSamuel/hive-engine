//! The world: the chunks that exist, the registry that names their blocks, and
//! the one counter that versions every change (ADR 0013).

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use crate::chunk::{Chunk, ChunkBlocks};
use crate::coords::{ChunkPos, WorldPos};
use crate::fill::Fill;
use crate::registry::{BlockId, BlockRegistry};

/// Why a write was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorldError {
    /// The id is not one of the world's registry: it came from another
    /// registry.
    UnknownBlock(BlockId),
}

impl fmt::Display for WorldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownBlock(id) => write!(
                f,
                "block id {} is not in the world's registry (an id of another registry?)",
                id.index()
            ),
        }
    }
}

impl std::error::Error for WorldError {}

/// The blocks of a game, in chunks, unbounded on every axis within `i64`
/// block coordinates.
///
/// A chunk exists once a non-air block was written into it; reading anywhere
/// else gives air. Writing air block by block leaves an emptied chunk in place.
/// [`World::replace_chunk`] with all air removes a chunk that has non-air
/// blocks, but an already emptied one stays. Chunks live in a `BTreeMap`, so
/// [`World::chunks`] has the same order on every platform (ADR 0004).
///
/// # Versions
///
/// The world has one counter, starting at 0. Each call that changes at least
/// one block takes the next value and stamps every chunk it changed with it; a
/// call that changes nothing (air into air, a block into itself) takes no value
/// and stamps nothing. A batch counts every write that changed a block: a chunk
/// is stamped even if a later write of the same call put the old block back. A
/// call that removes a chunk takes a value too, though no chunk is left to
/// carry it. A chunk's
/// [`version`](Chunk::version) is therefore above every earlier change's, and a
/// reader that kept the version it last saw finds changed chunks by comparing.
///
/// Each border of a chunk has a version too
/// ([`Chunk::border_version`]): [`World::set_blocks`] stamps those of the
/// blocks it changed, [`World::fill`] those that the box around the blocks it
/// changed in the chunk reaches, which are the same ones, and
/// [`World::replace_chunk`] all six.
///
/// # Sharing
///
/// Chunks are held in [`Arc`]s, so [`World::share_chunk`] gives one away
/// without copying its blocks, to a job on another thread for instance. What
/// was given never changes: the first write to a chunk someone else holds goes
/// to a new one, which takes its place in the world.
pub struct World {
    registry: BlockRegistry,
    chunks: BTreeMap<ChunkPos, Arc<Chunk>>,
    /// The version of the latest change; the next one is this plus one.
    version: u64,
    /// The sum of [`Chunk::heap_bytes`] over `chunks`, kept by every method
    /// that adds, changes or removes one, so that asking does not walk them.
    heap_bytes: usize,
}

impl World {
    /// An empty world (all air) whose blocks are those of `registry`.
    pub fn new(registry: BlockRegistry) -> Self {
        Self {
            registry,
            chunks: BTreeMap::new(),
            version: 0,
            heap_bytes: 0,
        }
    }

    /// The registry that names this world's blocks.
    pub fn registry(&self) -> &BlockRegistry {
        &self.registry
    }

    /// Swaps the registry for one that has every block of the current one, under
    /// the same ids, and may have more: a game reload (ADR 0036). Properties may
    /// differ. No chunk changes and no version is taken, so whoever draws from
    /// the properties has to look again.
    ///
    /// # Panics
    ///
    /// If `registry` lacks an id of the current one or names it differently.
    pub fn replace_registry(&mut self, registry: BlockRegistry) {
        assert!(
            self.registry
                .ids()
                .all(|id| registry.name(id) == self.registry.name(id)),
            "a registry that replaces another keeps its blocks' ids"
        );
        self.registry = registry;
    }

    /// The counter behind the chunks' versions: the value the latest change
    /// took, 0 before the first. A reader that kept it and finds it equal knows
    /// that no chunk was written, replaced or removed since.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The block at `pos`: air where there is no chunk.
    ///
    /// One `BTreeMap` lookup per call: not for hot loops (the first milestone
    /// that needs one adds a faster path).
    pub fn block(&self, pos: WorldPos) -> BlockId {
        self.chunks
            .get(&pos.chunk())
            .map_or(BlockId::AIR, |chunk| chunk.get(pos.local()))
    }

    /// Writes one block, creating its chunk if `id` is not air and the chunk
    /// does not exist (air into a missing chunk creates nothing).
    ///
    /// # Errors
    ///
    /// [`WorldError::UnknownBlock`] if `id` is not in this world's registry;
    /// nothing is written.
    pub fn set_block(&mut self, pos: WorldPos, id: BlockId) -> Result<(), WorldError> {
        self.set_blocks(&[(pos, id)])
    }

    /// Writes blocks in order, so a later entry for a position wins, as one
    /// change with one version (see [`World`]). The borders that hold a changed
    /// block take it too.
    ///
    /// # Errors
    ///
    /// [`WorldError::UnknownBlock`] for the first id (in the slice's order) not
    /// in this world's registry; the batch is checked whole before anything is
    /// written, so on error the world is unchanged.
    pub fn set_blocks(&mut self, edits: &[(WorldPos, BlockId)]) -> Result<(), WorldError> {
        if let Some(&(_, id)) = edits
            .iter()
            .find(|(_, id)| id.index() >= self.registry.len())
        {
            return Err(WorldError::UnknownBlock(id));
        }

        let stamp = self.version + 1;
        let mut changed_any = false;
        let mut rest = edits;
        while let Some(&(first, _)) = rest.first() {
            // One lookup for a run of edits in the same chunk (`WorldPos`
            // order is free, so only adjacent edits share it).
            let cp = first.chunk();
            let run_len = rest.iter().take_while(|(p, _)| p.chunk() == cp).count();
            let (run, after) = rest.split_at(run_len);
            rest = after;

            // A run of air only never makes a chunk.
            let chunk = if run.iter().any(|&(_, id)| id != BlockId::AIR) {
                self.chunks
                    .entry(cp)
                    .or_insert_with(|| Arc::new(Chunk::new()))
            } else if let Some(chunk) = self.chunks.get_mut(&cp) {
                chunk
            } else {
                continue;
            };
            // Writing what is already there must not copy a shared chunk. A
            // run that passes this changes at least one block.
            if run.iter().all(|&(pos, id)| chunk.get(pos.local()) == id) {
                continue;
            }
            let before = chunk.heap_bytes();
            // Copies the chunk first if someone else holds it.
            let chunk = Arc::make_mut(chunk);
            for &(pos, id) in run {
                let local = pos.local();
                if chunk.set(local, id) {
                    chunk.stamp_borders(local, stamp);
                }
            }
            chunk.set_version(stamp);
            self.heap_bytes = self.heap_bytes - before + chunk.heap_bytes();
            changed_any = true;
        }
        if changed_any {
            self.version = stamp;
        }
        Ok(())
    }

    /// Writes the part of a shape that lies in `chunks`, as one change with one
    /// version (see [`World`]), and gives the chunks of those that changed, in
    /// the order of `chunks`. [`Fill::chunks`] names all that the shape
    /// touches; one it does not touch is left alone.
    ///
    /// A missing chunk is made if a block in it changes, so writing air over one
    /// makes none. A chunk that would not change is not copied, even if someone
    /// else holds it. One whose blocks end all equal is stored as one id; one
    /// emptied stays, as after [`set_blocks`](Self::set_blocks).
    ///
    /// # Errors
    ///
    /// [`WorldError::UnknownBlock`] if the block to write is not in this
    /// world's registry; nothing is written.
    pub fn fill(&mut self, fill: &Fill, chunks: &[ChunkPos]) -> Result<Vec<ChunkPos>, WorldError> {
        if fill.block.index() >= self.registry.len() {
            return Err(WorldError::UnknownBlock(fill.block));
        }

        let stamp = self.version + 1;
        let mut changed = Vec::new();
        for &pos in chunks {
            if let Some(chunk) = self.chunks.get_mut(&pos) {
                if !fill.would_change(pos, chunk.content()) {
                    continue;
                }
                let before = chunk.heap_bytes();
                // Copies the chunk first if someone else holds it.
                let chunk = Arc::make_mut(chunk);
                if let Some(written) = fill.write(pos, chunk.content_mut()) {
                    chunk.stamp_changed(written, stamp);
                    self.heap_bytes = self.heap_bytes - before + chunk.heap_bytes();
                    changed.push(pos);
                }
            } else {
                // Air, which takes no allocation until something is written.
                let mut chunk = Chunk::new();
                if let Some(written) = fill.write(pos, chunk.content_mut()) {
                    chunk.stamp_changed(written, stamp);
                    self.heap_bytes += chunk.heap_bytes();
                    self.chunks.insert(pos, Arc::new(chunk));
                    changed.push(pos);
                }
            }
        }
        if !changed.is_empty() {
            self.version = stamp;
        }
        Ok(changed)
    }

    /// Makes the whole chunk at `pos` hold a copy of `blocks`, and says
    /// whether anything changed.
    ///
    /// Blocks equal to the ones there change nothing: no version is taken. That
    /// includes all air where there is no chunk, and all air over a chunk
    /// already emptied block by block, which therefore stays. Otherwise the
    /// chunk and its six borders are stamped with a new version, or, if
    /// `blocks` is all air, it is removed.
    ///
    /// # Errors
    ///
    /// [`WorldError::UnknownBlock`] for the first id (in storage order) not in
    /// this world's registry; `blocks` is checked whole before anything is
    /// written, so on error the world is unchanged.
    pub fn replace_chunk(
        &mut self,
        pos: ChunkPos,
        blocks: &ChunkBlocks,
    ) -> Result<bool, WorldError> {
        if let Some(id) = blocks.first_id_from(self.registry.len()) {
            return Err(WorldError::UnknownBlock(id));
        }

        let air = blocks.is_air();
        let (changed, before) = match self.chunks.get(&pos) {
            Some(chunk) => (chunk.content() != blocks, chunk.heap_bytes()),
            None => (!air, 0),
        };
        if !changed {
            return Ok(false);
        }

        self.version += 1;
        let after = if air {
            self.chunks.remove(&pos);
            0
        } else if let Some(chunk) = self.chunks.get_mut(&pos).and_then(Arc::get_mut) {
            chunk.replace(blocks);
            chunk.stamp_whole(self.version);
            chunk.heap_bytes()
        } else {
            // No chunk, or one someone else holds: a new one, rather than a
            // copy of blocks about to be overwritten.
            let chunk = Chunk::with_blocks(blocks, self.version);
            let bytes = chunk.heap_bytes();
            self.chunks.insert(pos, Arc::new(chunk));
            bytes
        };
        self.heap_bytes = self.heap_bytes - before + after;
        Ok(true)
    }

    /// The chunk at `pos`, or `None` if the world holds none there.
    pub fn chunk(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.chunks.get(&pos).map(Arc::as_ref)
    }

    /// The chunk at `pos` to keep, or `None` if the world holds none there. No
    /// blocks are copied, and later writes to the world do not reach it (see
    /// [`World`]).
    pub fn share_chunk(&self, pos: ChunkPos) -> Option<Arc<Chunk>> {
        self.chunks.get(&pos).cloned()
    }

    /// Takes the chunk at `pos` out of the world, which then reads air there,
    /// and gives it, with the version it had.
    ///
    /// Removing a chunk is a change and takes a version. Where there is no
    /// chunk, nothing changes, no version is taken and the result is `None`.
    pub fn remove_chunk(&mut self, pos: ChunkPos) -> Option<Arc<Chunk>> {
        let chunk = self.chunks.remove(&pos)?;
        self.version += 1;
        self.heap_bytes -= chunk.heap_bytes();
        Some(chunk)
    }

    /// The bytes the blocks of the world's chunks take on the heap: the sum of
    /// [`Chunk::heap_bytes`] over [`chunks`](Self::chunks), kept as they
    /// change, so it costs nothing to ask. A chunk that was given away
    /// ([`share_chunk`](Self::share_chunk)) and then replaced or removed is no
    /// longer counted, though its holder still has it.
    pub fn heap_bytes(&self) -> usize {
        self.heap_bytes
    }

    /// Every chunk the world holds, in [`ChunkPos`] order (x, then y, then z).
    pub fn chunks(&self) -> impl Iterator<Item = (ChunkPos, &Chunk)> + '_ {
        self.chunks
            .iter()
            .map(|(&pos, chunk)| (pos, chunk.as_ref()))
    }
}

impl fmt::Debug for World {
    // Not the chunks: each is up to 64 KiB.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("World")
            .field("chunks", &self.chunks.len())
            .field("registry_len", &self.registry.len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockProperties, Face, LocalPos, RegistryBuilder};

    const GREY: BlockProperties = BlockProperties {
        color: [0.5; 3],
        opaque: true,
        textures: None,
    };

    /// A world with `game:stone` and `game:dirt`.
    fn world() -> (World, BlockId, BlockId) {
        let mut builder = RegistryBuilder::new();
        let stone = builder.register("game:stone", GREY).unwrap();
        let dirt = builder.register("game:dirt", GREY).unwrap();
        (World::new(builder.build()), stone, dirt)
    }

    fn at(x: i64, y: i64, z: i64) -> WorldPos {
        WorldPos::new(x, y, z)
    }

    fn chunk_at(x: i64, y: i64, z: i64) -> ChunkPos {
        ChunkPos::new(x, y, z).unwrap()
    }

    #[test]
    fn a_world_reads_air_where_it_has_no_chunk() {
        let (world, _, _) = world();
        assert_eq!(world.block(at(5, 5, 5)), BlockId::AIR);
        assert_eq!(world.block(at(i64::MIN, i64::MAX, -1)), BlockId::AIR);
        assert!(world.chunk(chunk_at(0, 0, 0)).is_none());
        assert_eq!(world.chunks().count(), 0);
    }

    #[test]
    fn a_written_block_reads_back() {
        let (mut world, stone, dirt) = world();
        world.set_block(at(1, 2, 3), stone).unwrap();
        world.set_block(at(-1, -2, -3), dirt).unwrap();
        assert_eq!(world.block(at(1, 2, 3)), stone);
        assert_eq!(world.block(at(-1, -2, -3)), dirt);
        assert_eq!(world.block(at(1, 2, 4)), BlockId::AIR);
        let chunk = world.chunk(chunk_at(-1, -1, -1)).unwrap();
        assert_eq!(chunk.get(LocalPos::new(31, 30, 29).unwrap()), dirt);
    }

    #[test]
    fn writing_air_where_there_is_no_chunk_creates_none() {
        let (mut world, _, _) = world();
        world.set_block(at(40, 0, 0), BlockId::AIR).unwrap();
        world
            .set_blocks(&[(at(0, 0, 0), BlockId::AIR), (at(-9, 9, 9), BlockId::AIR)])
            .unwrap();
        assert_eq!(world.chunks().count(), 0);
        assert!(format!("{world:?}").contains("chunks: 0"));
    }

    #[test]
    fn writes_on_both_sides_of_a_chunk_border_land_in_two_chunks() {
        let (mut world, stone, dirt) = world();
        world.set_block(at(31, 0, 0), stone).unwrap();
        world.set_block(at(32, 0, 0), dirt).unwrap();
        world.set_block(at(-1, 0, 0), dirt).unwrap();
        world.set_block(at(0, 0, 0), stone).unwrap();
        assert_eq!(world.chunks().count(), 3);
        let local = |x| LocalPos::new(x, 0, 0).unwrap();
        let c0 = world.chunk(chunk_at(0, 0, 0)).unwrap();
        assert_eq!(c0.get(local(31)), stone);
        assert_eq!(c0.get(local(0)), stone);
        let c1 = world.chunk(chunk_at(1, 0, 0)).unwrap();
        assert_eq!(c1.get(local(0)), dirt);
        assert_eq!(c1.get(local(31)), BlockId::AIR);
        let cm = world.chunk(chunk_at(-1, 0, 0)).unwrap();
        assert_eq!(cm.get(local(31)), dirt);
    }

    #[test]
    fn the_extreme_blocks_can_be_written() {
        let (mut world, stone, _) = world();
        world
            .set_blocks(&[
                (at(i64::MIN, i64::MIN, i64::MIN), stone),
                (at(i64::MAX, i64::MAX, i64::MAX), stone),
            ])
            .unwrap();
        assert_eq!(world.block(at(i64::MIN, i64::MIN, i64::MIN)), stone);
        assert_eq!(world.block(at(i64::MAX, i64::MAX, i64::MAX)), stone);
        assert_eq!(world.chunks().count(), 2);
    }

    #[test]
    fn an_unknown_id_fails_and_a_batch_holding_one_writes_nothing() {
        let (mut world, stone, _) = world();
        // The id of a registry with more blocks than this one's.
        let mut bigger = RegistryBuilder::new();
        for name in ["game:a", "game:b", "game:c", "game:d"] {
            bigger.register(name, GREY).unwrap();
        }
        let foreign = bigger.register("game:e", GREY).unwrap();

        assert_eq!(
            world.set_block(at(0, 0, 0), foreign),
            Err(WorldError::UnknownBlock(foreign))
        );
        let batch = [(at(0, 0, 0), stone), (at(100, 0, 0), foreign)];
        assert_eq!(
            world.set_blocks(&batch),
            Err(WorldError::UnknownBlock(foreign))
        );
        assert_eq!(world.block(at(0, 0, 0)), BlockId::AIR);
        assert_eq!(world.chunks().count(), 0);
        // The counter did not move either: the next change is version 1.
        world.set_block(at(0, 0, 0), stone).unwrap();
        assert_eq!(world.chunk(chunk_at(0, 0, 0)).unwrap().version(), 1);
        assert!(
            WorldError::UnknownBlock(foreign)
                .to_string()
                .contains("registry")
        );
    }

    #[test]
    fn in_a_batch_the_later_entry_for_a_position_wins() {
        let (mut world, stone, dirt) = world();
        world
            .set_blocks(&[
                (at(3, 3, 3), stone),
                (at(70, 0, 0), stone),
                (at(3, 3, 3), dirt),
                (at(70, 0, 0), BlockId::AIR),
            ])
            .unwrap();
        assert_eq!(world.block(at(3, 3, 3)), dirt);
        assert_eq!(world.block(at(70, 0, 0)), BlockId::AIR);
    }

    #[test]
    fn a_batch_scattered_over_chunks_writes_all_of_them() {
        let (mut world, stone, dirt) = world();
        // Alternating chunks: no two neighbours share one.
        let edits: Vec<_> = (0..20)
            .map(|i| (at(i * 32, 0, 0), if i % 2 == 0 { stone } else { dirt }))
            .chain((0..20).map(|i| (at(i * 32 + 1, 0, 0), stone)))
            .collect();
        world.set_blocks(&edits).unwrap();
        assert_eq!(world.chunks().count(), 20);
        for &(pos, id) in &edits {
            assert_eq!(world.block(pos), id);
        }
    }

    #[test]
    fn a_call_that_changes_blocks_versions_each_chunk_it_changed_above_all_earlier() {
        let (mut world, stone, dirt) = world();
        world.set_block(at(0, 0, 0), stone).unwrap();
        let v_a = world.chunk(chunk_at(0, 0, 0)).unwrap().version();
        assert!(v_a > 0);

        // One batch over two chunks: both stamped, with one value above v_a.
        world
            .set_blocks(&[(at(1, 0, 0), stone), (at(32, 0, 0), dirt)])
            .unwrap();
        let v_b = world.chunk(chunk_at(0, 0, 0)).unwrap().version();
        let v_c = world.chunk(chunk_at(1, 0, 0)).unwrap().version();
        assert!(v_b > v_a);
        assert_eq!(v_b, v_c);

        // Another call on the second chunk only: the first keeps its version.
        world.set_block(at(33, 0, 0), dirt).unwrap();
        assert!(world.chunk(chunk_at(1, 0, 0)).unwrap().version() > v_b);
        assert_eq!(world.chunk(chunk_at(0, 0, 0)).unwrap().version(), v_b);
    }

    #[test]
    fn only_the_chunks_a_call_changed_are_stamped() {
        let (mut world, stone, _) = world();
        world.set_block(at(0, 0, 0), stone).unwrap();
        let before = world.chunk(chunk_at(0, 0, 0)).unwrap().version();
        // The same block again in chunk 0, a real change in chunk 1.
        world
            .set_blocks(&[(at(0, 0, 0), stone), (at(32, 0, 0), stone)])
            .unwrap();
        assert_eq!(world.chunk(chunk_at(0, 0, 0)).unwrap().version(), before);
        assert!(world.chunk(chunk_at(1, 0, 0)).unwrap().version() > before);
    }

    #[test]
    fn a_call_that_changes_nothing_leaves_versions_alone() {
        let (mut world, stone, _) = world();
        world.set_block(at(0, 0, 0), stone).unwrap();
        let before = world.chunk(chunk_at(0, 0, 0)).unwrap().version();
        world.set_block(at(0, 0, 0), stone).unwrap();
        world.set_block(at(1, 0, 0), BlockId::AIR).unwrap();
        world.set_blocks(&[]).unwrap();
        assert_eq!(world.chunk(chunk_at(0, 0, 0)).unwrap().version(), before);
        // And it took no value: the next change is the very next version.
        world.set_block(at(1, 0, 0), stone).unwrap();
        assert_eq!(
            world.chunk(chunk_at(0, 0, 0)).unwrap().version(),
            before + 1
        );
    }

    #[test]
    fn the_bytes_on_the_heap_stay_the_sum_over_the_chunks() {
        let (mut world, stone, dirt) = world();
        let added_up =
            |world: &World| -> usize { world.chunks().map(|(_, chunk)| chunk.heap_bytes()).sum() };
        let check = |world: &World, step: &str| {
            assert_eq!(world.heap_bytes(), added_up(world), "{step}");
        };
        let mut rock = ChunkBlocks::new();
        rock.fill(stone);
        let mixed = corners(dirt);
        let (a, b) = (chunk_at(0, 0, 0), chunk_at(1, 0, 0));
        check(&world, "empty");

        world.set_block(at(0, 0, 0), stone).unwrap();
        check(&world, "a write makes a chunk, an array");
        world.set_block(at(1, 0, 0), dirt).unwrap();
        check(&world, "a write into an array");
        world.replace_chunk(b, &rock).unwrap();
        check(&world, "a chunk of one block");
        world.replace_chunk(b, &rock).unwrap();
        check(&world, "the same again");
        world.set_block(at(32, 0, 0), stone).unwrap();
        check(&world, "a write that changes nothing");
        let held = world.share_chunk(b).unwrap();
        world.set_block(at(32, 0, 0), dirt).unwrap();
        check(&world, "an expansion of a chunk held elsewhere");
        assert_eq!(held.heap_bytes(), 0);
        assert!(world.heap_bytes() > 0);
        world.replace_chunk(b, &rock).unwrap();
        check(&world, "an array replaced by one block");
        world.replace_chunk(b, &mixed).unwrap();
        check(&world, "one block replaced by an array");
        let held = world.share_chunk(a).unwrap();
        world.replace_chunk(a, &rock).unwrap();
        check(&world, "a held array replaced");
        assert!(held.heap_bytes() > 0);
        world
            .set_blocks(&[(at(0, 0, 0), dirt), (at(64, 0, 0), stone)])
            .unwrap();
        check(&world, "a batch over two chunks, one expanded and one new");
        world.replace_chunk(a, &ChunkBlocks::new()).unwrap();
        check(&world, "a removal by air");
        world.remove_chunk(b).unwrap();
        check(&world, "a removal");
        assert!(world.remove_chunk(b).is_none());
        check(&world, "a removal of nothing");
        world.set_block(at(64, 0, 0), BlockId::AIR).unwrap();
        check(&world, "a chunk emptied block by block stays");
        world.remove_chunk(chunk_at(2, 0, 0)).unwrap();
        assert_eq!(world.heap_bytes(), 0);
    }

    /// Blocks with `id` at the two opposite corners, air elsewhere.
    fn corners(id: BlockId) -> ChunkBlocks {
        let mut blocks = ChunkBlocks::new();
        blocks.set(LocalPos::new(0, 0, 0).unwrap(), id);
        blocks.set(LocalPos::new(31, 31, 31).unwrap(), id);
        blocks
    }

    #[test]
    fn a_replaced_chunk_reads_back_every_block() {
        let (mut world, stone, dirt) = world();
        let pos = chunk_at(-1, 2, 3);
        // Something there before, which the replacement must not keep.
        world
            .set_block(pos.block(LocalPos::new(5, 5, 5).unwrap()), dirt)
            .unwrap();
        let mut blocks = corners(stone);
        blocks.set(LocalPos::new(1, 2, 3).unwrap(), dirt);

        assert_eq!(world.replace_chunk(pos, &blocks), Ok(true));
        let chunk = world.chunk(pos).unwrap();
        assert!(chunk.blocks().eq(blocks.blocks()));
        assert_eq!(world.chunks().count(), 1);

        // The world took a copy: writing the source does not reach it.
        blocks.fill(dirt);
        assert_eq!(
            world.block(pos.block(LocalPos::new(0, 0, 0).unwrap())),
            stone
        );
    }

    #[test]
    fn replacing_a_mixed_chunk_with_a_single_block_one_leaves_it_compact() {
        let (mut world, stone, dirt) = world();
        let pos = chunk_at(0, 0, 0);
        let mut rock = ChunkBlocks::new();
        rock.fill(stone);

        // In place, and in place of one someone else holds.
        for shared in [false, true] {
            world.replace_chunk(pos, &corners(dirt)).unwrap();
            assert_eq!(world.chunk(pos).unwrap().uniform(), None);
            let held = shared.then(|| world.share_chunk(pos).unwrap());

            assert_eq!(world.replace_chunk(pos, &rock), Ok(true));
            let chunk = world.chunk(pos).unwrap();
            assert_eq!(chunk.uniform(), Some(stone));
            assert!(chunk.blocks().all(|(_, id)| id == stone));
            if let Some(held) = held {
                assert_eq!(held.uniform(), None);
                assert!(held.blocks().eq(corners(dirt).blocks()));
            }
        }
    }

    #[test]
    fn a_shared_compact_chunk_does_not_change_when_the_world_is_written() {
        let (mut world, stone, dirt) = world();
        let pos = chunk_at(0, 0, 0);
        let mut rock = ChunkBlocks::new();
        rock.fill(stone);
        world.replace_chunk(pos, &rock).unwrap();
        let held = world.share_chunk(pos).unwrap();

        // The same block again neither copies nor expands.
        world.set_block(at(1, 0, 0), stone).unwrap();
        assert_eq!(address(&world, pos), Arc::as_ptr(&held));
        assert_eq!(held.uniform(), Some(stone));

        world.set_block(at(1, 0, 0), dirt).unwrap();
        assert_eq!(held.uniform(), Some(stone));
        assert!(held.blocks().all(|(_, id)| id == stone));
        let chunk = world.chunk(pos).unwrap();
        assert_eq!(chunk.uniform(), None);
        assert_eq!(
            chunk.blocks().filter(|&(_, id)| id == stone).count(),
            32_767
        );
        assert_eq!(world.block(at(1, 0, 0)), dirt);

        // Writing the old block back does not compact.
        world.set_block(at(1, 0, 0), stone).unwrap();
        assert_eq!(world.chunk(pos).unwrap().uniform(), None);
        assert_eq!(world.replace_chunk(pos, &rock), Ok(false));
    }

    #[test]
    fn replacing_with_equal_blocks_keeps_the_version_and_the_counter() {
        let (mut world, stone, _) = world();
        let pos = chunk_at(0, 0, 0);
        assert_eq!(world.replace_chunk(pos, &corners(stone)), Ok(true));
        let before = world.chunk(pos).unwrap().version();

        assert_eq!(world.replace_chunk(pos, &corners(stone)), Ok(false));
        assert_eq!(world.chunk(pos).unwrap().version(), before);
        // No value was taken: the next change is the very next version.
        world.set_block(at(1, 0, 0), stone).unwrap();
        assert_eq!(world.chunk(pos).unwrap().version(), before + 1);
    }

    #[test]
    fn a_replacement_that_changes_a_chunk_versions_it_above_all_earlier() {
        let (mut world, stone, dirt) = world();
        let (a, b) = (chunk_at(0, 0, 0), chunk_at(1, 0, 0));
        world.replace_chunk(a, &corners(stone)).unwrap();
        world.set_block(at(32, 0, 0), stone).unwrap();
        let v_b = world.chunk(b).unwrap().version();

        assert_eq!(world.replace_chunk(a, &corners(dirt)), Ok(true));
        assert!(world.chunk(a).unwrap().version() > v_b);
        assert_eq!(world.chunk(b).unwrap().version(), v_b);
    }

    #[test]
    fn replacing_with_air_removes_a_chunk_and_makes_none() {
        let (mut world, stone, _) = world();
        let pos = chunk_at(0, 0, 0);
        let air = ChunkBlocks::new();
        assert_eq!(world.replace_chunk(pos, &air), Ok(false));
        assert_eq!(world.chunks().count(), 0);

        world.replace_chunk(pos, &corners(stone)).unwrap();
        let before = world.chunk(pos).unwrap().version();
        assert_eq!(world.replace_chunk(pos, &air), Ok(true));
        assert!(world.chunk(pos).is_none());
        assert_eq!(world.chunks().count(), 0);

        // The chunk made again is above the one removed, and above the
        // removal, which took a value.
        world.replace_chunk(pos, &corners(stone)).unwrap();
        assert_eq!(world.chunk(pos).unwrap().version(), before + 2);
    }

    #[test]
    fn a_chunk_emptied_block_by_block_stays_when_replaced_with_air() {
        let (mut world, stone, _) = world();
        let pos = chunk_at(0, 0, 0);
        world.set_block(at(0, 0, 0), stone).unwrap();
        world.set_block(at(0, 0, 0), BlockId::AIR).unwrap();
        let before = world.chunk(pos).unwrap().version();

        assert_eq!(world.replace_chunk(pos, &ChunkBlocks::new()), Ok(false));
        assert_eq!(world.chunk(pos).unwrap().version(), before);
    }

    #[test]
    fn replacing_with_an_unknown_id_writes_nothing() {
        let (mut world, stone, _) = world();
        let mut bigger = RegistryBuilder::new();
        for name in ["game:a", "game:b"] {
            bigger.register(name, GREY).unwrap();
        }
        let foreign = bigger.register("game:c", GREY).unwrap();
        let (held, empty) = (chunk_at(0, 0, 0), chunk_at(1, 0, 0));
        world.replace_chunk(held, &corners(stone)).unwrap();
        let before = world.chunk(held).unwrap().version();

        // The foreign id last in storage order, after many valid changes.
        let mut blocks = ChunkBlocks::new();
        blocks.fill(stone);
        blocks.set(LocalPos::new(31, 31, 31).unwrap(), foreign);
        for pos in [held, empty] {
            assert_eq!(
                world.replace_chunk(pos, &blocks),
                Err(WorldError::UnknownBlock(foreign))
            );
        }
        assert!(
            world
                .chunk(held)
                .unwrap()
                .blocks()
                .eq(corners(stone).blocks())
        );
        assert_eq!(world.chunk(held).unwrap().version(), before);
        assert!(world.chunk(empty).is_none());
        // The counter did not move either.
        world.set_block(at(1, 0, 0), stone).unwrap();
        assert_eq!(world.chunk(held).unwrap().version(), before + 1);
    }

    /// The faces of the chunk at `pos` whose border has the version `stamp`.
    fn stamped(world: &World, pos: ChunkPos, stamp: u64) -> Vec<Face> {
        let chunk = world.chunk(pos).unwrap();
        Face::ALL
            .into_iter()
            .filter(|&face| chunk.border_version(face) == stamp)
            .collect()
    }

    #[test]
    fn a_block_stamps_the_borders_that_hold_it() {
        use Face::{NegX, NegY, NegZ, PosX, PosY, PosZ};
        let cases: [([i64; 3], &[Face]); 8] = [
            // Inside, on a face, an edge and a corner, at both ends.
            ([5, 6, 7], &[]),
            ([0, 6, 7], &[NegX]),
            ([5, 31, 7], &[PosY]),
            ([31, 6, 0], &[PosX, NegZ]),
            ([0, 0, 7], &[NegX, NegY]),
            ([31, 31, 31], &[PosX, PosY, PosZ]),
            ([0, 0, 0], &[NegX, NegY, NegZ]),
            ([30, 1, 30], &[]),
        ];
        for ([x, y, z], faces) in cases {
            let (mut world, stone, _) = world();
            // In a chunk at negative coordinates, where the local position is
            // not the remainder of a division.
            let pos = chunk_at(-1, -2, 3);
            let origin = pos.origin();
            let block = at(origin.x + x, origin.y + y, origin.z + z);
            world.set_block(block, stone).unwrap();
            let stamp = world.version();
            assert_eq!(stamped(&world, pos, stamp), faces, "{x} {y} {z}");
            // The other borders were only ever air.
            assert_eq!(stamped(&world, pos, 0).len(), 6 - faces.len());

            // Turning it to air changes the same layers again.
            world.set_block(block, BlockId::AIR).unwrap();
            assert_eq!(stamped(&world, pos, stamp + 1), faces, "{x} {y} {z}");
        }
    }

    #[test]
    fn writing_the_same_block_stamps_no_border() {
        let (mut world, stone, _) = world();
        let pos = chunk_at(0, 0, 0);
        world.set_block(at(0, 0, 0), stone).unwrap();
        let chunk = world.chunk(pos).unwrap();
        let before = Face::ALL.map(|face| chunk.border_version(face));

        world.set_block(at(0, 0, 0), stone).unwrap();
        world.set_block(at(31, 31, 31), BlockId::AIR).unwrap();
        // A batch that does change the chunk, inside it, beside a block that is
        // written again as it is.
        world
            .set_blocks(&[(at(0, 0, 0), stone), (at(5, 5, 5), stone)])
            .unwrap();
        let chunk = world.chunk(pos).unwrap();
        assert_eq!(Face::ALL.map(|face| chunk.border_version(face)), before);
        assert_eq!(chunk.version(), world.version());
    }

    #[test]
    fn replacing_and_restoring_a_chunk_stamp_all_six_borders() {
        let (mut world, stone, _) = world();
        let pos = chunk_at(0, 0, 0);
        // No block of it on any border.
        let mut inside = ChunkBlocks::new();
        inside.set(LocalPos::new(5, 5, 5).unwrap(), stone);

        // A new chunk.
        world.replace_chunk(pos, &inside).unwrap();
        assert_eq!(stamped(&world, pos, world.version()), Face::ALL);

        // In place.
        inside.set(LocalPos::new(6, 5, 5).unwrap(), stone);
        world.replace_chunk(pos, &inside).unwrap();
        assert_eq!(stamped(&world, pos, world.version()), Face::ALL);

        // In place of one someone else holds, which keeps its own.
        let held = world.share_chunk(pos).unwrap();
        let held_version = held.version();
        inside.set(LocalPos::new(7, 5, 5).unwrap(), stone);
        world.replace_chunk(pos, &inside).unwrap();
        assert_eq!(stamped(&world, pos, world.version()), Face::ALL);
        assert_eq!(held.border_version(Face::PosX), held_version);
    }

    #[test]
    fn chunks_come_in_chunk_pos_order() {
        let (mut world, stone, _) = world();
        for (x, y, z) in [(64, 0, 0), (0, 32, 0), (0, 0, 32), (-32, 0, 0), (0, 0, 0)] {
            world.set_block(at(x, y, z), stone).unwrap();
        }
        let order: Vec<_> = world.chunks().map(|(p, _)| (p.x(), p.y(), p.z())).collect();
        assert_eq!(
            order,
            [(-1, 0, 0), (0, 0, 0), (0, 0, 1), (0, 1, 0), (2, 0, 0)]
        );
    }

    /// A registry of opaque blocks of these names, ids in order.
    fn registry_of(names: &[&str]) -> BlockRegistry {
        let mut builder = RegistryBuilder::new();
        for name in names {
            let properties = BlockProperties {
                color: [1.0; 3],
                opaque: true,
                textures: None,
            };
            builder.register(name, properties).expect("a new name");
        }
        builder.build()
    }

    #[test]
    fn a_registry_with_the_same_ids_and_more_replaces_the_old_one() {
        let mut world = World::new(registry_of(&["t:a"]));
        let a = world.registry().id("t:a").unwrap();
        let pos = WorldPos::new(0, 0, 0);
        world.set_block(pos, a).unwrap();
        let version = world.version();

        world.replace_registry(registry_of(&["t:a", "t:b"]));
        assert_eq!((world.version(), world.block(pos)), (version, a));
        let b = world.registry().id("t:b").unwrap();
        world.set_block(pos, b).unwrap();
        assert_eq!(world.block(pos), b);
    }

    #[test]
    #[should_panic(expected = "keeps its blocks' ids")]
    fn a_registry_that_moves_an_id_does_not_replace_the_old_one() {
        let mut world = World::new(registry_of(&["t:a", "t:b"]));
        world.replace_registry(registry_of(&["t:b", "t:a"]));
    }

    #[test]
    fn the_registry_is_the_one_the_world_was_made_with() {
        let (world, stone, _) = world();
        assert_eq!(world.registry().name(stone), Some("game:stone"));
    }

    #[test]
    fn debug_of_a_world_is_short() {
        let (mut world, stone, _) = world();
        world.set_block(at(0, 0, 0), stone).unwrap();
        let text = format!("{world:?}");
        assert!(text.contains("chunks: 1"), "{text}");
        assert!(text.contains("registry_len: 3"), "{text}");
        assert!(text.len() < 100, "{text}");
    }

    /// The chunk's address: a write that copied it would change it.
    fn address(world: &World, pos: ChunkPos) -> *const Chunk {
        std::ptr::from_ref(world.chunk(pos).unwrap())
    }

    #[test]
    fn a_held_chunk_does_not_change_when_the_world_is_written() {
        let (mut world, stone, dirt) = world();
        let pos = chunk_at(0, 0, 0);
        world.replace_chunk(pos, &corners(stone)).unwrap();
        let held = world.share_chunk(pos).unwrap();
        let version = held.version();
        let unchanged = |held: &Chunk| {
            assert!(held.blocks().eq(corners(stone).blocks()));
            assert_eq!(held.version(), version);
        };

        world.set_block(at(1, 0, 0), dirt).unwrap();
        unchanged(&held);
        assert_eq!(world.block(at(1, 0, 0)), dirt);
        // The new chunk took the rest of the blocks with it.
        assert_eq!(world.block(at(31, 31, 31)), stone);
        assert!(world.chunk(pos).unwrap().version() > version);

        let held_again = world.share_chunk(pos).unwrap();
        world.replace_chunk(pos, &corners(dirt)).unwrap();
        assert_eq!(held_again.get(LocalPos::new(1, 0, 0).unwrap()), dirt);
        assert_eq!(held_again.get(LocalPos::new(0, 0, 0).unwrap()), stone);
        assert!(
            world
                .chunk(pos)
                .unwrap()
                .blocks()
                .eq(corners(dirt).blocks())
        );

        world.replace_chunk(pos, &ChunkBlocks::new()).unwrap();
        unchanged(&held);
    }

    #[test]
    fn an_unshared_write_does_not_copy_the_chunk() {
        let (mut world, stone, dirt) = world();
        let pos = chunk_at(0, 0, 0);
        world.replace_chunk(pos, &corners(stone)).unwrap();
        let before = address(&world, pos);

        world.set_block(at(1, 0, 0), dirt).unwrap();
        assert_eq!(address(&world, pos), before);
        world.replace_chunk(pos, &corners(dirt)).unwrap();
        assert_eq!(address(&world, pos), before);
    }

    #[test]
    fn writing_what_is_there_does_not_copy_a_shared_chunk() {
        let (mut world, stone, _) = world();
        let pos = chunk_at(0, 0, 0);
        world.replace_chunk(pos, &corners(stone)).unwrap();
        let held = world.share_chunk(pos).unwrap();

        world.set_block(at(0, 0, 0), stone).unwrap();
        world.replace_chunk(pos, &corners(stone)).unwrap();
        assert_eq!(address(&world, pos), Arc::as_ptr(&held));
    }

    #[test]
    fn a_removed_chunk_keeps_its_blocks_and_the_removal_takes_a_version() {
        let (mut world, stone, _) = world();
        let pos = chunk_at(-1, 0, 2);
        assert_eq!(world.version(), 0);
        world.replace_chunk(pos, &corners(stone)).unwrap();
        assert_eq!(world.version(), 1);

        let removed = world.remove_chunk(pos).unwrap();
        assert_eq!(world.version(), 2);
        assert!(removed.blocks().eq(corners(stone).blocks()));
        assert_eq!(removed.version(), 1);
        assert!(world.chunk(pos).is_none());
        assert_eq!(world.block(pos.origin()), BlockId::AIR);

        // Nothing there now: no change, no version.
        assert!(world.remove_chunk(pos).is_none());
        assert!(world.share_chunk(pos).is_none());
        assert_eq!(world.version(), 2);
    }
}
