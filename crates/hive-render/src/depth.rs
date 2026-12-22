//! The depth buffer of the scene pass, kept the size of the target.

/// 32-bit float depth, the format ADR 0010 asks for: with reverse-Z the
/// float's precision is densest at the far end, where a voxel world's horizon
/// is.
pub(crate) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The value the depth is cleared to: reverse-Z puts infinity at 0, and the
/// test is `Greater`, so the cleared buffer lets everything in front.
pub(crate) const DEPTH_CLEAR: f32 = 0.0;

/// A depth texture and its view, for one size.
pub(crate) struct DepthBuffer {
    // Held so the view's texture lives as long as the view is used.
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl DepthBuffer {
    /// A depth buffer of `size` pixels (both sides non-zero).
    pub(crate) fn new(device: &wgpu::Device, size: (u32, u32)) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hive depth"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self { texture, view }
    }

    /// The size in pixels.
    fn size(&self) -> (u32, u32) {
        (self.texture.width(), self.texture.height())
    }

    /// The view of a depth buffer of exactly `size`: the one in `slot` if it
    /// has that size, else a new one, which replaces it. A window resized
    /// every frame creates one a frame; a still window creates none.
    pub(crate) fn view_for<'a>(
        slot: &'a mut Option<Self>,
        device: &wgpu::Device,
        size: (u32, u32),
    ) -> &'a wgpu::TextureView {
        if slot.as_ref().is_some_and(|depth| depth.size() != size) {
            *slot = None;
        }
        &slot.get_or_insert_with(|| Self::new(device, size)).view
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::offscreen;

    #[test]
    fn the_depth_buffer_follows_the_size_asked_for() {
        let target = offscreen(4, 4);
        let device = &target.gpu.device;
        let mut slot = None;
        DepthBuffer::view_for(&mut slot, device, (16, 9));
        assert_eq!(slot.as_ref().map(DepthBuffer::size), Some((16, 9)));
        // wgpu compares textures by identity, so a clone of the handle tells
        // whether `view_for` kept the texture or made another of the same size.
        let texture = |slot: &Option<DepthBuffer>| slot.as_ref().map(|d| d.texture.clone());
        let first = texture(&slot);
        // The same size keeps the texture it has; another replaces it.
        DepthBuffer::view_for(&mut slot, device, (16, 9));
        assert_eq!(texture(&slot), first);
        DepthBuffer::view_for(&mut slot, device, (32, 18));
        assert_eq!(slot.as_ref().map(DepthBuffer::size), Some((32, 18)));
        assert_ne!(texture(&slot), first);
    }
}
