//! What meshing needs to know about each block, in flat tables.

use hive_world::{BlockId, BlockRegistry};

use crate::face::Face;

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
/// Built once from the frozen registry by whoever meshes (the cache of `hive`,
/// a benchmark outside its timing), so the meshing loop reads three slices and
/// touches no `String`. An id the table lacks reads as not opaque, magenta and
/// untextured: like air, it hides nothing.
#[derive(Clone, Debug)]
pub struct BlockTable {
    /// One `bool` a block, apart from the colors: the culling loop reads this
    /// for every neighbour, and a 1-byte slice stays in cache.
    opaque: Vec<bool>,
    colors: Vec<[f32; 3]>,
    /// Layer numbers in [`Face::ALL`] order.
    textures: Vec<[u32; 6]>,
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
        Self {
            opaque,
            colors,
            textures,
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
}
