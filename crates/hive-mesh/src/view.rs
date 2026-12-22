//! What a mesher sees of the world: a chunk, its six neighbours and the table.

use hive_world::{Chunk, ChunkPos, World};

use crate::face::Face;
use crate::table::BlockTable;

/// A chunk, the chunks that share a face with it and the [`BlockTable`]: all a
/// [`Mesher`](crate::Mesher) reads (ADR 0014).
///
/// A missing neighbour (the world has no chunk there, or the position would be
/// outside [`ChunkPos::MIN`]`..=`[`ChunkPos::MAX`]) is `None`, and a mesher
/// reads it as air. The 20 chunks that touch only at an edge or a corner are
/// not here: they matter only to per-vertex ambient occlusion (phase 3).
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
    /// Six `BTreeMap` lookups: a cache that remeshes many chunks per frame is
    /// the caller to measure (M7).
    pub fn new(world: &'a World, table: &'a BlockTable, pos: ChunkPos) -> Option<Self> {
        let chunk = world.chunk(pos)?;
        let neighbours = Face::ALL.map(|face| {
            let [dx, dy, dz] = face.normal();
            // `checked_add` and `ChunkPos::new` leave the edge of the world
            // with no neighbour, instead of wrapping.
            let next = ChunkPos::new(
                pos.x().checked_add(dx)?,
                pos.y().checked_add(dy)?,
                pos.z().checked_add(dz)?,
            )?;
            world.chunk(next)
        });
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

    /// The chunk across `face`, or `None` if there is none.
    pub fn neighbour(&self, face: Face) -> Option<&'a Chunk> {
        self.neighbours[face.index() as usize]
    }

    /// The table of what each block is.
    pub fn table(&self) -> &'a BlockTable {
        self.table
    }
}
