//! `hive-mesh`, the system that turns a chunk into GPU-ready geometry, behind
//! a trait so that meshers can be swapped and measured side by side.
//!
//! This crate is layer 2. It depends on `hive-world` (layer 1), on
//! `hive-diagnostics` (layer 0) for the metric names and on `bytemuck`. It
//! implements the "swappable implementations" rule of `docs/ARCHITECTURE.md`
//! with ADR 0014, and reads the world only through contract 1 (`Chunk::get`,
//! `Chunk::blocks`, `Chunk::uniform` and `World::share_chunk`, never its
//! storage).
//!
//! # What it does
//!
//! - [`Mesher`]: `name` and `mesh(&ChunkView, &mut ChunkMesh)`, which clears
//!   the output and fills it, so a caller reuses allocations. A mesher is
//!   `Send + Sync`, so that it can run on any thread.
//! - [`NaiveMesher`]: six faces for every block that is not air, as the
//!   instanced cubes of M3 are drawn.
//! - [`CullingMesher`]: the same, minus the faces an opaque block across them
//!   hides, neighbour chunks included. It skips the inside of a chunk stored
//!   as one opaque block, and all of one that is buried.
//! - [`BinaryGreedyMesher`]: the culling mesh with neighbouring faces that
//!   look the same merged into rectangles, found 32 blocks at a time
//!   (ADR 0039).
//! - [`ChunkMesh`] and [`MeshQuad`]: the output, which `hive-render` uploads as
//!   it is. A [`ChunkMesh`] is one 8-byte record a face (a rectangle of whole
//!   blocks), with the bits of ADR 0042 and no indices (the renderer's one
//!   index buffer serves every mesh); [`MeshQuad::corners`] gives the four
//!   corners the shader computes from a record.
//! - [`Face`]: the six faces in the order of `cube.wgsl`, re-exported from
//!   `hive-world`.
//! - [`BlockTable`]: whether each block is opaque, its color, and the texture
//!   ([`NO_TEXTURE`] for none) and [`FaceLook`] of each face, built from a
//!   frozen registry so the meshing loop touches no `String`. After a reload
//!   replaced the registry (ADR 0036), [`BlockTable::draws_alike_in`] says
//!   whether old meshes still hold.
//! - [`FaceLook`]: a face's color and texture layer as a mesh can hold them
//!   (ADR 0042): the color clamped to `0.0..=1.0` and rounded to 256 sRGB
//!   steps a channel, the layer in 12 bits. Faces with equal looks are drawn
//!   the same, and the greedy mesher merges them.
//! - [`ChunkView`]: the chunk, its six face neighbours and the table.
//!   [`ChunkView::is_buried`] says, without reading a block, that no face can
//!   show.
//! - [`ChunkSnapshot`]: the same, held rather than borrowed, to be meshed on
//!   another thread while the world changes.
//! - [`MESH`] and [`MESH_CHUNKS`]: the names of the metrics the caller
//!   records.
//!
//! - [`ChunkSnapshot::encode`] and [`ChunkMesh::encode`], with their
//!   `decode`: what a mesher reads and what it makes, as bytes, so that it can
//!   run in another copy of the program (ADR 0043). The example `mesh_cases`
//!   checks that in WebAssembly.
//!
//! # What it deliberately does not do
//!
//! - It draws nothing and knows no GPU: [`MeshQuad`] is plain data.
//! - It holds no picture and no texture coordinate: a record names a layer, and
//!   the shader takes the coordinates from the position.
//! - It records no metric: the caller times the call (it owns the frame).
//! - It does not cache, schedule or version meshes: whoever meshes remeshes a
//!   chunk when its version, or a neighbour's facing border version
//!   (`Chunk::border_version`), changes (ADRs 0013, 0023), on whatever
//!   thread it likes (`hive` meshes a streamed world in jobs, from a
//!   [`ChunkSnapshot`]).
//! - It puts no light and no ambient occlusion in a mesh, nor merges by them:
//!   phase 3 finds them by position (ADR 0039).
//! - It merges no faces across chunks.
//! - It has no transparent blocks: `opaque: false` only stops a block from
//!   hiding its neighbours' faces.
//!
//! # Invariants
//!
//! - Positions are chunk-local, in `0..=32`: a mesh does not depend on where
//!   its chunk is.
//! - Every rectangle of a mesh lies inside its chunk and is one block deep,
//!   and its corners run counter-clockwise seen from outside.
//! - A missing neighbour chunk, or an id the [`BlockTable`] lacks, reads like
//!   air.

mod culling;
mod face;
mod greedy;
mod look;
mod mesh;
mod metrics;
mod naive;
mod table;
mod view;

pub use culling::CullingMesher;
pub use greedy::BinaryGreedyMesher;
pub use look::FaceLook;
pub use mesh::{ChunkMesh, MeshQuad};
pub use metrics::{MESH, MESH_CHUNKS};
pub use naive::NaiveMesher;
pub use table::{BlockTable, NO_TEXTURE};
pub use view::{ChunkSnapshot, ChunkView};

/// Defined in `hive-world`, which versions a chunk's borders by it (ADR 0023),
/// and re-exported here for the users of meshes.
pub use hive_world::Face;

/// The next `N` bytes of `bytes`, which moves past them, for the decoders.
///
/// # Panics
///
/// Panics if fewer than `N` are left.
fn take<const N: usize>(bytes: &mut &[u8]) -> [u8; N] {
    let (&head, rest) = bytes
        .split_first_chunk()
        .expect("bytes that `encode` wrote");
    *bytes = rest;
    head
}

/// Turns one chunk into a mesh (ADR 0014).
///
/// Every implementation passes the same tests and runs in the same benchmark;
/// an old one stays as a reference for the new. Its output obeys the
/// invariants of the [crate docs](crate).
pub trait Mesher: Send + Sync {
    /// A short stable name, for tests, benchmarks and the debug panel.
    fn name(&self) -> &'static str;

    /// Clears `out` and fills it with the geometry of `view`'s chunk. `out`'s
    /// allocations are kept, so reusing one mesh makes no allocation once it
    /// is big enough.
    fn mesh(&self, view: &ChunkView<'_>, out: &mut ChunkMesh);
}
