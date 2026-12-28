//! What meshing needs to know about each block, in flat tables.

use hive_world::{BlockId, BlockRegistry, Face};

use crate::look::FaceLook;
use crate::take;

/// The layer number of a face that shows no texture: a block without textures,
/// or an id the table does not know. It is past every layer of a texture array,
/// so "below the number of layers" is the one test a shader needs.
pub const NO_TEXTURE: u32 = u32::MAX;

/// The color of a block the table does not know: magenta, so that a bug shows
/// in the picture and does not take the window down. A chunk only holds ids its
/// world's registry gave, so this is not reachable with a table built from that
/// registry.
const UNKNOWN_BLOCK_COLOR: [f32; 3] = [1.0, 0.0, 1.0];

/// Whether each block is opaque, what color it is and which texture each of
/// its faces shows, indexed by [`BlockId::index`] (ADR 0014).
///
/// Built from a frozen registry by whoever meshes (the cache of `hive`, again
/// after a reload replaces the registry; a benchmark, outside its timing), so
/// the meshing loop reads flat slices and touches no `String`. An id the table
/// lacks reads as not opaque, magenta and untextured: like air, it hides
/// nothing.
///
/// A color is held as a mesh can hold it, rounded to 256 sRGB steps a channel
/// ([`FaceLook`], ADR 0042).
#[derive(Clone, Debug)]
pub struct BlockTable {
    /// One `bool` a block, apart from the colors: the culling loop reads this
    /// for every neighbour, and a 1-byte slice stays in cache.
    opaque: Vec<bool>,
    /// The colors of [`looks`](Self::looks), decoded once, so that whoever
    /// draws cubes runs no `powf` a block.
    colors: Vec<[f32; 3]>,
    /// What each face is drawn as, in [`Face::ALL`] order.
    looks: Vec<[FaceLook; 6]>,
}

impl BlockTable {
    /// The table of `registry`: one entry per id it gave, `hive:air` first.
    /// The color is the block's debug color, clamped and rounded as
    /// [`FaceLook::new`] does; a face's layer is its `TextureId::index`, or
    /// [`NO_TEXTURE`] for a block without textures.
    pub fn new(registry: &BlockRegistry) -> Self {
        let mut opaque = Vec::with_capacity(registry.len());
        let mut colors = Vec::with_capacity(registry.len());
        let mut looks = Vec::with_capacity(registry.len());
        for id in registry.ids() {
            // `ids` only gives ids the registry holds.
            if let Some(properties) = registry.properties(id) {
                // The entries are found by `BlockId::index`: a skipped id would
                // shift every later one.
                debug_assert_eq!(id.index(), opaque.len(), "an id was skipped");
                opaque.push(properties.opaque);
                let layers = properties.textures.map_or([NO_TEXTURE; 6], |block| {
                    // An index is below `MAX_TEXTURES`, far inside `u32`.
                    block
                        .by_face()
                        .map(|texture| u32::try_from(texture.index()).unwrap_or(NO_TEXTURE))
                });
                let faces = layers.map(|layer| FaceLook::new(properties.color, layer));
                // The six faces have one color.
                colors.push(faces[0].color());
                looks.push(faces);
            }
        }
        Self {
            opaque,
            colors,
            looks,
        }
    }

    /// Whether every id this table holds is drawn by `newer` as by this one,
    /// so that meshes made with this table still show those blocks as they are:
    /// false after a reload changed the look of one (ADR 0036). Ids that only
    /// `newer` holds do not count.
    pub fn draws_alike_in(&self, newer: &Self) -> bool {
        let len = self.len();
        newer.opaque.get(..len) == Some(&self.opaque[..])
            && newer.looks.get(..len) == Some(&self.looks[..])
    }

