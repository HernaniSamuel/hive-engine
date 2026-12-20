//! The frame's passes, encoded against any color view.

/// Encodes one frame into `view`: the whole view cleared to `clear`, linear
/// RGB (the view is an sRGB one, so the hardware encodes it).
///
/// The one place that knows the pass list; a surface texture and the offscreen
/// texture are drawn by it alike. Passes that follow the clear go here.
pub(crate) fn encode_frame(
    device: &wgpu::Device,
    view: &wgpu::TextureView,
    clear: [f32; 3],
) -> wgpu::CommandBuffer {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("hive frame"),
    });
    {
        // The pass only clears; dropping it ends it.
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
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
    encoder.finish()
}
