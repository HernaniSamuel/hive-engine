//! The naive mesher: six faces for every block that is not air.

use hive_world::BlockId;

use crate::Mesher;
use crate::face::Face;
use crate::mesh::ChunkMesh;
use crate::view::ChunkView;

/// Six faces for every non-air block, neighbours ignored: exactly the geometry
/// of the instanced cubes `hive-render` draws since M3.
///
/// It is the reference the face-culling mesher is tested against, and the
/// slowest and biggest mesh: a full chunk gives 196 608 quads. Name `"naive"`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NaiveMesher;

impl Mesher for NaiveMesher {
    fn name(&self) -> &'static str {
        "naive"
    }

    fn mesh(&self, view: &ChunkView<'_>, out: &mut ChunkMesh) {
        out.clear();
        let table = view.table();
        for (pos, id) in view.chunk().blocks() {
            if id == BlockId::AIR {
                continue;
            }
            let cell = [pos.x(), pos.y(), pos.z()];
            let color = table.color(id);
            for face in Face::ALL {
                out.push_quad(cell, face, color, table.texture(id, face));
            }
        }
    }
}
