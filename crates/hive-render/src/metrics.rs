//! The names of the timings `hive-render` records into the caller's
//! `Metrics` (contract 5), so a budget or a test can name them.

use hive_diagnostics::Metric;

/// Getting the surface texture to draw into: where a `Fifo` present mode
/// waits for the display. Recorded by [`Renderer`](crate::Renderer) only; an
/// [`Offscreen`](crate::Offscreen) has no surface.
pub const RENDER_ACQUIRE: Metric = Metric::new("render.acquire");

/// The CPU time of the scene in a frame: uploading the camera, the cubes and
/// the chunks that changed, and encoding the scene pass (clear, depth, the
/// cubes and the chunks, as cubes or meshes). Recorded every frame, with or
/// without cubes.
pub const RENDER_SCENE: Metric = Metric::new("render.scene");

/// The CPU time of the debug UI in a frame: applying its texture changes,
/// uploading its meshes and encoding its pass. Recorded only for a frame that
/// is given a UI.
pub const RENDER_UI: Metric = Metric::new("render.ui");

/// Handing the frame to the GPU: the queue submit and, for a window, the
/// present call.
pub const RENDER_SUBMIT: Metric = Metric::new("render.submit");

/// A gauge: how many chunks of the scene had their geometry (cubes or mesh)
/// uploaded to the GPU in the frame (a new chunk, or one whose version
/// changed). Set every frame, 0 when nothing changed.
pub const RENDER_CHUNK_UPLOADS: Metric = Metric::new("render.chunk_uploads");

/// A gauge: the triangles the scene pass's fill draws in the frame: 12 for
/// each cube, loose or in a chunk, plus a third of the indices of each chunk
/// mesh. The chunk borders' lines are not counted. Set every frame, 0 for an
/// empty scene.
pub const RENDER_TRIANGLES: Metric = Metric::new("render.triangles");
