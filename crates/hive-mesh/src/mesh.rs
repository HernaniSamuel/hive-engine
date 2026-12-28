//! The mesh a mesher makes: [`MeshVertex`] and [`ChunkMesh`] (ADR 0014).

use bytemuck::{Pod, Zeroable};

use hive_world::Face;

use crate::face::CORNERS;

/// One vertex of a chunk mesh, 32 bytes, with exactly the layout of the vertex
/// buffer `hive-render` uploads: there is no conversion between the two
/// (ADR 0014). A change here changes `mesh.wgsl` and nothing else.
///
/// The size is the sum of the fields (12 + 4 + 12 + 4): there is no padding for
/// `Pod` to refuse, and a test pins it.
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
#[repr(C)]
pub struct MeshVertex {
    /// Position in blocks, relative to the chunk's origin: every coordinate is
    /// in `0.0..=32.0` (a face on the chunk's far side lies at 32). The
    /// renderer adds the origin, so a mesh does not depend on where its chunk
    /// is.
    pub position: [f32; 3],
    /// The face the vertex belongs to: [`Face::index`], 0 to 5. The shader
    /// takes the normal from it.
    pub face: u32,
    /// Linear RGB, the block's debug color.
    pub color: [f32; 3],
    /// The layer of the texture array the face shows,
    /// `hive_world::TextureId::index`, or [`NO_TEXTURE`](crate::NO_TEXTURE).
    pub texture: u32,
}

/// The geometry of one chunk: the vertices of its quads.
///
/// # Invariant
///
/// A mesh is made of quads: each is 4 consecutive vertices, the corners in the
/// order `(−,−) (+,−) (+,+) (−,+)` along the face's `across` and `up` axes (see
/// [`Face`]), counter-clockwise seen from outside, so `vertices.len() == 4 *
/// quad_count()`. A mesh has no indices: the renderer draws every quad as the
/// triangles `0 1 2  0 2 3` of its four vertices, from one index buffer it
/// shares between all chunks, so the diagonal of every quad runs from its first
/// corner to its third, as it does on `cube.wgsl`'s instanced cubes. The
/// wireframe relies on the same order. A quad is a rectangle of one or more
/// blocks' faces. [`ChunkMesh::push_quad`] and [`ChunkMesh::push_rect`] keep
/// the invariant; the field is public so a renderer can upload the slice as it
/// is, and it checks that the vertices are a multiple of 4 with a
/// `debug_assert!` when it does. A future mesher of other shapes (block models)
/// changes the invariant and the wireframe with it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChunkMesh {
    /// The corners of every quad, 4 a quad.
    pub vertices: Vec<MeshVertex>,
}

impl ChunkMesh {
    /// An empty mesh with no memory allocated.
    pub fn new() -> Self {
        Self::default()
    }

    /// Empties the mesh and keeps its allocations, so a mesh reused for the
    /// next chunk does not allocate again.
    pub fn clear(&mut self) {
        self.vertices.clear();
    }

    /// Whether the mesh draws nothing.
    pub fn is_empty(&self) -> bool {
        self.vertices.is_empty()
    }

    /// How many triangles the quads are drawn as: two each.
    pub fn triangle_count(&self) -> usize {
        self.quad_count() * 2
    }

    /// How many quads the mesh holds (see the invariant).
    pub fn quad_count(&self) -> usize {
        self.vertices.len() / 4
    }

    /// Adds the quad of `face` of the block at `cell` (its chunk-local
    /// coordinates, each in `0..32`; a larger one only moves the quad out of
    /// the chunk, which the caller must not mean), in `color`, showing
    /// `texture` (a layer number, or [`NO_TEXTURE`](crate::NO_TEXTURE)). It is
    /// [`push_rect`](Self::push_rect) of one block.
    pub fn push_quad(&mut self, cell: [u8; 3], face: Face, color: [f32; 3], texture: u32) {
        let corners = &CORNERS[face.index() as usize];
        self.vertices
            .extend(corners.iter().map(|corner| MeshVertex {
                position: [0, 1, 2].map(|axis| f32::from(cell[axis]) + f32::from(corner[axis])),
                face: face.index(),
                color,
                texture,
            }));
    }

    /// Adds one quad over the `face` of several blocks: a rectangle from the
    /// block at `cell`, `size` blocks along each of x, y and z, 1 along the
    /// face's own axis. `cell`, `color` and `texture` are as for
    /// [`push_quad`](Self::push_quad). A size of 0 or one that leaves the chunk
    /// is the caller's mistake and is not checked.
    ///
    /// # Panics
    ///
    /// In a debug build, panics if `size` is not 1 along the face's axis.
    pub fn push_rect(
        &mut self,
        cell: [u8; 3],
        size: [u8; 3],
        face: Face,
        color: [f32; 3],
        texture: u32,
    ) {
        debug_assert_eq!(size[face.axis()], 1, "a rectangle is one block deep");
        // Apart from `push_quad`, though its body is this one with every size
        // 1: the culling mesher calls that for every face, and sharing one body
        // made it measurably slower (`cargo bench -p hive-mesh`, up to 20% on a
        // full chunk). A test holds the two to the same quad.
        let corners = &CORNERS[face.index() as usize];
        self.vertices
            .extend(corners.iter().map(|corner| MeshVertex {
                position: [0, 1, 2].map(|axis| {
                    f32::from(cell[axis]) + f32::from(corner[axis]) * f32::from(size[axis])
                }),
                face: face.index(),
                color,
                texture,
            }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::NO_TEXTURE;

    #[test]
    fn a_vertex_is_32_bytes() {
        assert_eq!(size_of::<MeshVertex>(), 32);
        assert_eq!(align_of::<MeshVertex>(), 4);
    }

    #[test]
    fn push_quad_adds_a_quad_of_four_vertices() {
        let mut mesh = ChunkMesh::new();
        assert!(mesh.is_empty());
        mesh.push_quad([1, 2, 3], Face::PosX, [0.5; 3], 7);
        mesh.push_quad([0, 0, 0], Face::NegZ, [0.25; 3], NO_TEXTURE);
        assert_eq!(mesh.vertices.len(), 8);
        assert_eq!(mesh.quad_count(), 2);
        assert_eq!(mesh.triangle_count(), 4);
        // Every vertex of a quad carries the quad's color and texture.
        assert!(mesh.vertices[..4].iter().all(|v| v.texture == 7));
        assert!(mesh.vertices[4..].iter().all(|v| v.texture == NO_TEXTURE));
        assert_eq!(
            mesh.vertices[4].color.map(f32::to_bits),
            [0.25f32.to_bits(); 3]
        );
        // +X face of the block at (1, 2, 3): x = 2, y and z span the cell.
        let positions: Vec<_> = mesh.vertices[..4].iter().map(|v| v.position).collect();
        assert_eq!(
            positions,
            [
                [2.0, 2.0, 3.0],
                [2.0, 3.0, 3.0],
                [2.0, 3.0, 4.0],
                [2.0, 2.0, 4.0]
            ]
        );
    }

    #[test]
    fn clear_keeps_the_allocations() {
        let mut mesh = ChunkMesh::new();
        mesh.push_quad([0; 3], Face::PosY, [1.0; 3], NO_TEXTURE);
        let vertices = mesh.vertices.capacity();
        mesh.clear();
        assert!(mesh.is_empty());
        assert!(mesh.vertices.is_empty());
        assert_eq!(mesh.vertices.capacity(), vertices);
    }
}
