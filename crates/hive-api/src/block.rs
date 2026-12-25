//! The handles of blocks and textures, and the textures of a block's faces.

/// A block type, as a number assigned at run time.
///
/// Ids follow the order of declaration, so two runs of a changed game can give
/// a block different ids: an id is never written to disk or sent without the
/// name table that explains it (ADR 0004). One can be made from any number,
/// so the engine checks each one it is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(u16);

impl BlockId {
    /// `hive:air`, the empty block. Always id 0.
    pub const AIR: Self = Self(0);

    /// The handle of the block at position `index` of the registry, where 0 is
    /// [`AIR`](Self::AIR) and the game's blocks follow in declaration order.
    pub const fn new(index: u16) -> Self {
        Self(index)
    }

    /// The id as an index, for tables a game or a system keeps per block.
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// A texture, as a number assigned at run time.
///
/// Ids follow the order of declaration, from 0, and name a layer of the
/// texture array. As with [`BlockId`], one can be made from any number, so the
/// engine checks each one it is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TextureId(u16);

impl TextureId {
    /// The handle of the texture at position `index` of the declarations.
    pub const fn new(index: u16) -> Self {
        Self(index)
    }

    /// The id as an index, below 256 for a declared one.
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// The texture of each face of a block, named by the direction the face looks
/// towards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockTextures {
    /// The face towards +X.
    pub pos_x: TextureId,
    /// The face towards −X.
    pub neg_x: TextureId,
    /// The face towards +Y: the top.
    pub pos_y: TextureId,
    /// The face towards −Y: the bottom.
    pub neg_y: TextureId,
    /// The face towards +Z.
    pub pos_z: TextureId,
    /// The face towards −Z.
    pub neg_z: TextureId,
}

impl BlockTextures {
    /// The same texture on all six faces.
    pub const fn all(id: TextureId) -> Self {
        Self::column(id, id, id)
    }

    /// One texture on top (+Y), one on the four sides and one on the bottom
    /// (−Y), as grass or a log has.
    pub const fn column(top: TextureId, side: TextureId, bottom: TextureId) -> Self {
        Self {
            pos_x: side,
            neg_x: side,
            pos_y: top,
            neg_y: bottom,
            pos_z: side,
            neg_z: side,
        }
    }

    /// The six textures in the order +X, −X, +Y, −Y, +Z, −Z.
    pub const fn by_face(&self) -> [TextureId; 6] {
        [
            self.pos_x, self.neg_x, self.pos_y, self.neg_y, self.pos_z, self.neg_z,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_made_from_a_number_gives_it_back() {
        assert_eq!(BlockId::new(0), BlockId::AIR);
        assert_eq!(BlockId::new(u16::MAX).index(), 65_535);
        assert_eq!(TextureId::new(300).index(), 300);
    }

    #[test]
    fn a_column_puts_each_texture_on_its_faces() {
        let [top, side, bottom] = [1, 2, 3].map(TextureId::new);
        let textures = BlockTextures::column(top, side, bottom);
        assert_eq!(textures.by_face(), [side, side, top, bottom, side, side]);
        assert_eq!(BlockTextures::all(top).by_face(), [top; 6]);
    }
}
