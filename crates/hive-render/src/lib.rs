//! `hive-render`, the layer that owns the GPU: the wgpu device, the surface and
//! the frame.
//!
//! This crate implements the "Presentation" layer of `docs/ARCHITECTURE.md`
//! and, from phase 3, its contract 3 (the render graph). Until the graph exists
//! its pass list is two passes: the scene (clear the target, then draw lit
//! cubes and chunk meshes with a depth buffer, the sky behind them when the
//! scene has one, then the x-ray edges when asked,
//! then the outlines of boxes, the chunks' borders and the crosshair), then the
//! debug UI over it (ADR 0006). It reports
//! its timings as metrics (contract 5) and takes its quality settings as a
//! struct (contract 4).
//!
//! # What it does
//!
//! - [`Renderer::new`]: creates the wgpu instance, the surface of a window,
//!   the adapter and the device, and configures the surface
//!   (`wgpu::Limits::default()`, no optional feature but timestamp queries
//!   where the adapter has them, the present mode of
//!   [`RenderSettings::default`]: `Fifo`).
//! - [`Renderer::resize`] and [`Renderer::render`]: one frame is one
//!   `render(scene, ui, metrics)`; it recovers from an outdated or lost
//!   surface by itself and reports whether anything was shown ([`Presented`]).
//! - [`Renderer::set_block_textures`] takes a `hive-assets` `TextureArray`
//!   (also on [`Offscreen`]): the pictures the faces of blocks show. A record
//!   of a mesh and a face of a [`CubeInstance`] name a layer of it; a layer in
//!   use is sampled (nearest when magnified, linear between mip levels when
//!   minified, repeating), any other number,
//!   [`NO_TEXTURE`](hive_mesh::NO_TEXTURE) included, shows the face's color.
//!   With no array, an empty one or the setting `textures` off, every face
//!   shows its color. Where each point of a face falls in its picture is the
//!   orientation table of `docs/ARCHITECTURE.md`, computed in `cube.wgsl` and
//!   `mesh.wgsl`.
//! - Seams (ADR 0040): every face, of a mesh or of a cube, is drawn 1/32 of a
//!   pixel wider than it is, so that merged rectangles that meet in a
//!   T-junction leave next to no holes between them near the origin (rare ones
//!   remain, and they return far out, about 100 km). The camera uniform carries the
//!   size of a pixel at distance 1 for this; the geometry keeps its positions,
//!   and textures and wireframe lines stay where they were.
//! - [`RenderSettings`] and [`Renderer::apply_settings`]: `vsync` picks the
//!   present mode and reconfigures the surface when it changes;
//!   `chunk_borders` draws the twelve edges of each scene chunk's box (1 px
//!   lines, one color, over everything, `lines.wgsl`; on by default in a debug
//!   build); `wireframe` draws the edges of every visible triangle in black
//!   over its face (`Wireframe::On`; cubes and meshes alike, computed in the
//!   fragment shader from the quad coordinate each vertex carries, so a face
//!   keeps the depth it has with the wireframe off), and with
//!   `Wireframe::XRay` also the edges of the faces hidden behind others, in
//!   grey (a second draw of the same geometry after the fill, which tests
//!   against the fill's depth for what is farther); `textures` shows the block
//!   textures (on by default); `frustum_culling` (on by default) leaves out of
//!   the draw the chunks wholly outside the camera's view, without changing
//!   the picture, and `Frozen` keeps the view of that moment, to look at what
//!   it leaves out. `RenderSettings` implements
//!   [`Settings`](hive_diagnostics::Settings) under the name `render`.
//!   [`Offscreen::apply_settings`] takes the same struct (`vsync` means
//!   nothing there).
//! - The scene: a [`Scene`] is a clear color, a [`SceneCamera`], a
//!   [`SceneLight`], an optional [`SceneSky`], a slice of
//!   [`CubeInstance`]s uploaded every frame, a slice of [`SceneChunk`]s, a
//!   slice of [`SceneBox`]es and an optional crosshair color, in world space (right-handed, +Y up, a camera with the
//!   identity rotation looks along −Z; ADR 0010). [`view_projection`] is the
//!   camera's matrix: reverse-Z with an infinite far plane, into a
//!   `Depth32Float` buffer the size of the target, which the renderer keeps.
//!   Cubes are instanced and lit by ambient light and the scene's one
//!   directional light ([`SceneLight`]; `cube.wgsl`); front faces
//!   are counter-clockwise and back faces are culled, so a camera inside a
//!   cube sees none of it. A [`SceneChunk`] carries a [`ChunkGeometry`]:
//!   cubes, or a [`ChunkMesh`](hive_mesh::ChunkMesh) from `hive-mesh` drawn by
//!   its own pipeline with the same light (`mesh.wgsl`; chunk-local positions,
//!   one instance of chunk origins per chunk drawn, and one index buffer for
//!   all mesh chunks). The renderer keeps a chunk's buffer per `origin`,
//!   uploads again only when its `version` changes, and frees it when the
//!   origin leaves the scene or changes kind of geometry. The camera is
//!   uploaded for every scene, with cubes or without.
//! - Frustum culling (`culling.rs`): each chunk's box, `size` blocks from its
//!   origin, is tested against the five planes of the very matrix the shaders
//!   get (left, right, bottom, top, near; there is no far plane), with a slack
//!   for rounding, so that a box holding anything the GPU would show is never
//!   left out. Cube chunks and mesh chunks alike; a chunk left out keeps its
//!   buffers and is uploaded when it changes.
//! - Boxes and the crosshair: the twelve edges of each [`SceneBox`] are 1 px
//!   lines in its color, hidden where something is in front of them
//!   (`lines.wgsl`). The crosshair ([`Scene::crosshair`]) is a plus in the
//!   middle of the target with a 1 px dark edge, its size from the target's
//!   height in whole pixels (`crosshair.wgsl`), over everything in the scene
//!   and under the debug UI.
//! - The sky ([`Scene::sky`], `sky.rs`, `sky.wgsl`): one triangle over the
//!   whole target at depth 0, drawn after the fill of the cubes and the meshes
//!   where the depth is still the cleared one, so that it costs only the pixels
//!   no block covers, and everything drawn after it stays over it. It is a
//!   gradient from the horizon's color (also everywhere below) to the zenith's,
//!   and one body: a sun (a disc and a glow) or a black hole (a dark disc and a
//!   bright ring), or a mix of the two, which can bend the sky around it as a
//!   point mass does. A flat layer of clouds ([`SceneClouds`]) passes in front
//!   of a sun and behind a hole's disc and ring. [`SceneSky::amount`] mixes it
//!   all over the clear color.
//! - Timings: `render` adds [`RENDER_ACQUIRE`], [`RENDER_SCENE`],
//!   [`RENDER_UI`] and [`RENDER_SUBMIT`] to the `Metrics` it is given, in the
//!   frame the caller has open, and sets the gauges [`RENDER_CHUNK_UPLOADS`],
//!   [`RENDER_TRIANGLES`], [`RENDER_CHUNKS`], [`RENDER_CHUNKS_CULLED`] and
//!   [`RENDER_CHUNKS_KIB`];
//!   the caller closes the frame, and times the whole call itself.
//! - GPU times (ADR 0041): where the adapter has `TIMESTAMP_QUERY`, each pass
//!   is timed by the GPU and recorded as [`GPU_SCENE`] and [`GPU_UI`]. A result
//!   is recorded by a later `render` than the frame it measures, one frame's a
//!   call, and up to 8 frames can be on their way (more are not measured). In a
//!   window nothing waits for them; [`Offscreen`] first waits for the render
//!   before, so that the second render has the first's times. Without the
//!   feature the metrics are absent and the picture is the same.
//! - The egui painter: [`UiFrame`] is what egui produced for a frame (meshes,
//!   texture changes, scale), and `render` draws it over the scene. egui is
//!   re-exported as [`egui`], so the caller uses the version this crate was
//!   built against. Textures and buffers live in the renderer; every `render`
//!   call applies the texture changes of its `UiFrame` even when the frame is
//!   skipped, because egui sends each one once. A `UiFrame` that says it is
//!   [`unchanged`](UiFrame::unchanged) is drawn from what was uploaded before.
//! - [`Offscreen`]: the same frame drawn into a texture on a device with no
//!   window, and [`Offscreen::read_rgba8`], which copies it back to the CPU
//!   (native only). It is what screenshots and the GPU tests use; both
//!   targets encode the frame through one private function, so they cannot
//!   draw differently.
//! - Shader reload: [`Renderer::reload_shader`] and
//!   [`Offscreen::reload_shader`] replace the `cube`, `mesh`, `lines`, `sky`,
//!   `crosshair` or `ui` shader with a new source while running (hot reload). The new source is
//!   built inside a validation error scope and swapped in only if it made no
//!   error, so a bad edit returns a [`ShaderError`] and the old shader keeps
//!   drawing. [`SHADER_FILES`] lists the shaders' names and, in a debug build,
//!   their source paths for a caller that watches them; the crate does not watch files itself.
//! - Pure helpers, tested without a GPU: [`surface_formats`], [`clamp_size`],
//!   [`surface_action`] and [`view_projection`].
//!
//! # What it deliberately does not do
//!
//! - It knows no window library and no `cfg(target_arch = "wasm32")`: it takes
//!   anything that gives raw window and display handles (winit's `Window`
//!   does, on desktop and on the web), and the sizes in physical pixels. Both
//!   differences between native and web belong to `hive-platform`.
//! - It depends on no optional feature of the device to draw: timestamp
//!   queries only observe.
//! - It does not recover from a lost device: [`RenderError::DeviceLost`] is
//!   fatal. Recreating the device and its resources waits for the render graph
//!   (phase 3), when passes own GPU resources.
//! - `Offscreen` never skips a frame, has no present mode (so it ignores
//!   `vsync`) and records no `render.acquire`; reading it back blocks the
//!   thread, so it is not meant for the web's page thread.
//! - It draws no line but the chunk borders and the edges of boxes, and none
//!   wider than 1 px (wgpu has no line width). The wireframe's edges are the fill's own shading (and, in x-ray, the
//!   second pass's), about 1 to 2 px wide, and rely on every drawn face being a
//!   quad (a [`ChunkMesh`](hive_mesh::ChunkMesh)'s or a cube's): geometry that
//!   is not quads, such as block models, needs another way to find its edges.
//! - It draws no shadows, specular light, more than one light, scattering in
//!   the air, fog, stars or anti-aliasing. It culls no loose cube, box or line, and no chunk hidden
//!   behind others (occlusion culling): only chunks outside the view are left
//!   out. Its textures are the
//!   block faces' color only: no transparency, normal or roughness maps,
//!   anisotropic filtering or animation, and it decodes no picture and makes no
//!   mip level (`hive-assets` does). It does not read chunks or the block
//!   registry: a chunk is a list of cubes or a mesh the caller keeps up to
//!   date, and it draws the geometry `hive-mesh` makes without knowing which
//!   blocks it came from (ADR 0014).
//! - It has no frame pacing and no clock: `hive` decides when a frame happens.
//! - It does not run egui: `hive` owns the `egui::Context`, its input and its
//!   widgets, and hands the output over. Paint callbacks (custom GPU drawing
//!   inside a widget) and `Primitive::Clear` are not drawn (ADR 0006).
//!
//! # Invariants
//!
//! - It depends on three HIVE crates: `hive-diagnostics` (layer 0), for the
//!   metrics and the settings pattern, `hive-assets` (layer 1), for the
//!   [`TextureArray`](hive_assets::TextureArray) it uploads, and `hive-mesh`
//!   (layer 2), for the record format of a chunk mesh, which `mesh.wgsl` is
//!   written against (ADRs 0014, 0042). `hive-world` is a dev-dependency only,
//!   to build meshes in tests.
//! - A mesh is uploaded as `hive-mesh` made it: one record a face, in a
//!   storage buffer, drawn as 4 vertices with the renderer's shared index
//!   buffer. The vertex stage needs storage buffers (WebGPU guarantees them).
//! - The 3D frame is always drawn through an sRGB view of the surface format,
//!   so a linear color looks the same on every platform: desktop surfaces offer
//!   sRGB formats, web canvases only an sRGB *view* of a plain format.
//! - The egui pass draws through the plain (non-sRGB) view of the same
//!   texture, with egui's gamma colors unchanged, because egui is designed for
//!   blending in gamma space. The surface lists both forms in its
//!   `view_formats`. If the surface refuses that (found out once, when the
//!   renderer is created), the pass draws through the sRGB view with the
//!   linear shader and logs it.
//! - The scene pass is drawn through the sRGB view and its shader outputs
//!   linear color; its depth is cleared to 0 (infinity) and tested with
//!   `Greater`.
//! - A surface with a zero width or height is never drawn. It is configured
//!   (at 1x1) only once, when the renderer is created with no size, to find
//!   out which view the egui pass can use.

