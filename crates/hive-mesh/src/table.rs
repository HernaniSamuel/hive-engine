//! What meshing needs to know about each block, in flat tables.

use std::collections::HashMap;

use hive_world::{BlockId, BlockRegistry, Face};

/// The layer number of a face that shows no texture: a block without textures,
/// or an id the table does not know. It is past every layer of a texture array,
/// so "below the number of layers" is the one test a shader needs.
pub const NO_TEXTURE: u32 = u32::MAX;

/// The color of a block the table does not know: magenta, so that a bug shows
/// in the picture and does not take the window down. A chunk only holds ids its
/// world's registry gave, so this is not reachable with a table built from that
/// registry.
const UNKNOWN_BLOCK_COLOR: [f32; 3] = [1.0, 0.0, 1.0];

/// The look number of every face of a block the table does not know: none of
/// the known looks has it, the table counting them from 0.
const UNKNOWN_LOOK: u32 = u32::MAX;

/// Whether each block is opaque, what color it is and which texture each of
/// its faces shows, indexed by [`BlockId::index`] (ADR 0014).
///
/// Built from a frozen registry by whoever meshes (the cache of `hive`, again
/// after a reload replaces the registry; a benchmark, outside its timing), so
/// the meshing loop reads flat slices and touches no `String`. An id the table
/// lacks reads as not opaque, magenta and untextured: like air, it hides
/// nothing.
#[derive(Clone, Debug)]
pub struct BlockTable {
    /// One `bool` a block, apart from the colors: the culling loop reads this
    /// for every neighbour, and a 1-byte slice stays in cache.
    opaque: Vec<bool>,
    colors: Vec<[f32; 3]>,
    /// Layer numbers in [`Face::ALL`] order.
    textures: Vec<[u32; 6]>,
    /// A number for each face, in [`Face::ALL`] order: two faces have the same
    /// one when they are drawn the same (ADR 0039).
    looks: Vec<[u32; 6]>,
}

impl BlockTable {
    /// The table of `registry`: one entry per id it gave, `hive:air` first.
    /// The color is the block's debug color; a face's layer is its
    /// `TextureId::index`, or [`NO_TEXTURE`] for a block without textures.
    pub fn new(registry: &BlockRegistry) -> Self {
        let mut opaque = Vec::with_capacity(registry.len());
        let mut colors = Vec::with_capacity(registry.len());
        let mut textures = Vec::with_capacity(registry.len());
        for id in registry.ids() {
            // `ids` only gives ids the registry holds.
            if let Some(properties) = registry.properties(id) {
                // The entries are found by `BlockId::index`: a skipped id would
                // shift every later one.
                debug_assert_eq!(id.index(), opaque.len(), "an id was skipped");
                opaque.push(properties.opaque);
                colors.push(properties.color);
                textures.push(properties.textures.map_or([NO_TEXTURE; 6], |block| {
                    // An index is below `MAX_TEXTURES`, far inside `u32`.
                    block
                        .by_face()
                        .map(|texture| u32::try_from(texture.index()).unwrap_or(NO_TEXTURE))
                }));
            }
        }
        // Numbered in the order first seen. Colors are compared by their
        // bits: what is drawn differently by a single bit does not merge.
        let mut numbers = HashMap::new();
        let looks = colors
            .iter()
            .zip(&textures)
            .map(|(color, layers): (&[f32; 3], &[u32; 6])| {
                layers.map(|texture| {
                    // At most six looks a block, far below `UNKNOWN_LOOK`.
                    let next = u32::try_from(numbers.len()).unwrap_or(UNKNOWN_LOOK);
                    *numbers
                        .entry((color.map(f32::to_bits), texture))
                        .or_insert(next)
                })
            })
            .collect();
        Self {
            opaque,
            colors,
            textures,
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
            && newer.colors.get(..len) == Some(&self.colors[..])
            && newer.textures.get(..len) == Some(&self.textures[..])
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

    /// The linear RGB color `id` is drawn with: magenta for an id the table
    /// does not hold.
    pub fn color(&self, id: BlockId) -> [f32; 3] {
        self.colors
            .get(id.index())
            .copied()
            .unwrap_or(UNKNOWN_BLOCK_COLOR)
    }

    /// The texture layer the `face` of `id` shows: [`NO_TEXTURE`] for a block
    /// without textures and for an id the table does not hold.
    pub fn texture(&self, id: BlockId, face: Face) -> u32 {
        self.textures
            .get(id.index())
            .map_or(NO_TEXTURE, |layers| layers[face.index() as usize])
    }

    /// What the `face` of `id` looks like, as a number: equal for two faces of
    /// the same color and texture, so that a mesher can merge them without
    /// comparing either. All ids the table does not hold share a number that no
    /// held one has.
    pub(crate) fn look(&self, id: BlockId, face: Face) -> u32 {
        self.looks
            .get(id.index())
            .map_or(UNKNOWN_LOOK, |looks| looks[face.index() as usize])
    }
}

#[cfg(test)]
mod tests {
    use hive_world::{BlockProperties, BlockTextures, RegistryBuilder};

    use super::*;

    /// The table of one block of this opacity, showing the first or the second
    /// of two textures, and of `more` blocks after it.
    fn table(opaque: bool, second_texture: bool, more: usize) -> BlockTable {
        let mut builder = RegistryBuilder::new();
        let [first, second] =
            ["t:x", "t:y"].map(|name| builder.register_texture(name).expect("a new name"));
        let texture = if second_texture { second } else { first };
        for i in 0..=more {
            let properties = BlockProperties {
                color: [0.5; 3],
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
            assert_eq!(empty.look(id, Face::PosX), UNKNOWN_LOOK);
        }
        assert_ne!(table.look(plain, Face::PosX), UNKNOWN_LOOK);
    }

    #[test]
    fn a_table_draws_alike_in_one_that_only_adds_blocks() {
        let old = table(true, false, 0);
        assert!(old.draws_alike_in(&old));
        assert!(old.draws_alike_in(&table(true, false, 2)));
        assert!(!old.draws_alike_in(&table(false, false, 0)), "opacity");
        assert!(!old.draws_alike_in(&table(true, true, 0)), "texture");
        // A table with fewer blocks lacks the look of some.
        assert!(!table(true, false, 2).draws_alike_in(&old));
    }
}
