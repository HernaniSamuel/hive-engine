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
/// each cube, loose or in a chunk drawn, plus two for each quad of each chunk
/// mesh drawn. Chunks left out by frustum culling and the chunk borders'
/// lines are not counted, nor is the sky's one triangle. Set every frame, 0 for
/// an empty scene.
pub const RENDER_TRIANGLES: Metric = Metric::new("render.triangles");

/// A gauge: the KiB, rounded up, of every chunk's buffers (the records of a
/// mesh, the instances of cubes) on the GPU, drawn or not, and of the index
/// buffer the chunk meshes share (there with no chunk): what was asked of the
/// device, not what the driver rounds it to. The buffers that are not a chunk's
/// (the loose cubes, the origins, the lines, the textures, the UI) are not in
/// it. Set every frame.
pub const RENDER_CHUNKS_KIB: Metric = Metric::new("render.chunks_kib");

/// A gauge: the chunks with something to draw that the frame drew. Set every
/// frame. A chunk with no cube and an empty mesh is in neither this nor
/// [`RENDER_CHUNKS_CULLED`], so the sum of the two does not depend on the
/// camera.
pub const RENDER_CHUNKS: Metric = Metric::new("render.chunks");

/// A gauge: the chunks with something to draw that the frame left out, being
/// outside the view
/// ([`RenderSettings::frustum_culling`](crate::RenderSettings)). Set every
/// frame, 0 with culling off.
pub const RENDER_CHUNKS_CULLED: Metric = Metric::new("render.chunks_culled");

/// The time the GPU took for the scene pass, from timestamp queries (ADR
/// 0041). Recorded some frames after the frame it measures, at most one
/// frame's in each, and never where the device has no timestamp queries.
/// Browsers may round it (Chrome to 100 µs).
pub const GPU_SCENE: Metric = Metric::new("gpu.scene");

/// The time the GPU took for the debug UI's pass, as [`GPU_SCENE`]. A frame
/// whose UI had nothing to draw has no such pass.
pub const GPU_UI: Metric = Metric::new("gpu.ui");