mod crosshair;
mod cube;
mod culling;
mod depth;
mod device;
mod frame;
mod gpu_timer;
mod lines;
mod mesh;
mod metrics;
mod offscreen;
mod renderer;
mod scene;
#[cfg(test)]
mod seam_tests;
mod settings;
#[cfg(test)]
mod shader_validation;
mod shaders;
mod sky;
#[cfg(test)]
mod sky_tests;
mod surface;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod texture_tests;
mod textures;
mod ui;

pub use egui;
pub use metrics::{
    GPU_SCENE, GPU_UI, RENDER_ACQUIRE, RENDER_CHUNK_UPLOADS, RENDER_CHUNKS, RENDER_CHUNKS_CULLED,
    RENDER_CHUNKS_KIB, RENDER_SCENE, RENDER_SUBMIT, RENDER_TRIANGLES, RENDER_UI,
};
pub use offscreen::Offscreen;
pub use renderer::{Presented, RenderError, Renderer};
pub use scene::{
    ChunkGeometry, CubeInstance, FOV_Y_FALLBACK, FOV_Y_RANGE, Scene, SceneBody, SceneBox,
    SceneCamera, SceneChunk, SceneClouds, SceneLight, SceneSky, view_projection,
};
pub use settings::{FrustumCulling, RenderSettings, Wireframe};
pub use shaders::{SHADER_FILES, ShaderError, ShaderFile};
pub use surface::{SurfaceAction, SurfaceStatus, clamp_size, surface_action, surface_formats};
pub use ui::UiFrame;
