//! The mesh a mesher makes: [`MeshQuad`], one 8-byte record a face, and
//! [`ChunkMesh`], the list of them (ADR 0042).

use bytemuck::NoUninit;

use hive_world::Face;

use crate::face::CORNERS;
use crate::look::FaceLook;
use crate::take;

/// The bits of one coordinate, and of one size less 1: 0 to 31.
const FIVE_BITS: u32 = 0x1F;

/// Where the fields of the first word start (ADR 0042), each coordinate and
/// size 5 bits and the face 3. The layer's high bits, from 28 up, are
/// [`FaceLook`]'s.
const X_SHIFT: u32 = 0;
const Y_SHIFT: u32 = 5;
const Z_SHIFT: u32 = 10;
const FACE_SHIFT: u32 = 15;
/// The size less 1 along axis `i + 1` (mod 3) of a face of axis `i`.
const FIRST_SIZE_SHIFT: u32 = 18;
/// The size less 1 along axis `i + 2` (mod 3).
const SECOND_SIZE_SHIFT: u32 = 23;

/// One face of a chunk mesh: a rectangle of the faces of one or more blocks,
/// 8 bytes, with exactly the bits of the storage buffer `hive-render` uploads
/// (ADR 0042): there is no conversion between the two. The layout is shared by
/// this module, [`FaceLook`]'s (the bits of the color and the layer) and
/// `mesh.wgsl`: a change to it is a change to them.
///
/// It holds the lowest block of the rectangle, its size, the face and how it is
/// drawn ([`FaceLook`]). The corners follow from the first three
/// ([`corners`](Self::corners)), in the chunk's coordinates, so a mesh does not
/// depend on where its chunk is.
///
/// `NoUninit` and not `Pod`: the upload only needs the bytes, and a record made
/// of arbitrary bits could name a seventh face.
#[derive(Clone, Copy, Debug, PartialEq, Eq, NoUninit)]
#[repr(C)]
pub struct MeshQuad([u32; 2]);

impl MeshQuad {
    /// The `face` of the blocks of the rectangle that starts at `cell`
    /// (chunk-local coordinates) and is `size` blocks along x, y and z, 1
    /// along the face's own axis, drawn as `look`.
    ///
    /// A release build keeps the low 5 bits of each coordinate and of each size
    /// less 1 (wrapping, so a size of 0 is one of 32), and ignores the size
    /// along the face's axis: a wrong value moves or resizes the face and never
    /// reaches another field.
    ///
    /// # Panics
    ///
    /// In a debug build, panics unless each coordinate is under 32, each size 1
    /// to 32, the size along the face's axis 1, and the rectangle inside the
    /// chunk.
    pub fn new(cell: [u8; 3], size: [u8; 3], face: Face, look: FaceLook) -> Self {
        debug_assert_eq!(size[face.axis()], 1, "a rectangle is one block deep");
        debug_assert!(
            cell.iter()
                .zip(size)
                .all(|(&low, size)| low < 32 && (1..=32).contains(&size) && low + size <= 32),
            "a rectangle must lie in its chunk: {size:?} blocks at {cell:?}"
        );
        Self::pack(cell, size, face, look)
    }

    /// [`new`](Self::new) without its checks: what a release build does with
    /// any arguments.
    fn pack(cell: [u8; 3], size: [u8; 3], face: Face, look: FaceLook) -> Self {
        let [x, y, z] = cell.map(|coordinate| u32::from(coordinate) & FIVE_BITS);
        let axis = face.axis();
        let [first, second] = [(axis + 1) % 3, (axis + 2) % 3]
            .map(|a| u32::from(size[a].wrapping_sub(1)) & FIVE_BITS);
        let [high, low] = look.words();
        Self([
            (x << X_SHIFT)
                | (y << Y_SHIFT)
                | (z << Z_SHIFT)
                | (face.index() << FACE_SHIFT)
                | (first << FIRST_SIZE_SHIFT)
                | (second << SECOND_SIZE_SHIFT)
                | high,
            low,
        ])
    }

    /// The `bits` of the first word that start at `shift`, at most 8 bits wide.
    fn field(self, shift: u32, bits: u32) -> u8 {
        ((self.0[0] >> shift) & bits) as u8
    }

    /// The chunk-local coordinates of the lowest block of the rectangle.
    pub fn cell(self) -> [u8; 3] {
        [X_SHIFT, Y_SHIFT, Z_SHIFT].map(|shift| self.field(shift, FIVE_BITS))
    }

    /// The blocks the rectangle spans along x, y and z: 1 along the face's
    /// axis.
    pub fn size(self) -> [u8; 3] {
        let axis = self.face().axis();
        let mut size = [1; 3];
        size[(axis + 1) % 3] = self.field(FIRST_SIZE_SHIFT, FIVE_BITS) + 1;
        size[(axis + 2) % 3] = self.field(SECOND_SIZE_SHIFT, FIVE_BITS) + 1;
        size
    }

