//! What a mesher sees of the world: a chunk, its six neighbours and the table,
//! borrowed ([`ChunkView`]) or held ([`ChunkSnapshot`]).

use std::sync::Arc;

use hive_world::{Chunk, ChunkPos, Face, World};

use crate::table::BlockTable;
use crate::take;

/// A chunk, the chunks that share a face with it and the [`BlockTable`]: all a
/// [`Mesher`](crate::Mesher) reads (ADR 0014).
///
/// A missing neighbour (the world has no chunk there, or the position would be
/// outside [`ChunkPos::MIN`]`..=`[`ChunkPos::MAX`]) is `None`, and a mesher
/// reads it as air. The 20 chunks that touch only at an edge or a corner are
/// not here: they matter only to per-vertex ambient occlusion (phase 3).
///
/// Of a neighbour, a mesher reads only its border that touches the chunk, the
/// layer of the [`Face::opposite`] face: a cached mesh is rebuilt when that
/// layer's [`Chunk::border_version`] changes and at no other edit of the
/// neighbour (ADR 0023). A mesher that needs to read deeper changes that rule
/// with it, or its meshes go stale.
/// [`is_buried`](Self::is_buried) also asks how a neighbour is stored, which
/// keeps the rule: it only spares the work of finding no face, so the mesh is
/// still that of the facing layer.
#[derive(Clone, Copy, Debug)]
pub struct ChunkView<'a> {
    chunk: &'a Chunk,
    neighbours: [Option<&'a Chunk>; 6],
    table: &'a BlockTable,
}

impl<'a> ChunkView<'a> {
    /// The view of the chunk at `pos`, or `None` if `world` has no chunk
    /// there. `table` should come from `world`'s registry.
    ///
    /// Six `BTreeMap` lookups, which a caller that asks for many chunks every
    /// frame pays for.
    pub fn new(world: &'a World, table: &'a BlockTable, pos: ChunkPos) -> Option<Self> {
        let chunk = world.chunk(pos)?;
        let neighbours = Face::ALL.map(|face| world.chunk(neighbour_pos(pos, face)?));
        Some(Self {
            chunk,
            neighbours,
            table,
        })
    }

    /// The chunk being meshed.
    pub fn chunk(&self) -> &'a Chunk {
        self.chunk
    }

    /// The chunk across `face`, or `None` if there is none. A mesher reads only
    /// the layer of blocks touching this chunk (see [`ChunkView`]).
    pub fn neighbour(&self, face: Face) -> Option<&'a Chunk> {
        self.neighbours[face.index() as usize]
    }

    /// The table of what each block is.
    pub fn table(&self) -> &'a BlockTable {
        self.table
    }

    /// Whether no face of the chunk can show, known without reading a block:
    /// it and its six neighbours are each stored as one block
    /// ([`Chunk::uniform`]) that is opaque, as rock underground is. A mesh
    /// that drops hidden faces is then empty.
    ///
    /// `false` does not mean that a face shows: a chunk of equal blocks held
    /// as an array counts as mixed, and a missing neighbour as air.
    pub fn is_buried(&self) -> bool {
        let opaque = |chunk: &Chunk| chunk.uniform().is_some_and(|id| self.table.is_opaque(id));
        opaque(self.chunk) && self.neighbours.iter().all(|&n| n.is_some_and(opaque))
    }
}

/// What a [`ChunkView`] reads, held instead of borrowed: the chunk, its six
/// face neighbours and the table, all shared. It does not borrow the world, so
/// it can be meshed on another thread while the world changes, and it keeps
/// showing the blocks of the moment it was made.
///
/// Making one copies no block. While it lives, the first write to one of its
/// chunks copies that chunk (see [`World`]).
#[derive(Clone, Debug)]
pub struct ChunkSnapshot {
    chunk: Arc<Chunk>,
    neighbours: [Option<Arc<Chunk>>; 6],
    table: Arc<BlockTable>,
}

impl ChunkSnapshot {
    /// The snapshot of the chunk at `pos`, or `None` if `world` has no chunk
    /// there. `table` should come from `world`'s registry. Neighbours are
    /// missing as in [`ChunkView::new`].
    pub fn new(world: &World, table: Arc<BlockTable>, pos: ChunkPos) -> Option<Self> {
        let chunk = world.share_chunk(pos)?;
        let neighbours = Face::ALL.map(|face| world.share_chunk(neighbour_pos(pos, face)?));
        Some(Self {
            chunk,
            neighbours,
            table,
        })
    }

    /// Appends to `out` what a mesher may read of the snapshot, to mesh it in
    /// another copy of the program (ADR 0043): the chunk, the border of each
    /// neighbour that touches it, and the table. The bytes are no format:
    /// never store them.
    pub fn encode(&self, out: &mut Vec<u8>) {
        self.chunk.encode(out);
        for (face, neighbour) in Face::ALL.into_iter().zip(&self.neighbours) {
            // Whether there is one, then its blocks.
            out.push(u8::from(neighbour.is_some()));
            if let Some(neighbour) = neighbour {
                neighbour.encode_border(face.opposite(), out);
            }
        }
        self.table.encode(out);
    }

    /// The snapshot that [`encode`](Self::encode) wrote at the start of
    /// `bytes`; `bytes` moves past it. Every mesher makes of it the mesh it
    /// makes of the one encoded: the chunk and each neighbour keep whether
    /// they are stored as one block ([`ChunkView::is_buried`]), and the
    /// neighbours hold only the layer a mesher reads. The chunks' versions are
    /// 0.
    ///
    /// # Panics
    ///
    /// May panic on bytes that `encode` did not write.
    pub fn decode(bytes: &mut &[u8]) -> Self {
        let chunk = Arc::new(Chunk::decode(bytes));
        let neighbours = std::array::from_fn(|_| {
            (take::<1>(bytes) != [0]).then(|| Arc::new(Chunk::decode(bytes)))
        });
        Self {
            chunk,
            neighbours,
            table: Arc::new(BlockTable::decode(bytes)),
        }
    }

    /// The view a [`Mesher`](crate::Mesher) reads.
    pub fn view(&self) -> ChunkView<'_> {
        ChunkView {
            chunk: &self.chunk,
            neighbours: self.neighbours.each_ref().map(Option::as_deref),
            table: &self.table,
        }
    }
}

/// The chunk position across `face` from `pos`, or `None` past the edge of the
/// world: `ChunkPos::new` leaves it with no neighbour. The sum itself cannot
/// overflow, a chunk coordinate being within 2^58.
fn neighbour_pos(pos: ChunkPos, face: Face) -> Option<ChunkPos> {
    let [dx, dy, dz] = face.normal();
    ChunkPos::new(
        pos.x() + i64::from(dx),
        pos.y() + i64::from(dy),
        pos.z() + i64::from(dz),
    )
}
