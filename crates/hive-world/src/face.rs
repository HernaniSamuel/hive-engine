//! The six faces of a block, or of a chunk: the directions a mesher draws and
//! the borders a [`Chunk`](crate::Chunk) versions.

/// One of the six faces of a block, named by the direction its normal points.
///
/// The order, `+X, −X, +Y, −Y, +Z, −Z`, is the order of the faces in
/// `hive-render`'s `cube.wgsl` and the number [`Face::index`] gives, which a
/// mesh vertex of `hive-mesh` carries to the shader.
///
/// A chunk's *border* on a face is its layer of blocks touching that face of
/// its cube ([`Chunk::border_version`](crate::Chunk::border_version)).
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

// `#[inline]` on the methods: a mesher calls them for every face of every
// block, from another crate.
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

    /// The face's place in [`Face::ALL`]: 0 for `+X` to 5 for `−Z`.
    #[inline]
    pub const fn index(self) -> u32 {
        self as u32
    }

    /// The unit vector the face points along, as a step to the block across it.
    #[inline]
    pub const fn normal(self) -> [i32; 3] {
        let along = self.axis();
        let mut normal = [0; 3];
        normal[along] = if self.is_positive() { 1 } else { -1 };
        normal
    }

    /// The axis the normal lies on: 0 for x, 1 for y, 2 for z.
    #[inline]
    pub const fn axis(self) -> usize {
        self as usize / 2
    }

    /// Whether the normal points towards the positive end of its axis.
    #[inline]
    pub const fn is_positive(self) -> bool {
        self as usize & 1 == 0
    }

    /// The face that points the other way: the one of a neighbour that touches
    /// this one.
    #[must_use]
    #[inline]
    pub const fn opposite(self) -> Self {
        // The two faces of an axis are next to each other in `ALL`.
        Self::ALL[self as usize ^ 1]
    }
}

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
    fn the_opposite_face_points_the_other_way() {
        for face in Face::ALL {
            assert_eq!(face.opposite().normal(), face.normal().map(|c| -c));
        }
    }
}