    /// The face of the blocks the rectangle covers.
    pub fn face(self) -> Face {
        // A record is only made by `pack`, from a face: 0 to 5.
        Face::ALL[usize::from(self.field(FACE_SHIFT, 0x7))]
    }

    /// How the face is drawn.
    pub fn look(self) -> FaceLook {
        FaceLook::from_words(self.0)
    }

    /// The four corners of the rectangle, in blocks from the chunk's origin,
    /// each coordinate 0 to 32 (a face on the chunk's far side lies at 32), in
    /// the order `(−,−) (+,−) (+,+) (−,+)` along the face's `across` and `up`
    /// axes (see [`Face`]): counter-clockwise seen from outside. `mesh.wgsl`
    /// computes the same from the record.
    pub fn corners(self) -> [[u8; 3]; 4] {
        let (cell, size) = (self.cell(), self.size());
        // No overflow: a cell is at most 31 and a size at most 32.
        CORNERS[self.face().index() as usize]
            .map(|corner| [0, 1, 2].map(|axis| cell[axis] + corner[axis] * size[axis]))
    }
}

/// The geometry of one chunk: its faces.
///
/// The renderer draws record `i` as the four vertices `4 i` to `4 i + 3`, the
/// [`corners`](MeshQuad::corners) in their order, as the triangles `0 1 2  0 2
/// 3`, from one index buffer it shares between all chunks. So the diagonal of
/// every quad runs from its first corner to its third, as it does on
/// `cube.wgsl`'s instanced cubes. A mesh holds rectangles of whole blocks only:
/// other shapes (block models) need a format of their own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChunkMesh {
    /// One record a face.
    pub quads: Vec<MeshQuad>,
}

impl ChunkMesh {
    /// An empty mesh with no memory allocated.
    pub fn new() -> Self {
        Self::default()
    }

    /// Empties the mesh and keeps its allocations, so a mesh reused for the
    /// next chunk does not allocate again.
    pub fn clear(&mut self) {
        self.quads.clear();
    }

    /// Appends the mesh to `out` as bytes, to send from another copy of the
    /// program (ADR 0043): the number of records and the two words of each.
    pub fn encode(&self, out: &mut Vec<u8>) {
        // A chunk has 32 768 blocks of 6 faces.
        out.extend_from_slice(&(self.quads.len() as u32).to_le_bytes());
        let start = out.len();
        out.resize(start + size_of::<MeshQuad>() * self.quads.len(), 0);
        let records = out[start..].chunks_exact_mut(size_of::<MeshQuad>());
        for (bytes, quad) in records.zip(&self.quads) {
            let [first, second] = quad.0.map(u32::to_le_bytes);
            bytes[..4].copy_from_slice(&first);
            bytes[4..].copy_from_slice(&second);
        }
    }

    /// The mesh that [`encode`](Self::encode) wrote at the start of `bytes`;
    /// `bytes` moves past it.
    ///
    /// # Panics
    ///
    /// May panic on bytes that `encode` did not write. Records made of other
    /// bytes may also panic later, where their face is read.
    pub fn decode(bytes: &mut &[u8]) -> Self {
        let len = u32::from_le_bytes(take(bytes)) as usize;
        let (records, rest) = bytes.split_at(len * size_of::<MeshQuad>());
        *bytes = rest;
        let quads = records
            .chunks_exact(size_of::<MeshQuad>())
            .map(|mut record| {
                MeshQuad(std::array::from_fn(|_| {
                    u32::from_le_bytes(take(&mut record))
                }))
            })
            .collect();
        Self { quads }
    }

    /// Whether the mesh draws nothing.
    pub fn is_empty(&self) -> bool {
        self.quads.is_empty()
    }

    /// How many triangles the quads are drawn as: two each.
    pub fn triangle_count(&self) -> usize {
        self.quad_count() * 2
    }

    /// How many quads the mesh holds.
    pub fn quad_count(&self) -> usize {
        self.quads.len()
    }

    /// Adds the `face` of the block at `cell`, drawn as `look`. It is
    /// [`push_rect`](Self::push_rect) of one block.
    ///
    /// # Panics
    ///
    /// In a debug build, panics if `cell` is outside the chunk (see
    /// [`MeshQuad::new`]).
    pub fn push_quad(&mut self, cell: [u8; 3], face: Face, look: FaceLook) {
        self.push_rect(cell, [1; 3], face, look);
    }

