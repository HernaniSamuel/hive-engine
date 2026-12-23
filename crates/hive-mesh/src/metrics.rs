//! The metrics of meshing (ADR 0008). `hive-mesh` declares the names; the
//! caller that meshes records them, because only it knows what one frame's
//! meshing is.

use hive_diagnostics::Metric;

/// A timing: what turns chunks into the renderer's geometry in a frame, the
/// work of every drawing mode included (cube instances too), so the modes
/// compare. For a streamed world, meshed by jobs, it is not work done in the
/// frame but the time the jobs of the meshes taken in it ran.
pub const MESH: Metric = Metric::new("mesh");

/// A gauge: how many chunks were built in the frame, 0 when nothing changed.
/// What makes a chunk due is the caller's rule (in `hive`, a new version of the
/// chunk or of a neighbour, or another drawing mode).
pub const MESH_CHUNKS: Metric = Metric::new("mesh.chunks");