    /// Appends the table to `out`: the number of blocks and, for each, whether
    /// it is opaque and the words of its six looks.
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        // A registry holds at most 65 536 blocks.
        out.extend_from_slice(&(self.len() as u32).to_le_bytes());
        for (&opaque, looks) in self.opaque.iter().zip(&self.looks) {
            out.push(u8::from(opaque));
            for word in looks.iter().flat_map(|look| look.words()) {
                out.extend_from_slice(&word.to_le_bytes());
            }
        }
    }

    /// The table that [`encode`](Self::encode) wrote at the start of `bytes`;
    /// `bytes` moves past it. The colors are decoded from the looks again, as
    /// [`new`](Self::new) does.
    pub(crate) fn decode(bytes: &mut &[u8]) -> Self {
        let len = u32::from_le_bytes(take(bytes)) as usize;
        let mut opaque = Vec::with_capacity(len);
        let mut colors = Vec::with_capacity(len);
        let mut looks = Vec::with_capacity(len);
        for _ in 0..len {
            opaque.push(take::<1>(bytes) != [0]);
            let faces: [FaceLook; 6] = std::array::from_fn(|_| {
                let words = std::array::from_fn(|_| u32::from_le_bytes(take(bytes)));
                FaceLook::from_words(words)
            });
            colors.push(faces[0].color());
            looks.push(faces);
        }
        Self {
            opaque,
            colors,
            looks,
        }
    }

    /// How many blocks the table holds, `hive:air` included.
    pub fn len(&self) -> usize {
        self.opaque.len()
    }

    /// Whether the table is empty: never, a table made by [`BlockTable::new`]
    /// holds at least `hive:air`.
    pub fn is_empty(&self) -> bool {
        self.opaque.is_empty()
    }

    /// Whether `id` hides the faces of its neighbours that touch it. False for
    /// air and for an id the table does not hold.
    pub fn is_opaque(&self, id: BlockId) -> bool {
        self.opaque.get(id.index()).copied().unwrap_or(false)
    }

    /// The linear RGB color `id` is drawn with, rounded as
    /// [`FaceLook::color`] is, so that cubes and meshes agree: magenta for an
    /// id the table does not hold.
    pub fn color(&self, id: BlockId) -> [f32; 3] {
        self.colors
            .get(id.index())
            .copied()
            .unwrap_or(UNKNOWN_BLOCK_COLOR)
    }

    /// The texture layer the `face` of `id` shows: [`NO_TEXTURE`] for a block
    /// without textures and for an id the table does not hold.
    pub fn texture(&self, id: BlockId, face: Face) -> u32 {
        self.look(id, face).texture()
    }

    /// How the `face` of `id` is drawn: equal for two faces of the same color
    /// and texture once rounded, so that a mesher can merge them by comparing
    /// it (ADR 0039). An id the table does not hold looks plain magenta, as any
    /// block of that color and no texture does.
    pub fn look(&self, id: BlockId, face: Face) -> FaceLook {
        self.looks
            .get(id.index())
            .map_or(FaceLook::UNKNOWN, |looks| looks[face.index() as usize])
    }
}

#[cfg(test)]
mod tests {
    use hive_world::{BlockProperties, BlockTextures, RegistryBuilder};

    use super::*;

    /// The table of one block of this red and opacity, showing the first or the
    /// second of two textures, and of `more` blocks after it.
    fn table(red: f32, opaque: bool, second_texture: bool, more: usize) -> BlockTable {
        let mut builder = RegistryBuilder::new();
        let [first, second] =
            ["t:x", "t:y"].map(|name| builder.register_texture(name).expect("a new name"));
        let texture = if second_texture { second } else { first };
        for i in 0..=more {
            let properties = BlockProperties {
                color: [red, 0.5, 0.5],
                opaque,
                textures: Some(BlockTextures::all(texture)),
            };
            builder
                .register(&format!("t:b{i}"), properties)
                .expect("a new name");
        }
        BlockTable::new(&builder.build())
    }

    #[test]
    fn faces_of_one_color_and_texture_have_one_look() {
        let mut builder = RegistryBuilder::new();
        let [first, second] =
            ["t:x", "t:y"].map(|name| builder.register_texture(name).expect("a new name"));
        let topped = BlockTextures {
            pos_y: second,
            ..BlockTextures::all(first)
        };
        let [plain, glass, cap, tinted] = [
            ("t:plain", [0.5; 3], true, BlockTextures::all(first)),
            ("t:glass", [0.5; 3], false, BlockTextures::all(first)),
            ("t:cap", [0.5; 3], true, topped),
            ("t:tinted", [0.25; 3], true, BlockTextures::all(first)),
        ]
        .map(|(name, color, opaque, textures)| {
            let properties = BlockProperties {
                color,
                opaque,
                textures: Some(textures),
            };
            builder.register(name, properties).expect("a new name")
        });
        let registry = builder.build();
        let table = BlockTable::new(&registry);
        for face in Face::ALL {
            // Opacity is not seen on a face.
            assert_eq!(table.look(plain, face), table.look(glass, face));
            assert_eq!(
                table.look(plain, face) == table.look(cap, face),
                face != Face::PosY,
                "{face:?}"
            );
            assert_ne!(table.look(plain, face), table.look(tinted, face));
        }
        // A table of an empty registry holds none of them.
        let empty = BlockTable::new(&RegistryBuilder::new().build());
        for id in [plain, tinted] {
            assert_eq!(empty.look(id, Face::PosX), FaceLook::UNKNOWN);
        }
        assert_ne!(table.look(plain, Face::PosX), FaceLook::UNKNOWN);
    }

    #[test]
    fn a_table_draws_alike_in_one_that_only_adds_blocks() {
        let old = table(0.5, true, false, 0);
        assert!(old.draws_alike_in(&old));
        assert!(old.draws_alike_in(&table(0.5, true, false, 2)));
        // A color that rounds to the same step is the same picture.
        assert!(old.draws_alike_in(&table(0.501, true, false, 0)));
        assert!(!old.draws_alike_in(&table(0.75, true, false, 0)), "color");
        assert!(!old.draws_alike_in(&table(0.5, false, false, 0)), "opacity");
        assert!(!old.draws_alike_in(&table(0.5, true, true, 0)), "texture");
        // A table with fewer blocks lacks the look of some.
        assert!(!table(0.5, true, false, 2).draws_alike_in(&old));
    }
}
