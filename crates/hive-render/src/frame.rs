//! The frame's passes, encoded against any color target.

use hive_diagnostics::{Metrics, Stopwatch};

use crate::UiFrame;
use crate::crosshair::CrosshairPainter;
use crate::cube::{CameraUniform, CubePainter};
use crate::culling::{ChunkCounts, Culler};
use crate::depth::DEPTH_CLEAR;
use crate::device::Gpu;
use crate::gpu_timer::{SCENE_PASS, UI_PASS};
use crate::lines::LinePainter;
use crate::mesh::MeshPainter;
use crate::metrics::{
    RENDER_CHUNK_UPLOADS, RENDER_CHUNKS, RENDER_CHUNKS_CULLED, RENDER_CHUNKS_KIB, RENDER_SCENE,
    RENDER_TRIANGLES, RENDER_UI,
};
use crate::scene::{Scene, pixel_size, view_projection};
use crate::sky::SkyPainter;
use crate::textures::BlockTextureGroup;
use crate::ui::UiPainter;

/// Where a frame is drawn: two views of one texture, and the depth buffer.
///
/// The 3D passes draw through `view`, an sRGB one, so linear colors are
/// encoded by the hardware; the egui pass draws through `ui_view`, normally
/// the plain (non-sRGB) form of the same texture, because egui's colors are
/// designed for blending in gamma space (ADR 0006).
pub(crate) struct FrameTarget<'a> {
    pub(crate) view: &'a wgpu::TextureView,
    pub(crate) ui_view: &'a wgpu::TextureView,
    /// The format `ui_view` was created with; the painter picks its pipeline
    /// from it.
    pub(crate) ui_format: wgpu::TextureFormat,
    /// The scene pass's depth buffer, the texture's size.
    pub(crate) depth_view: &'a wgpu::TextureView,
    /// The texture's size in pixels.
    pub(crate) size: (u32, u32),
}

/// The painters a frame is drawn with, borrowed from the target that owns them.
pub(crate) struct Painters<'a> {
    pub(crate) cubes: &'a mut CubePainter,
    pub(crate) meshes: &'a mut MeshPainter,
    pub(crate) sky: &'a mut SkyPainter,
    pub(crate) lines: &'a mut LinePainter,
    pub(crate) crosshair: &'a mut CrosshairPainter,
    /// The block textures the cube and mesh pipelines bind.
    pub(crate) textures: &'a BlockTextureGroup,
    /// Which chunks the frame draws.
    pub(crate) culler: &'a mut Culler,
    pub(crate) ui: &'a mut UiPainter,
}

/// Encodes one frame into `target`: the scene pass (the whole target cleared
/// to the scene's color, the depth buffer cleared, the cubes, the chunks (cubes,
/// then meshes), the sky where none of them is, if the scene has one, then, with
/// the wireframe at `XRay`, the grey edges of hidden
/// faces (cubes, then meshes), then the edges of the scene's boxes, the chunks'
/// borders, if they are on, and last the crosshair, if there is one), then `ui`
/// over it if there is any.
///
/// The one place that knows the pass list; a surface texture and the offscreen
/// texture are drawn by it alike. Passes that follow the scene go here.
///
/// The time spent preparing and encoding the scene is added to `RENDER_SCENE`
/// in `metrics`, and that of `ui` to `RENDER_UI`; with no `ui` nothing is
/// recorded for it. `RENDER_CHUNK_UPLOADS`, `RENDER_TRIANGLES`, `RENDER_CHUNKS`,
/// `RENDER_CHUNKS_CULLED` and `RENDER_CHUNKS_KIB` are set every frame, the
/// first to 0 when no chunk changed.
///
/// Where the device has timestamp queries, this records the times of an
/// earlier frame that have arrived (ADR 0041) and makes each pass write its
/// own. The caller submits the commands and then calls `GpuTimer::map`.
pub(crate) fn encode_frame(
    gpu: &mut Gpu,
    painters: &mut Painters<'_>,
    target: &FrameTarget<'_>,
    scene: &Scene<'_>,
    ui: Option<&UiFrame<'_>>,
    metrics: &mut Metrics,
) -> wgpu::CommandBuffer {
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("hive frame"),
        });

    if let Some(timer) = &mut gpu.timer {
        timer.collect(metrics);
        timer.begin();
    }

    let stopwatch = Stopwatch::start();
    let drawn = draw_scene(&mut encoder, gpu, painters, target, scene);
    metrics.record(RENDER_SCENE, stopwatch.elapsed());
    metrics.gauge(RENDER_CHUNK_UPLOADS, u64::from(drawn.uploads));
    metrics.gauge(RENDER_TRIANGLES, drawn.triangles);
    metrics.gauge(RENDER_CHUNKS, drawn.chunks.drawn);
    metrics.gauge(RENDER_CHUNKS_CULLED, drawn.chunks.culled);
    metrics.gauge(RENDER_CHUNKS_KIB, drawn.chunk_bytes.div_ceil(1024));

    // With nothing to draw there is no pass, so a frame without a panel costs
    // what it did before the panel existed.
    let mut passes = 1;
    if let Some(ui) = ui {
        let stopwatch = Stopwatch::start();
        if draw_ui(&mut encoder, gpu, painters.ui, target, ui) {
            passes = 2;
        }
        metrics.record(RENDER_UI, stopwatch.elapsed());
    }
    if let Some(timer) = &mut gpu.timer {
        timer.resolve(&mut encoder, passes);
    }
    encoder.finish()
}

