//! The frame's passes, encoded against any color target.

use hive_diagnostics::{Metrics, Stopwatch};

use crate::UiFrame;
use crate::device::Gpu;
use crate::metrics::RENDER_UI;
use crate::ui::UiPainter;

/// Where a frame is drawn: two views of one texture.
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
    /// The texture's size in pixels.
    pub(crate) size: (u32, u32),
}

/// Encodes one frame into `target`: the whole target cleared to `clear`,
/// linear RGB, then `ui` over it if there is any.
///
/// The one place that knows the pass list; a surface texture and the offscreen
/// texture are drawn by it alike. Passes that follow the clear go here.
///
/// The time spent preparing and encoding `ui` is added to `RENDER_UI` in
/// `metrics`; with no `ui` nothing is recorded.
pub(crate) fn encode_frame(
    gpu: &Gpu,
    painter: &mut UiPainter,
    target: &FrameTarget<'_>,
    clear: [f32; 3],
    ui: Option<&UiFrame<'_>>,
    metrics: &mut Metrics,
) -> wgpu::CommandBuffer {
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("hive frame"),
        });
    {
        // The pass only clears; dropping it ends it.
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: f64::from(clear[0]),
                        g: f64::from(clear[1]),
                        b: f64::from(clear[2]),
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..wgpu::RenderPassDescriptor::default()
        });
    }

    // With nothing to draw there is no pass, so a frame without a panel costs
    // what it did before the panel existed.
    if let Some(ui) = ui {
        let stopwatch = Stopwatch::start();
        draw_ui(&mut encoder, gpu, painter, target, ui);
        metrics.record(RENDER_UI, stopwatch.elapsed());
    }
    encoder.finish()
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
