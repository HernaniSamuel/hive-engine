//! The blocks' texture array on the GPU: bind group 1 of the cube and mesh
//! pipelines.
//!
//! One per device, built by one constructor for both
//! [`Renderer`](crate::Renderer) and [`Offscreen`](crate::Offscreen), like the
//! painters that bind it. The group holds the array (`Rgba8UnormSrgb`, every
//! mip level made by `hive-assets`), its sampler and a uniform with the number
//! of layers the shaders may sample: a layer number below it shows the
//! texture, any other (`NO_TEXTURE` included) the face's color. So the setting
//! `textures`, "no array set" and "an empty array" are all a count of 0, and
//! there is one pipeline shape: with no textures the group holds one 1x1 layer
//! that is never shown.

use hive_assets::TextureArray;

/// Bytes of the uniform: the layer count and padding to the 16 bytes a uniform
/// binding is laid out in.
const UNIFORM_BYTES: u64 = 16;

/// The format of the array: the pictures are sRGB (ADR 0016), and sampling
/// through this format gives the shader linear values.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The texture array, its sampler and the layer count, bound as group 1.
pub(crate) struct BlockTextureGroup {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    group: wgpu::BindGroup,
    /// Layers of the array set last; 0 before any, and for an empty one.
    layers: u32,
    /// The setting `textures`.
    enabled: bool,
}

impl BlockTextureGroup {
    /// A group with no textures, with the setting `enabled`.
    pub(crate) fn new(device: &wgpu::Device, enabled: bool) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hive block textures"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(UNIFORM_BYTES),
                    },
                    count: None,
                },
            ],
        });
        // Crisp pixels up close, and no shimmer far away: nearest when
        // magnified, nearest within a mip level and linear between levels when
        // minified. Repeat, so that a face coordinate needs no `fract` and a
        // quad over several blocks repeats its picture.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("hive block textures"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        // wgpu zeroes a new buffer and texture: a count of 0 layers.
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hive block textures"),
            size: UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let placeholder = create_texture(device, 1, 1, 1);
        let group = create_group(device, &layout, &placeholder, &sampler, &uniform);
        Self {
            layout,
            sampler,
            uniform,
            group,
            layers: 0,
            enabled,
        }
    }

    /// The layout of the group, for the pipelines that bind it.
    pub(crate) fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    /// The group as the last [`set_array`](Self::set_array) left it.
    pub(crate) fn group(&self) -> &wgpu::BindGroup {
        &self.group
    }

    /// Uploads `array`, all its mip levels, as a new texture and group; the old
    /// ones are freed. The layer count is the array's, or 0 with the setting
    /// off.
    pub(crate) fn set_array(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        array: &TextureArray,
    ) {
        // A `TextureArray` has at most 256 layers.
        self.layers = u32::try_from(array.layers()).unwrap_or(u32::MAX);
        let texture = if self.layers == 0 {
            create_texture(device, 1, 1, 1)
        } else {
            let texture = create_texture(device, array.side(), self.layers, array.mip_levels());
            for layer in 0..self.layers {
                for mip in 0..array.mip_levels() {
                    let side = array.side() >> mip;
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &texture,
                            mip_level: mip,
                            origin: wgpu::Origin3d {
                                x: 0,
                                y: 0,
                                z: layer,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        array.level(layer as usize, mip),
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(4 * side),
                            rows_per_image: Some(side),
                        },
                        wgpu::Extent3d {
                            width: side,
                            height: side,
                            depth_or_array_layers: 1,
                        },
                    );
                }
            }
            texture
        };
        self.group = create_group(device, &self.layout, &texture, &self.sampler, &self.uniform);
        self.write_count(queue);
    }

    /// Turns the setting `textures` on or off, for the frames after this call.
    pub(crate) fn set_enabled(&mut self, queue: &wgpu::Queue, enabled: bool) {
        if enabled != self.enabled {
            self.enabled = enabled;
            self.write_count(queue);
        }
    }

    /// Writes the number of layers the shaders may sample.
    fn write_count(&self, queue: &wgpu::Queue) {
        let count = if self.enabled { self.layers } else { 0 };
        let mut bytes = [0_u32; 4];
        bytes[0] = count;
        queue.write_buffer(&self.uniform, 0, bytemuck::cast_slice(&bytes));
    }
}

/// A 2D array texture of `side` pixels a side, to be written and sampled.
fn create_texture(device: &wgpu::Device, side: u32, layers: u32, mips: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("hive block textures"),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: layers,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        // Said, not inferred: on the GL backend, which cannot view a texture
        // as another dimension than the one named here, wgpu would infer `D2`
        // from a single layer (the placeholder, or an array of one texture)
        // and refuse the `D2Array` view of `create_group`.
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    })
}

/// The group of `texture`, viewed as an array (also with one layer).
fn create_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    texture: &wgpu::Texture,
    sampler: &wgpu::Sampler,
    uniform: &wgpu::Buffer,
) -> wgpu::BindGroup {
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..wgpu::TextureViewDescriptor::default()
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("hive block textures"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: uniform.as_entire_binding(),
            },
        ],
    })
}