    /// Adds one quad over the `face` of several blocks: a rectangle from the
    /// block at `cell`, `size` blocks along x, y and z.
    ///
    /// # Panics
    ///
    /// In a debug build, panics as [`MeshQuad::new`] does.
    pub fn push_rect(&mut self, cell: [u8; 3], size: [u8; 3], face: Face, look: FaceLook) {
        self.quads.push(MeshQuad::new(cell, size, face, look));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::NO_TEXTURE;

    #[test]
    fn a_quad_is_8_bytes() {
        assert_eq!(size_of::<MeshQuad>(), 8);
        assert_eq!(align_of::<MeshQuad>(), 4);
    }

    #[test]
    fn every_field_survives_at_the_ends_of_its_range() {
        let looks = [
            FaceLook::new([0.0; 3], 0),
            FaceLook::new([1.0; 3], 4094),
            FaceLook::new([0.0, 1.0, 0.5], NO_TEXTURE),
        ];
        for face in Face::ALL {
            let axis = face.axis();
            // Each size at its ends on its own, so that two swapped fields
            // show: the largest rectangle from the low corner, the smallest at
            // the far one, and each of the two mixed.
            let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
            let mut cases = vec![([0; 3], [1; 3]), ([31; 3], [1; 3])];
            for (first, second) in [(32, 32), (32, 1), (1, 32)] {
                let mut size = [1; 3];
                (size[a], size[b]) = (first, second);
                let mut cell = [31; 3];
                cell[a] = 32 - first;
                cell[b] = 32 - second;
                cases.push((cell, size));
            }
            for (cell, size) in cases {
                for look in looks {
                    let quad = MeshQuad::new(cell, size, face, look);
                    assert_eq!(
                        (quad.cell(), quad.size(), quad.face(), quad.look()),
                        (cell, size, face, look)
                    );
                }
            }
        }
    }

    #[test]
    fn the_bits_are_those_of_the_adr() {
        // +Z (face 4) of axis 2: the first size is along x, the second along y.
        // Cell (3, 5, 7), 9 by 17 blocks, layer 0xABC, red and blue full.
        let look = FaceLook::new([1.0, 0.0, 1.0], 0xABC);
        let quad = MeshQuad::new([3, 5, 7], [9, 17, 1], Face::PosZ, look);
        let first = 3 | (5 << 5) | (7 << 10) | (4 << 15) | (8 << 18) | (16 << 23) | (0xA << 28);
        assert_eq!(quad.0, [first, 0xBCFF_00FF]);
        assert_eq!(bytemuck::bytes_of(&quad)[4..], [0xFF, 0x00, 0xFF, 0xBC]);
    }

    #[test]
    fn a_wrong_value_stays_in_its_field() {
        // What a release build keeps, with the checks of `new` compiled out.
        let look = FaceLook::new([0.5; 3], 7);
        // 33 is 1 in 5 bits, a size of 0 is one of 32 and 34 is one of 2; the
        // size along the face's axis is not stored.
        let quad = MeshQuad::pack([33, 64, 255], [5, 0, 34], Face::NegX, look);
        assert_eq!(quad.cell(), [1, 0, 31]);
        assert_eq!(quad.size(), [1, 32, 2]);
        assert_eq!(quad.face(), Face::NegX);
        assert_eq!(quad.look(), look);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_rectangle_outside_its_chunk_is_refused_in_a_debug_build() {
        let look = FaceLook::new([0.5; 3], 0);
        for (cell, size) in [
            ([32, 0, 0], [1, 1, 1]),
            ([0, 0, 0], [1, 0, 1]),
            ([0, 0, 0], [1, 33, 1]),
            ([0, 31, 0], [1, 2, 1]),
            ([0, 0, 0], [2, 1, 1]),
        ] {
            let made = std::panic::catch_unwind(|| MeshQuad::new(cell, size, Face::PosX, look));
            assert!(made.is_err(), "{size:?} at {cell:?}");
        }
    }

    #[test]
    fn the_corners_of_a_face_of_one_block() {
        // +X face of the block at (1, 2, 3): x = 2, y and z span the cell.
        let mut mesh = ChunkMesh::new();
        mesh.push_quad([1, 2, 3], Face::PosX, FaceLook::new([0.5; 3], 7));
        assert_eq!(
            mesh.quads[0].corners(),
            [[2, 2, 3], [2, 3, 3], [2, 3, 4], [2, 2, 4]]
        );
    }

    #[test]
    fn a_mesh_survives_its_bytes() {
        let mut mesh = ChunkMesh::new();
        mesh.push_rect(
            [3, 5, 7],
            [9, 17, 1],
            Face::PosZ,
            FaceLook::new([1.0, 0.0, 1.0], 0xABC),
        );
        mesh.push_quad([31; 3], Face::NegX, FaceLook::new([0.5; 3], NO_TEXTURE));
        for mesh in [mesh, ChunkMesh::new()] {
            let mut bytes = vec![0xAA];
            mesh.encode(&mut bytes);
            bytes.push(0xBB);
            let mut rest = &bytes[1..];
            assert_eq!(ChunkMesh::decode(&mut rest), mesh);
            assert_eq!(rest, [0xBB]);
        }
    }

    #[test]
    fn clear_keeps_the_allocations() {
        let mut mesh = ChunkMesh::new();
        assert!(mesh.is_empty());
        let look = FaceLook::new([1.0; 3], NO_TEXTURE);
        mesh.push_quad([0; 3], Face::PosY, look);
        mesh.push_quad([0; 3], Face::NegZ, look);
        assert_eq!((mesh.quad_count(), mesh.triangle_count()), (2, 4));
        let capacity = mesh.quads.capacity();
        mesh.clear();
        assert!(mesh.is_empty());
        assert_eq!(mesh.quads.capacity(), capacity);
    }
}
