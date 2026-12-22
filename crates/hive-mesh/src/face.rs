//! The six faces of a block, and where a face's quad has its corners.
//!
//! The frame here is the one `cube.wgsl` draws instanced cubes in, so a mesh
//! and the cubes it replaces show the same triangles (M4b's wireframe relies
//! on it).

/// One of the six faces of a block, named by the direction its normal points.
///
/// The order, `+X, −X, +Y, −Y, +Z, −Z`, is the order of `cube.wgsl`'s faces and
/// the number [`Face::index`] gives, which [`MeshVertex::face`] carries to the
/// shader.
///
/// [`MeshVertex::face`]: crate::MeshVertex::face
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    /// The face towards +X.
    PosX,
    /// The face towards −X.
    NegX,
    /// The face towards +Y (up).
    PosY,
    /// The face towards −Y.
    NegY,
    /// The face towards +Z.
    PosZ,
    /// The face towards −Z.
    NegZ,
}

impl Face {
    /// Every face, in [`Face::index`] order.
    pub const ALL: [Self; 6] = [
        Self::PosX,
        Self::NegX,
        Self::PosY,
        Self::NegY,
        Self::PosZ,
        Self::NegZ,
    ];

    /// The face's place in [`Face::ALL`]: 0 for `+X` to 5 for `−Z`. It is what
    /// [`MeshVertex::face`](crate::MeshVertex::face) holds.
    pub const fn index(self) -> u32 {
        self as u32
    }

    /// The unit vector the face points along, as a step to the block across it.
    pub const fn normal(self) -> [i32; 3] {
        let along = self.axis();
        let mut normal = [0; 3];
        normal[along] = if self.is_positive() { 1 } else { -1 };
        normal
    }

    /// The axis the normal lies on: 0 for x, 1 for y, 2 for z.
    pub(crate) const fn axis(self) -> usize {
        self as usize / 2
    }

    /// Whether the normal points towards the positive end of its axis.
    pub(crate) const fn is_positive(self) -> bool {
        self as usize & 1 == 0
    }
}

/// The four corners of each face's quad inside a unit cell, as 0 or 1 steps
/// from the cell's lowest corner, in the order `(−,−) (+,−) (+,+) (−,+)` along
/// the face's `across` and `up` axes.
///
/// For the positive face of axis `i` the next two axes, cyclically, are
/// `across` and `up`, so that `across × up` is the normal and the corners run
/// counter-clockwise seen from outside; the negative face swaps them to keep
/// that. This is `cube.wgsl`'s rule, copied: `tests/meshers.rs` derives the
/// corners again from the rule and compares.
pub(crate) const CORNERS: [[[u8; 3]; 4]; 6] = {
    let mut table = [[[0; 3]; 4]; 6];
    let mut face = 0;
    while face < 6 {
        let along = face / 2;
        let positive = face & 1 == 0;
        let (across, up) = if positive {
            ((along + 1) % 3, (along + 2) % 3)
        } else {
            ((along + 2) % 3, (along + 1) % 3)
        };
        // The offsets of the (across, up) steps of the four corners.
        let steps = [[0, 0], [1, 0], [1, 1], [0, 1]];
        let mut corner = 0;
        while corner < 4 {
            let mut point = [0; 3];
            point[along] = positive as u8;
            point[across] = steps[corner][0];
            point[up] = steps[corner][1];
            table[face][corner] = point;
            corner += 1;
        }
        face += 1;
    }
    table
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_is_the_place_in_all() {
        for (i, face) in Face::ALL.into_iter().enumerate() {
            assert_eq!(face.index() as usize, i);
        }
    }

    #[test]
    fn normals_are_the_cube_shader_order() {
        let normals: Vec<_> = Face::ALL.into_iter().map(Face::normal).collect();
        assert_eq!(
            normals,
            [
                [1, 0, 0],
                [-1, 0, 0],
                [0, 1, 0],
                [0, -1, 0],
                [0, 0, 1],
                [0, 0, -1]
            ]
        );
    }

    #[test]
    fn corners_wind_counter_clockwise_seen_from_outside() {
        for face in Face::ALL {
            let c = CORNERS[face.index() as usize].map(|p| p.map(i32::from));
            let sub = |a: [i32; 3], b: [i32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
            let (e1, e2) = (sub(c[1], c[0]), sub(c[2], c[0]));
            let cross = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            assert_eq!(cross, face.normal(), "{face:?}");
        }
    }
}