/// What the scene pass did, for the frame's gauges.
struct Drawn {
    /// Chunks whose geometry (cubes or mesh) was uploaded for the pass.
    uploads: u32,
    /// Triangles its fill draws.
    triangles: u64,
    /// The chunks of both painters, drawn and left out.
    chunks: ChunkCounts,
    /// The bytes of both painters' chunk buffers.
    chunk_bytes: u64,
}

/// The scene pass: clears the color to the scene's color and the depth to
/// [`DEPTH_CLEAR`], then draws the cubes and the chunks, if any, the sky behind
/// them, if the scene has one, the x-ray
/// edges over them when the wireframe asks for them, the edges of the boxes,
/// over all of that the chunks' borders when they are on, and the crosshair.
fn draw_scene(
    encoder: &mut wgpu::CommandEncoder,
    gpu: &Gpu,
    painters: &mut Painters<'_>,
    target: &FrameTarget<'_>,
    scene: &Scene<'_>,
) -> Drawn {
    // The scene pass draws with every painter but the egui one.
    let Painters {
        cubes,
        meshes,
        sky,
        lines,
        crosshair,
        textures,
        culler,
        ..
    } = painters;
    let textures = textures.group();
    // One matrix for the shaders' uniform and for the culling, so that both
    // use the same bits.
    let aspect = target.size.0 as f32 / target.size.1 as f32;
    let matrix = view_projection(&scene.camera, aspect);
    let frustum = culler.frame(&matrix);
    let camera = CameraUniform::new(
        &matrix,
        pixel_size(scene.camera.fov_y, target.size.1),
        scene.light,
    );
    let cube_uploads = cubes.prepare(
        &gpu.device,
        &gpu.queue,
        &camera,
        scene.cubes,
        scene.chunks,
        frustum.as_ref(),
    );
    let mesh_uploads = meshes.prepare(&gpu.device, &gpu.queue, scene.chunks, frustum.as_ref());
    sky.prepare(&gpu.queue, scene, target.size);
    lines.prepare(&gpu.device, &gpu.queue, scene.chunks, scene.boxes);
    crosshair.prepare(&gpu.queue, scene.crosshair, target.size);
    let [r, g, b] = scene.clear;
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("scene"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target.view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: f64::from(r),
                    g: f64::from(g),
                    b: f64::from(b),
                    a: 1.0,
                }),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: target.depth_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(DEPTH_CLEAR),
                // Nothing reads the depth after this pass.
                store: wgpu::StoreOp::Discard,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: gpu
            .timer
            .as_ref()
            .and_then(|timer| timer.writes(SCENE_PASS)),
        ..wgpu::RenderPassDescriptor::default()
    });
    cubes.paint(&mut pass, textures);
    meshes.paint(&mut pass, cubes.camera_group(), textures);
    // After the fill, so that it costs only the pixels no block covers, and
    // before everything that stays over it.
    sky.paint(&mut pass);
    // The grey edges of hidden faces, over the fill and under the lines.
    cubes.paint_xray(&mut pass, textures);
    meshes.paint_xray(&mut pass, cubes.camera_group(), textures);
    lines.paint_boxes(&mut pass, cubes.camera_group());
    lines.paint_borders(&mut pass, cubes.camera_group());
    // Last, so that only the debug UI covers it.
    crosshair.paint(&mut pass);
    Drawn {
        uploads: cube_uploads.saturating_add(mesh_uploads),
        triangles: cubes.triangles() + meshes.triangles(),
        chunks: cubes.in_view() + meshes.in_view(),
        chunk_bytes: cubes.buffer_bytes() + meshes.buffer_bytes(),
    }
}

/// The egui pass over what the frame already holds: nothing when the painter
/// finds nothing to draw. Returns whether it encoded a pass.
fn draw_ui(
    encoder: &mut wgpu::CommandEncoder,
    gpu: &Gpu,
    painter: &mut UiPainter,
    target: &FrameTarget<'_>,
    ui: &UiFrame<'_>,
) -> bool {
    let drawn = painter.prepare(gpu, ui, [target.size.0, target.size.1], target.ui_format);
    if drawn {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ui"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target.ui_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            timestamp_writes: gpu.timer.as_ref().and_then(|timer| timer.writes(UI_PASS)),
            ..wgpu::RenderPassDescriptor::default()
        });
        painter.paint(&mut pass, target.ui_format);
    }
    drawn
}
