//! The frame's passes, encoded against any color target.

use hive_diagnostics::{Metrics, Stopwatch};

use crate::UiFrame;
use crate::cube::CubePainter;
use crate::depth::DEPTH_CLEAR;
use crate::device::Gpu;
use crate::lines::LinePainter;
use crate::metrics::{RENDER_CHUNK_UPLOADS, RENDER_SCENE, RENDER_UI};
use crate::scene::Scene;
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
    pub(crate) lines: &'a mut LinePainter,
    pub(crate) ui: &'a mut UiPainter,
}

/// Encodes one frame into `target`: the scene pass (the whole target cleared
/// to the scene's color, the depth buffer cleared, the cubes, the chunks and
/// then the chunks' borders, if they are on, drawn), then `ui` over it if
/// there is any.
///
/// The one place that knows the pass list; a surface texture and the offscreen
/// texture are drawn by it alike. Passes that follow the scene go here.
///
/// The time spent preparing and encoding the scene is added to `RENDER_SCENE`
/// in `metrics`, and that of `ui` to `RENDER_UI`; with no `ui` nothing is
/// recorded for it. `RENDER_CHUNK_UPLOADS` is set every frame, to 0 when no
/// chunk changed.
pub(crate) fn encode_frame(
    gpu: &Gpu,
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

    let stopwatch = Stopwatch::start();
    let uploads = draw_scene(
        &mut encoder,
        gpu,
        painters.cubes,
        painters.lines,
        target,
        scene,
    );
    metrics.record(RENDER_SCENE, stopwatch.elapsed());
    metrics.gauge(RENDER_CHUNK_UPLOADS, u64::from(uploads));

    // With nothing to draw there is no pass, so a frame without a panel costs
    // what it did before the panel existed.
    if let Some(ui) = ui {
        let stopwatch = Stopwatch::start();
        draw_ui(&mut encoder, gpu, painters.ui, target, ui);
        metrics.record(RENDER_UI, stopwatch.elapsed());
    }
    encoder.finish()
}

/// The scene pass: clears the color to the scene's color and the depth to
/// [`DEPTH_CLEAR`], then draws the cubes and the chunks, if any, and over them
/// the chunks' borders when they are on. Returns the number of chunks whose
/// cubes were uploaded for it.
fn draw_scene(
    encoder: &mut wgpu::CommandEncoder,
    gpu: &Gpu,
    cubes: &mut CubePainter,
    lines: &mut LinePainter,
    target: &FrameTarget<'_>,
    scene: &Scene<'_>,
) -> u32 {
    let uploads = cubes.prepare(
        &gpu.device,
        &gpu.queue,
        &scene.camera,
        scene.cubes,
        scene.chunks,
        target.size,
    );
    lines.prepare(&gpu.device, &gpu.queue, scene.chunks);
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
        ..wgpu::RenderPassDescriptor::default()
    });
    cubes.paint(&mut pass);
    lines.paint(&mut pass, cubes.camera_group());
    uploads
}

/// The egui pass over what the frame already holds: nothing when the painter
/// finds nothing to draw.
fn draw_ui(
    encoder: &mut wgpu::CommandEncoder,
    gpu: &Gpu,
    painter: &mut UiPainter,
    target: &FrameTarget<'_>,
    ui: &UiFrame<'_>,
) {
    if painter.prepare(gpu, ui, [target.size.0, target.size.1], target.ui_format) {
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
            ..wgpu::RenderPassDescriptor::default()
        });
        painter.paint(&mut pass, target.ui_format);
    }
}
