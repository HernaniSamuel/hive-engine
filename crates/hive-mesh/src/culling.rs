//! The face-culling mesher: a face is emitted unless an opaque block hides it.

use hive_world::{BlockId, CHUNK_SIZE, Chunk, Face, LocalPos};

use crate::Mesher;
use crate::mesh::ChunkMesh;
use crate::view::ChunkView;

/// Blocks along one side of a chunk, as an index type.
pub(crate) const SIDE: usize = CHUNK_SIZE as usize;

/// The same, as the `u8` a cell coordinate is.
const SIDE_U8: u8 = CHUNK_SIZE as u8;

/// Blocks in a chunk.
const VOLUME: usize = SIDE * SIDE * SIDE;

/// The step in the scratch array from a block to the next along each axis, in
/// the storage order [`hive_world::Chunk::blocks`] documents (`x` fastest, then
/// `z`, then `y`): index = `x + 32·z + 1024·y`.
pub(crate) const STRIDE: [usize; 3] = [1, SIDE * SIDE, SIDE];

/// Emits the faces of every non-air block that are not hidden by an opaque
/// block across them. Name `"culling"`.
///
/// The rule (ADR 0014): a face is dropped only when the block across it is
/// opaque. Air is not opaque, nor is an id the [`BlockTable`](crate::BlockTable)
/// lacks, nor a block of a missing neighbour chunk, which reads like air; so a
/// face on the chunk's border is drawn until the neighbour chunk exists and has
/// an opaque block there, and its mesh must be rebuilt when the neighbour
/// changes. A non-opaque block (`opaque: false`) is drawn like any other and
/// only hides nothing.
///
/// # How it is fast
///
/// The chunk is copied once, through [`hive_world::Chunk::blocks`], into a
/// scratch array of ids in that documented order, so a block's inner
/// neighbours are index offsets and no position is built per face. Only blocks
/// on the chunk's six faces read a neighbour chunk, through
/// [`ChunkView::neighbour`] and `Chunk::get`. The array is 64 KiB on the heap
/// (the stack is small on the web), allocated once per call: the trait takes
/// `&self` and is `Send + Sync`, so there is nowhere to keep it, and the
/// benchmark counts it.
///
/// A chunk stored as one block ([`hive_world::Chunk::uniform`]) needs no such
/// array if it is air or opaque; any other takes the loop over every block. Air
/// and a buried chunk ([`ChunkView::is_buried`]) give an empty mesh at once. Of
/// another opaque one only the blocks on the borders are visited, every block
/// inside being hidden, in the same order, so the mesh is the one the array
/// would give.
#[derive(Clone, Copy, Debug, Default)]
pub struct CullingMesher;

impl Mesher for CullingMesher {
    fn name(&self) -> &'static str {
        "culling"
    }

    fn mesh(&self, view: &ChunkView<'_>, out: &mut ChunkMesh) {
        out.clear();
        let table = view.table();
        if let Some(id) = view.chunk().uniform() {
            if id == BlockId::AIR || view.is_buried() {
                return;
            }
            // A block that is not opaque hides nothing, inside the chunk
            // either: it takes the loop over every block.
            if table.is_opaque(id) {
                mesh_borders(view, id, out);
                return;
            }
        }
        let ids = copy_ids(view.chunk());

        let mut index = 0;
        // `u8` coordinates, as `push_quad` and `LocalPos` take them.
        for y in 0..SIDE_U8 {
            for z in 0..SIDE_U8 {
                for x in 0..SIDE_U8 {
                    let id = ids[index];
                    if id != BlockId::AIR {
                        let cell = [x, y, z];
                        let color = table.color(id);
                        for face in Face::ALL {
                            if !hides(view, &ids, index, cell, face) {
                                out.push_quad(cell, face, color, table.texture(id, face));
                            }
                        }
                    }
                    index += 1;
                }
            }
        }
    }
}

/// The ids of every block of `chunk`, in the order of
/// [`hive_world::Chunk::blocks`], so that [`STRIDE`] finds a position.
pub(crate) fn copy_ids(chunk: &Chunk) -> Vec<BlockId> {
    let mut ids = Vec::with_capacity(VOLUME);
    ids.extend(chunk.blocks().map(|(_, id)| id));
    // `blocks` gives every position; the meshers index by position.
    debug_assert_eq!(ids.len(), VOLUME);
    ids
}

/// The mesh of a chunk whose every block is the opaque `id`: the faces on the
/// chunk's borders that no neighbour hides, block by block in the order of
/// [`hive_world::Chunk::blocks`] and face by face in that of [`Face::ALL`].
fn mesh_borders(view: &ChunkView<'_>, id: BlockId, out: &mut ChunkMesh) {
    let table = view.table();
    let color = table.color(id);
    let last = SIDE_U8 - 1;
    for y in 0..SIDE_U8 {
        for z in 0..SIDE_U8 {
            // A row on a border of `y` or `z` is visited whole, another only
            // at its two ends.
            let whole = y == 0 || y == last || z == 0 || z == last;
            let step = if whole { 1 } else { usize::from(last) };
            for x in (0..SIDE_U8).step_by(step) {
                let cell = [x, y, z];
                for face in Face::ALL {
                    let border = if face.is_positive() { last } else { 0 };
                    if cell[face.axis()] == border && !neighbour_hides(view, cell, face) {
                        out.push_quad(cell, face, color, table.texture(id, face));
                    }
                }
            }
        }
    }
}

/// Whether the block across `face` of the block at `at` (`index` in `ids`) is
/// opaque.
fn hides(view: &ChunkView<'_>, ids: &[BlockId], index: usize, at: [u8; 3], face: Face) -> bool {
    let axis = face.axis();
    let across = if face.is_positive() {
        if at[axis] == SIDE_U8 - 1 {
            return neighbour_hides(view, at, face);
        }
        index + STRIDE[axis]
    } else {
        if at[axis] == 0 {
            return neighbour_hides(view, at, face);
        }
        index - STRIDE[axis]
    };
    view.table().is_opaque(ids[across])
}

/// Whether the block of the neighbour chunk across `face` that touches the
/// block at `at` is opaque; a missing chunk is air. The coordinate of `at`
/// along the face's axis is not read.
pub(crate) fn neighbour_hides(view: &ChunkView<'_>, at: [u8; 3], face: Face) -> bool {
    let Some(chunk) = view.neighbour(face) else {
        return false;
    };
    // The block across a border is on the opposite border, with the other two
    // coordinates unchanged.
    let mut local = at;
    local[face.axis()] = if face.is_positive() { 0 } else { SIDE_U8 - 1 };
    let [x, y, z] = local;
    LocalPos::new(x, y, z).is_some_and(|pos| view.table().is_opaque(chunk.get(pos)))
}
