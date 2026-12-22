//! The metrics of meshing (ADR 0008). `hive-mesh` declares the names; the
//! caller that meshes records them, because only it knows what one frame's
//! meshing is.

use hive_diagnostics::Metric;

/// A timing: what turns chunks into the renderer's geometry in a frame, the
/// work of every drawing mode included (cube instances too), so the modes
/// compare.
pub const MESH: Metric = Metric::new("mesh");

/// A gauge: how many chunks were built in the frame. 1 in the frame after the
/// first tick and after each change of drawing mode, 0 when nothing changed.
pub const MESH_CHUNKS: Metric = Metric::new("mesh.chunks");
