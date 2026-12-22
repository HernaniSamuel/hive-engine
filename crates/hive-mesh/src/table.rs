//! What meshing needs to know about each block, in flat tables.

use hive_world::{BlockId, BlockRegistry};

/// The color of a block the table does not know: magenta, so that a bug shows
/// in the picture and does not take the window down. A chunk only holds ids its
/// world's registry gave, so this is not reachable with a table built from that
/// registry.
const UNKNOWN_BLOCK_COLOR: [f32; 4] = [1.0, 0.0, 1.0, 1.0];

/// Whether each block is opaque and what color it is, indexed by
/// [`BlockId::index`] (ADR 0014).
///
/// Built once from the frozen registry by whoever meshes (the cache of `hive`,
/// a benchmark outside its timing), so the meshing loop reads two slices and
/// touches no `String`. An id the table lacks reads as not opaque and
/// magenta: like air, it hides nothing.
#[derive(Clone, Debug)]
pub struct BlockTable {
    /// One `bool` a block, apart from the colors: the culling loop reads this
    /// for every neighbour, and a 1-byte slice stays in cache.
    opaque: Vec<bool>,
    colors: Vec<[f32; 4]>,
}

impl BlockTable {
    /// The table of `registry`: one entry per id it gave, `hive:air` first.
    /// The color is the block's debug color with alpha 1.
    pub fn new(registry: &BlockRegistry) -> Self {
        let mut opaque = Vec::with_capacity(registry.len());
        let mut colors = Vec::with_capacity(registry.len());
        for id in registry.ids() {
            // `ids` only gives ids the registry holds.
            if let Some(properties) = registry.properties(id) {
                let [r, g, b] = properties.color;
                opaque.push(properties.opaque);
                colors.push([r, g, b, 1.0]);
            }
        }
        Self { opaque, colors }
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

    /// The linear RGBA color `id` is drawn with: magenta for an id the table
    /// does not hold.
    pub fn color(&self, id: BlockId) -> [f32; 4] {
        self.colors
            .get(id.index())
            .copied()
            .unwrap_or(UNKNOWN_BLOCK_COLOR)
    }
}
