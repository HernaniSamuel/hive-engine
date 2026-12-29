//! The egui painter (ADR 0006): egui's triangles and textures, drawn over the
//! frame by one pipeline.
//!
//! egui tessellates on the CPU into meshes (vertices and indices with a clip
//! rectangle each) and sends texture changes as a delta. [`UiPainter`] keeps
//! the textures, uploads the meshes of a frame into two buffers and draws them
//! with a scissor rectangle per mesh. It is our own instead of `egui-wgpu`
//! because that crate needs the wgpu version egui was released against, not ours.
//!
//! The shader (`ui.wgsl`) and the blending are adapted from `egui-wgpu` 0.38.1
//! (MIT OR Apache-2.0, credited in the shader). What differs: no dithering, no
//! software texture filtering, no paint callbacks, one pass for every mesh.

use std::collections::HashMap;
use std::ops::Range;

use egui::epaint::ImageDelta;
use egui::epaint::{Primitive, Vertex};
use egui::{ClippedPrimitive, ImageData, TextureId, TextureOptions, TexturesDelta};

use crate::device::Gpu;
use crate::shaders::{UI_SOURCE, create_module};

/// What egui produced for one frame, for [`Renderer::render`](crate::Renderer::render)
/// and [`Offscreen::render`](crate::Offscreen::render) to draw over the
/// 3D frame.
///
/// Built from an `egui::FullOutput`: `primitives` is `Context::tessellate` of
/// its shapes, `textures` and `pixels_per_point` are its fields of the same
/// name.
///
/// Each `FullOutput` must be rendered exactly once: egui sends every texture
/// change once, and the renderer applies it whether or not the frame is drawn
/// (a skipped or occluded frame still takes the textures). `textures` is only
/// borrowed, so the caller clears it afterwards (egui asserts in debug builds
/// that no delta is dropped unapplied).
#[derive(Clone, Copy)]
pub struct UiFrame<'a> {
    /// The meshes to draw, in order, each with its clip rectangle in points.
    /// Meshes only: paint callbacks and `Primitive::Clear` are skipped with a
    /// one-time warning.
    pub primitives: &'a [ClippedPrimitive],
    /// The texture changes of this frame.
    pub textures: &'a TexturesDelta,
    /// Physical pixels per egui point. Zero, negative or not finite draws
    /// nothing.
    pub pixels_per_point: f32,
    /// `primitives` and `pixels_per_point` are those of the `UiFrame` this
    /// target was given last, so the painter may draw what it uploaded of them
    /// then instead of uploading them again. `true` with other primitives draws
    /// the old ones; `false` is always right.
    pub unchanged: bool,
}

/// Smallest vertex or index buffer, in bytes. 16 KiB holds 800 vertices, more
/// than a small panel needs; a larger frame grows it once (and then stays).
const MIN_BUFFER_BYTES: u64 = 16 * 1024;

/// Bytes of the uniform: the target size in points, padded to 16 (see
/// `ui.wgsl`).
const UNIFORM_BYTES: u64 = 16;

/// One mesh ready to draw: where its data sits in the frame's buffers.
struct Draw {
    /// Scissor rectangle in pixels: x, y, width, height. Never empty.
    scissor: [u32; 4],
    texture: TextureId,
    vertices: Range<u64>,
    indices: Range<u64>,
    index_count: u32,
}

/// A buffer that grows as needed and keeps its size when what it holds gets
/// smaller, unless its owner asks it to [`fit`](Self::fit). Shared with the
/// scene's painters.
pub(crate) struct GrowBuffer {
    pub(crate) buffer: wgpu::Buffer,
    capacity: u64,
    usage: wgpu::BufferUsages,
    label: &'static str,
}

impl GrowBuffer {
    pub(crate) fn new(
        device: &wgpu::Device,
        label: &'static str,
        usage: wgpu::BufferUsages,
        capacity: u64,
    ) -> Self {
        Self {
            buffer: create_buffer(device, label, usage, capacity),
            capacity,
            usage: usage | wgpu::BufferUsages::COPY_DST,
            label,
        }
    }

    /// Replaces the buffer by a larger one if `needed` bytes do not fit.
    pub(crate) fn reserve(&mut self, device: &wgpu::Device, needed: u64) {
        // Whether it was replaced does not matter to whoever only grows a
        // buffer: none of them keeps a bind group of it.
        self.resize(device, grown_capacity(self.capacity, needed));
    }

    /// [`reserve`](Self::reserve), and replaces the buffer by one of `needed`
    /// bytes if they are less than half of it, so that the memory comes back.
    /// What it held is lost whenever the buffer is replaced, and whether it was
    /// is returned: a bind group of the old buffer has to be made again.
    #[must_use]
    pub(crate) fn fit(&mut self, device: &wgpu::Device, needed: u64) -> bool {
        self.resize(device, fitted_capacity(self.capacity, needed))
    }

    /// The bytes the buffer was made with.
    pub(crate) fn capacity(&self) -> u64 {
        self.capacity
    }

    /// Makes the buffer anew if `capacity` is not its own, and says if it did.
    fn resize(&mut self, device: &wgpu::Device, capacity: u64) -> bool {
        let replaced = capacity != self.capacity;
        if replaced {
            self.buffer = create_buffer(device, self.label, self.usage, capacity);
            self.capacity = capacity;
        }
        replaced
    }
}

fn create_buffer(
    device: &wgpu::Device,
    label: &'static str,
    usage: wgpu::BufferUsages,
    size: u64,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The capacity a buffer of `current` bytes needs to hold `needed`: unchanged
/// if it already does, else the next power of two (so a growing panel
/// reallocates a few times, not every frame).
fn grown_capacity(current: u64, needed: u64) -> u64 {
    if needed <= current {
        current
    } else {
        needed.next_power_of_two()
    }
}

/// The capacity [`GrowBuffer::fit`] leaves a buffer of `current` bytes that
/// is to hold `needed`: exactly `needed` when they are less than half of it,
/// and as [`grown_capacity`] otherwise. A buffer just grown is less than twice
/// what it was grown for, so a mesh that stays does not shrink it.
fn fitted_capacity(current: u64, needed: u64) -> u64 {
    if needed.saturating_mul(2) < current {
        needed
    } else {
        grown_capacity(current, needed)
    }
}

/// A texture egui allocated, with what the pipeline binds to draw it.
struct UiTexture {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    options: TextureOptions,
}

/// Warnings that would repeat every frame, said once.
#[derive(Default)]
struct Warned {
    unsupported: bool,
    missing_texture: bool,
}

/// The state of the egui painter: textures, buffers and pipelines, for one
/// device. Owned by [`Renderer`](crate::Renderer) and
/// [`Offscreen`](crate::Offscreen).
pub(crate) struct UiPainter {
    shader: wgpu::ShaderModule,
    pipeline_layout: wgpu::PipelineLayout,
    texture_layout: wgpu::BindGroupLayout,
    uniform: wgpu::Buffer,
    uniform_group: wgpu::BindGroup,
    /// One pipeline per format drawn to: a desktop surface may be BGRA, the
    /// offscreen texture is RGBA, and the blend state is baked in.
    pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    samplers: HashMap<TextureOptions, wgpu::Sampler>,
    textures: HashMap<TextureId, UiTexture>,
    vertices: GrowBuffer,
    indices: GrowBuffer,
    /// The frame's vertex and index bytes, gathered here so each buffer is
    /// written once; kept between frames to reuse the allocation.
    vertex_bytes: Vec<u8>,
    index_bytes: Vec<u8>,
    /// The frame's meshes, set by `prepare` and read by `paint`.
    draws: Vec<Draw>,
    /// The target size and scale (its bits) that the buffers and `draws` were
    /// made for, from the last frame given; `None` if they are of an earlier
    /// one.
    uploaded: Option<([u32; 2], u32)>,
    warned: Warned,
}

impl UiPainter {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = create_module(device, "hive ui", UI_SOURCE);

        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hive ui uniform"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(UNIFORM_BYTES),
                },
                count: None,
            }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hive ui texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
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
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hive ui"),
            bind_group_layouts: &[Some(&uniform_layout), Some(&texture_layout)],
            immediate_size: 0,
        });

        let uniform = create_buffer(
            device,
            "hive ui uniform",
            wgpu::BufferUsages::UNIFORM,
            UNIFORM_BYTES,
        );
        let uniform_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hive ui uniform"),
            layout: &uniform_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });

        Self {
            shader,
            pipeline_layout,
            texture_layout,
            uniform,
            uniform_group,
            pipelines: HashMap::new(),
            samplers: HashMap::new(),
            textures: HashMap::new(),
            vertices: GrowBuffer::new(
                device,
                "hive ui vertices",
                wgpu::BufferUsages::VERTEX,
                MIN_BUFFER_BYTES,
            ),
            indices: GrowBuffer::new(
                device,
                "hive ui indices",
                wgpu::BufferUsages::INDEX,
                MIN_BUFFER_BYTES,
            ),
            vertex_bytes: Vec::new(),
            index_bytes: Vec::new(),
            draws: Vec::new(),
            uploaded: None,
            warned: Warned::default(),
        }
    }

    /// A shader module for `source` and a pipeline with it for a view of
    /// `format`, in the shape the painter draws with. Errors in `source` go to
    /// the device's error scope, not to the caller: build it inside one
    /// (`shaders::checked`).
    pub(crate) fn build(
        &self,
        device: &wgpu::Device,
        source: &str,
        format: wgpu::TextureFormat,
    ) -> (wgpu::ShaderModule, wgpu::RenderPipeline) {
        let module = create_module(device, "hive ui", source);
        let pipeline = create_pipeline(device, &module, &self.pipeline_layout, format);
        (module, pipeline)
    }

    /// Draws with the shader `built` made by [`build`](Self::build) from now
    /// on. The pipelines of every format are dropped, since each was made from
    /// the old module; `built`'s own is kept for `format`, the one in use, and
    /// the others are made again by `prepare` when a frame needs them.
    pub(crate) fn replace(
        &mut self,
        format: wgpu::TextureFormat,
        built: (wgpu::ShaderModule, wgpu::RenderPipeline),
    ) {
        let (shader, pipeline) = built;
        self.shader = shader;
        self.pipelines.clear();
        self.pipelines.insert(format, pipeline);
    }

    /// Creates and updates the textures egui asks for. Before drawing, and on
    /// every `render` call, drawn or skipped: egui sends each change once, so
    /// dropping it with a skipped frame would lose the font atlas for good.
    ///
    /// Being on every call, it is also where a frame that is not
    /// [`unchanged`](UiFrame::unchanged) is noted: a skipped one is never
    /// prepared, and the next must not draw what came before it.
    pub(crate) fn apply_sets(&mut self, gpu: &Gpu, ui: &UiFrame<'_>) {
        if !ui.unchanged {
            self.uploaded = None;
        }
        for (&id, deltas) in &ui.textures.set {
            for delta in deltas {
                self.set_texture(gpu, id, delta);
            }
        }
    }

    /// Drops the textures egui is done with. After the frame is submitted
    /// (wgpu keeps a dropped texture alive until the GPU has finished with it),
    /// and on every `render` call.
    pub(crate) fn apply_frees(&mut self, textures: &TexturesDelta) {
        for id in &textures.free {
            self.textures.remove(id);
        }
    }

    fn set_texture(&mut self, gpu: &Gpu, id: TextureId, delta: &ImageDelta) {
        let ImageData::Color(image) = &delta.image;
        let [width, height] = image.resolution();
        if width == 0 || height == 0 {
            return;
        }
        let size = wgpu::Extent3d {
            width: width as u32,
            height: height as u32,
            depth_or_array_layers: 1,
        };

        let origin = if let Some([x, y]) = delta.pos {
            // A patch of a texture we hold. Anything else is a bug of the
            // caller (a delta lost), and wgpu would panic on the copy.
            let Some(mut existing) = self.textures.remove(&id) else {
                log::warn!("egui patched texture {id:?}, which was never set; ignored");
                return;
            };
            let in_bounds = x + width <= existing.texture.width() as usize
                && y + height <= existing.texture.height() as usize;
            // The bind group holds the sampler, so a patch that changes
            // the sampling options rebuilds it.
            if in_bounds && existing.options != delta.options {
                existing.bind_group =
                    self.bind_group(&gpu.device, &existing.texture, delta.options);
                existing.options = delta.options;
            }
            self.textures.insert(id, existing);
            if !in_bounds {
                log::warn!("egui patch of texture {id:?} is out of bounds; ignored");
                return;
            }
            wgpu::Origin3d {
                x: x as u32,
                y: y as u32,
                z: 0,
            }
        } else {
            let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("hive ui texture"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                // egui's colors are gamma encoded and the shader expects
                // them as they are, so the texture is not sRGB.
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let bind_group = self.bind_group(&gpu.device, &texture, delta.options);
            self.textures.insert(
                id,
                UiTexture {
                    texture,
                    bind_group,
                    options: delta.options,
                },
            );
            wgpu::Origin3d::ZERO
        };

        let Some(ui_texture) = self.textures.get(&id) else {
            return;
        };
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &ui_texture.texture,
                mip_level: 0,
                origin,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(image.pixels()),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * size.width),
                rows_per_image: Some(size.height),
            },
            size,
        );
    }

    /// The bind group (texture and sampler) the shader reads `texture` with.
    fn bind_group(
        &mut self,
        device: &wgpu::Device,
        texture: &wgpu::Texture,
        options: TextureOptions,
    ) -> wgpu::BindGroup {
        let sampler = self
            .samplers
            .entry(options)
            .or_insert_with(|| create_sampler(device, options));
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hive ui texture"),
            layout: &self.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(
                        &texture.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    /// Makes the frame ready to [`paint`](Self::paint) and returns whether
    /// there is anything to draw; when there is not, no pass is needed. The
    /// meshes are uploaded ([`upload`](Self::upload)) unless the frame is
    /// [`unchanged`](UiFrame::unchanged) and what is uploaded was made for the
    /// same target size and scale.
    ///
    /// `target` is the size in pixels of the texture drawn to, `format` the
    /// format of the view that will be drawn through.
    pub(crate) fn prepare(
        &mut self,
        gpu: &Gpu,
        ui: &UiFrame<'_>,
        target: [u32; 2],
        format: wgpu::TextureFormat,
    ) -> bool {
        let made_for = (target, ui.pixels_per_point.to_bits());
        if !(ui.unchanged && self.uploaded == Some(made_for)) {
            self.upload(gpu, ui, target);
            self.uploaded = Some(made_for);
        }
        if self.draws.is_empty() {
            return false;
        }
        let (shader, layout) = (&self.shader, &self.pipeline_layout);
        self.pipelines
            .entry(format)
            .or_insert_with(|| create_pipeline(&gpu.device, shader, layout, format));
        true
    }

    /// Gathers the frame's meshes and uploads them: the vertices and indices
    /// of every mesh that can draw something, each buffer written once, and
    /// the target size in points.
    fn upload(&mut self, gpu: &Gpu, ui: &UiFrame<'_>, target: [u32; 2]) {
        self.draws.clear();
        self.vertex_bytes.clear();
        self.index_bytes.clear();
        if !(ui.pixels_per_point.is_finite() && ui.pixels_per_point > 0.0) {
            return;
        }

        for clipped in ui.primitives {
            let Primitive::Mesh(mesh) = &clipped.primitive else {
                // Callbacks need egui-wgpu's renderer (ADR 0006); a `Clear`
                // wants a second pipeline, and the debug panel never uses it.
                if !self.warned.unsupported {
                    self.warned.unsupported = true;
                    log::warn!("egui paint callbacks and clears are not drawn by hive-render");
                }
                continue;
            };
            if mesh.indices.is_empty() {
                continue;
            }
            let Some(scissor) = scissor_rect(clipped.clip_rect, ui.pixels_per_point, target) else {
                continue;
            };
            if !self.textures.contains_key(&mesh.texture_id) {
                if !self.warned.missing_texture {
                    self.warned.missing_texture = true;
                    log::warn!(
                        "egui mesh uses texture {:?}, which is not set",
                        mesh.texture_id
                    );
                }
                continue;
            }

            let vertices_start = self.vertex_bytes.len() as u64;
            let indices_start = self.index_bytes.len() as u64;
            self.vertex_bytes
                .extend_from_slice(bytemuck::cast_slice(&mesh.vertices));
            self.index_bytes
                .extend_from_slice(bytemuck::cast_slice(&mesh.indices));
            self.draws.push(Draw {
                scissor,
                texture: mesh.texture_id,
                vertices: vertices_start..self.vertex_bytes.len() as u64,
                indices: indices_start..self.index_bytes.len() as u64,
                index_count: mesh.indices.len() as u32,
            });
        }
        if self.draws.is_empty() {
            return;
        }

        self.vertices
            .reserve(&gpu.device, self.vertex_bytes.len() as u64);
        self.indices
            .reserve(&gpu.device, self.index_bytes.len() as u64);
        gpu.queue
            .write_buffer(&self.vertices.buffer, 0, &self.vertex_bytes);
        gpu.queue
            .write_buffer(&self.indices.buffer, 0, &self.index_bytes);
        let screen_in_points = [
            target[0] as f32 / ui.pixels_per_point,
            target[1] as f32 / ui.pixels_per_point,
            0.0,
            0.0,
        ];
        gpu.queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&screen_in_points));
    }

    /// Draws what [`prepare`](Self::prepare) gathered into `pass`, which must
    /// target a view of the `format` given to it.
    pub(crate) fn paint(&self, pass: &mut wgpu::RenderPass<'_>, format: wgpu::TextureFormat) {
        let Some(pipeline) = self.pipelines.get(&format) else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.uniform_group, &[]);
        for draw in &self.draws {
            let Some(texture) = self.textures.get(&draw.texture) else {
                continue;
            };
            let [x, y, width, height] = draw.scissor;
            pass.set_scissor_rect(x, y, width, height);
            pass.set_bind_group(1, &texture.bind_group, &[]);
            pass.set_vertex_buffer(0, self.vertices.buffer.slice(draw.vertices.clone()));
            pass.set_index_buffer(
                self.indices.buffer.slice(draw.indices.clone()),
                wgpu::IndexFormat::Uint32,
            );
            pass.draw_indexed(0..draw.index_count, 0, 0..1);
        }
    }
}

/// The pipeline that draws egui into a view of `format`.
///
/// A plain format gets the shader that writes egui's gamma colors unchanged
/// (what egui is designed for); an sRGB one, the fallback of ADR 0006, gets the
/// one that decodes them first, since the hardware will encode.
fn create_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let entry_point = if format.has_srgb_suffix() {
        log::warn!(
            "the debug UI is drawn through the sRGB view {format:?}: blending happens in \
             linear space and looks different"
        );
        "fs_main_linear_framebuffer"
    } else {
        "fs_main_gamma_framebuffer"
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("hive ui"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                // egui's `Vertex`: position, uv, and the color as four bytes.
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x2,
                    1 => Float32x2,
                    2 => Uint32,
                ],
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry_point),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                // egui's colors are premultiplied: the source is added as it is,
                // and the destination fades by the source's alpha. The alpha
                // channel is blended the same way `egui-wgpu` does, so a
                // target that starts opaque stays opaque.
                blend: Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::One,
                        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn create_sampler(device: &wgpu::Device, options: TextureOptions) -> wgpu::Sampler {
    let filter = |f: egui::TextureFilter| match f {
        egui::TextureFilter::Nearest => wgpu::FilterMode::Nearest,
        egui::TextureFilter::Linear => wgpu::FilterMode::Linear,
    };
    let address = match options.wrap_mode {
        egui::TextureWrapMode::ClampToEdge => wgpu::AddressMode::ClampToEdge,
        egui::TextureWrapMode::Repeat => wgpu::AddressMode::Repeat,
        egui::TextureWrapMode::MirroredRepeat => wgpu::AddressMode::MirrorRepeat,
    };
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("hive ui sampler"),
        address_mode_u: address,
        address_mode_v: address,
        mag_filter: filter(options.magnification),
        min_filter: filter(options.minification),
        ..wgpu::SamplerDescriptor::default()
    })
}

/// A clip rectangle in egui points as a scissor rectangle in pixels
/// (`[x, y, width, height]`), clamped to the target; `None` when nothing is
/// left of it, so the mesh is not drawn at all.
///
/// Rounds each edge to the nearest pixel, as `egui-wgpu` does, so a panel's
/// clip rectangles meet without gaps.
fn scissor_rect(clip: egui::Rect, pixels_per_point: f32, target: [u32; 2]) -> Option<[u32; 4]> {
    // `as u32` saturates: negative and NaN edges become 0, infinite ones u32::MAX.
    let edge = |points: f32| (points * pixels_per_point).round() as u32;
    let min_x = edge(clip.min.x).min(target[0]);
    let min_y = edge(clip.min.y).min(target[1]);
    let max_x = edge(clip.max.x).clamp(min_x, target[0]);
    let max_y = edge(clip.max.y).clamp(min_y, target[1]);
    let (width, height) = (max_x - min_x, max_y - min_y);
    (width > 0 && height > 0).then_some([min_x, min_y, width, height])
}

#[cfg(test)]
mod tests {
    use egui::epaint::Mesh;
    use egui::{Color32, Pos2, Rect};
    use hive_diagnostics::{Instant, Metrics};

    use super::*;
    use crate::test_support::{
        CLEAR_BYTES, assert_all_pixels_near, clear_color, clear_scene, offscreen, read,
    };
    use crate::{Offscreen, RENDER_ACQUIRE, RENDER_SUBMIT, RENDER_UI};

    const WIDTH: u32 = 64;
    const HEIGHT: u32 = 48;

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1))
    }

    /// One egui frame, as `hive` runs it: a context on a fixed `RawInput`
    /// (a screen of the target's size, no events, no clock), `build` drawing
    /// into the root `Ui`.
    fn run_frame(
        ctx: &egui::Context,
        build: impl FnMut(&mut egui::Ui),
    ) -> (Vec<ClippedPrimitive>, TexturesDelta, f32) {
        let input = egui::RawInput {
            screen_rect: Some(rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32)),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(input, build);
        let primitives =
            ctx.tessellate(std::mem::take(&mut output.shapes), output.pixels_per_point);
        (
            primitives,
            std::mem::take(&mut output.textures_delta),
            output.pixels_per_point,
        )
    }

    /// A frame that paints one filled rectangle.
    fn rect_frame(
        ctx: &egui::Context,
        area: Rect,
        color: Color32,
    ) -> (Vec<ClippedPrimitive>, TexturesDelta, f32) {
        run_frame(ctx, |ui| {
            ui.painter()
                .rect_filled(area, egui::CornerRadius::ZERO, color);
        })
    }

    /// Renders a frame of egui output over `clear`, then clears the textures
    /// as its caller must.
    fn render_ui(
        target: &mut Offscreen,
        clear: [f32; 3],
        primitives: &[ClippedPrimitive],
        mut textures: TexturesDelta,
        pixels_per_point: f32,
    ) -> Vec<u8> {
        target
            .render(
                &clear_scene(clear),
                Some(UiFrame {
                    primitives,
                    textures: &textures,
                    pixels_per_point,
                    unchanged: false,
                }),
                &mut Metrics::new(),
            )
            .expect("render");
        textures.clear();
        read(target)
    }

    fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 4] {
        let i = ((y * WIDTH + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    fn assert_pixel_near(rgba: &[u8], x: u32, y: u32, expected: [u8; 4], tolerance: u8) {
        let got = pixel(rgba, x, y);
        for (g, e) in got.iter().zip(&expected) {
            assert!(
                g.abs_diff(*e) <= tolerance,
                "pixel ({x}, {y}): got {got:?}, expected {expected:?} +-{tolerance}"
            );
        }
    }

    const ORANGE: [u8; 4] = [200, 100, 50, 255];

    #[test]
    fn an_opaque_rectangle_covers_the_clear_color_and_only_there() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let ctx = egui::Context::default();
        let (primitives, textures, ppp) = rect_frame(
            &ctx,
            rect(8.0, 8.0, 40.0, 32.0),
            Color32::from_rgb(200, 100, 50),
        );
        let rgba = render_ui(&mut target, clear_color(), &primitives, textures, ppp);
        // Away from the antialiased edge, inside and outside.
        for (x, y) in [(10, 10), (24, 20), (37, 29)] {
            assert_pixel_near(&rgba, x, y, ORANGE, 2);
        }
        for (x, y) in [(2, 2), (50, 20), (60, 45), (24, 40)] {
            assert_pixel_near(&rgba, x, y, CLEAR_BYTES, 1);
        }
    }

    #[test]
    fn a_half_transparent_rectangle_blends_in_gamma_space() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let ctx = egui::Context::default();
        // Premultiplied white at alpha 128, over black.
        let (primitives, textures, ppp) = rect_frame(
            &ctx,
            rect(8.0, 8.0, 40.0, 32.0),
            Color32::from_white_alpha(128),
        );
        let rgba = render_ui(&mut target, [0.0; 3], &primitives, textures, ppp);
        // Gamma blending gives 128; blending in linear space would give about
        // 188 once the hardware encodes it.
        assert_pixel_near(&rgba, 24, 20, [128, 128, 128, 255], 2);
        assert_pixel_near(&rgba, 50, 40, [0, 0, 0, 255], 0);
    }

    #[test]
    fn a_render_target_viewed_as_srgb_still_draws_the_opaque_rectangle() {
        // The fallback of ADR 0006: the pass draws through the sRGB view with
        // the shader that decodes first.
        let mut target = offscreen(WIDTH, HEIGHT);
        target.ui_format = crate::offscreen::FORMAT;
        assert!(target.ui_format.has_srgb_suffix());
        let ctx = egui::Context::default();
        let (primitives, textures, ppp) = rect_frame(
            &ctx,
            rect(8.0, 8.0, 40.0, 32.0),
            Color32::from_rgb(200, 100, 50),
        );
        let rgba = render_ui(&mut target, clear_color(), &primitives, textures, ppp);
        assert_pixel_near(&rgba, 24, 20, ORANGE, 2);
        assert_pixel_near(&rgba, 60, 45, CLEAR_BYTES, 1);
    }

    #[test]
    fn a_mesh_clipped_away_leaves_no_pixel() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let ctx = egui::Context::default();
        let (mut primitives, textures, ppp) = rect_frame(
            &ctx,
            rect(0.0, 0.0, 64.0, 48.0),
            Color32::from_rgb(200, 100, 50),
        );
        for clipped in &mut primitives {
            // Entirely off the target; and, below, empty.
            clipped.clip_rect = rect(100.0, 100.0, 120.0, 120.0);
        }
        let rgba = render_ui(&mut target, clear_color(), &primitives, textures, ppp);
        assert_all_pixels_near(&rgba, CLEAR_BYTES, 1);

        for clipped in &mut primitives {
            clipped.clip_rect = rect(20.0, 20.0, 20.0, 30.0);
        }
        let rgba = render_ui(
            &mut target,
            clear_color(),
            &primitives,
            TexturesDelta::default(),
            ppp,
        );
        assert_all_pixels_near(&rgba, CLEAR_BYTES, 1);
    }

    #[test]
    fn a_clip_rectangle_cuts_the_mesh() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let ctx = egui::Context::default();
        let (mut primitives, textures, ppp) = rect_frame(
            &ctx,
            rect(0.0, 0.0, 64.0, 48.0),
            Color32::from_rgb(200, 100, 50),
        );
        for clipped in &mut primitives {
            clipped.clip_rect = rect(8.0, 8.0, 24.0, 24.0);
        }
        let rgba = render_ui(&mut target, clear_color(), &primitives, textures, ppp);
        assert_pixel_near(&rgba, 16, 16, ORANGE, 2);
        assert_pixel_near(&rgba, 30, 16, CLEAR_BYTES, 1);
        assert_pixel_near(&rgba, 16, 30, CLEAR_BYTES, 1);
        assert_pixel_near(&rgba, 4, 4, CLEAR_BYTES, 1);
    }

    #[test]
    fn a_texture_update_sent_with_a_skipped_frame_is_drawn_by_a_later_frame() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let ctx = egui::Context::default();
        // egui sends the font atlas (the texture every mesh of the panel
        // samples) once, with its first frame.
        let (_, mut textures, ppp) = rect_frame(
            &ctx,
            rect(8.0, 8.0, 40.0, 32.0),
            Color32::from_rgb(200, 100, 50),
        );
        assert!(
            !textures.set.is_empty(),
            "egui's first frame sets a texture"
        );

        // That frame is skipped (an occluded surface): `Renderer::render` still
        // applies its sets and frees, around no drawing.
        let skipped = UiFrame {
            primitives: &[],
            textures: &textures,
            pixels_per_point: ppp,
            unchanged: false,
        };
        target.painter.apply_sets(&target.gpu, &skipped);
        target.painter.apply_frees(&textures);
        textures.clear();

        // A later frame has no textures of its own and still draws.
        let (primitives_later, textures_later, _) = rect_frame(
            &ctx,
            rect(8.0, 8.0, 40.0, 32.0),
            Color32::from_rgb(200, 100, 50),
        );
        assert!(textures_later.set.is_empty());
        let rgba = render_ui(
            &mut target,
            clear_color(),
            &primitives_later,
            textures_later,
            ppp,
        );
        assert_pixel_near(&rgba, 24, 20, ORANGE, 2);
    }

    #[test]
    fn without_the_texture_nothing_is_drawn() {
        // The control of the test above: the same later frame, with the first
        // frame's textures never applied, draws nothing.
        let mut target = offscreen(WIDTH, HEIGHT);
        let ctx = egui::Context::default();
        let (_, mut lost, ppp) = rect_frame(
            &ctx,
            rect(8.0, 8.0, 40.0, 32.0),
            Color32::from_rgb(200, 100, 50),
        );
        lost.clear();
        let (primitives, textures, _) = rect_frame(
            &ctx,
            rect(8.0, 8.0, 40.0, 32.0),
            Color32::from_rgb(200, 100, 50),
        );
        let rgba = render_ui(&mut target, clear_color(), &primitives, textures, ppp);
        assert_all_pixels_near(&rgba, CLEAR_BYTES, 1);
    }

    /// A user texture of `pixels`, as a delta egui would send.
    fn texture_delta(
        id: TextureId,
        pos: Option<[usize; 2]>,
        size: [usize; 2],
        pixels: Vec<Color32>,
    ) -> TexturesDelta {
        let image = egui::ColorImage::new(size, pixels);
        let delta = match pos {
            None => ImageDelta::full(image, TextureOptions::NEAREST),
            Some(pos) => ImageDelta::partial(pos, image, TextureOptions::NEAREST),
        };
        let mut textures = TexturesDelta::default();
        textures.push(id, delta);
        textures
    }

    /// A mesh of one rectangle sampling the whole of texture `id`, tinted white.
    fn textured_rect(id: TextureId, area: Rect) -> Vec<ClippedPrimitive> {
        let mut mesh = Mesh::with_texture(id);
        mesh.add_rect_with_uv(area, rect(0.0, 0.0, 1.0, 1.0), Color32::WHITE);
        vec![ClippedPrimitive {
            clip_rect: Rect::EVERYTHING,
            primitive: Primitive::Mesh(mesh),
        }]
    }

    #[test]
    fn a_texture_freed_and_set_again_in_a_later_frame_draws() {
        let id = TextureId::User(7);
        let area = rect(8.0, 8.0, 40.0, 32.0);
        let green = Color32::from_rgb(0, 200, 0);
        let mut target = offscreen(WIDTH, HEIGHT);
        let mut render = |textures: TexturesDelta, primitives: &[ClippedPrimitive]| {
            render_ui(&mut target, [0.0; 3], primitives, textures, 1.0)
        };

        let drawn = render(
            texture_delta(id, None, [1, 1], vec![green]),
            &textured_rect(id, area),
        );
        assert_pixel_near(&drawn, 24, 20, [0, 200, 0, 255], 1);

        let mut freed = TexturesDelta::default();
        freed.free(id);
        let after_free = render(freed, &[]);
        assert_all_pixels_near(&after_free, [0, 0, 0, 255], 0);

        // The texture is gone: a mesh that still names it draws nothing.
        let gone = render(TexturesDelta::default(), &textured_rect(id, area));
        assert_all_pixels_near(&gone, [0, 0, 0, 255], 0);

        // Set again (with another color), it draws.
        let blue = Color32::from_rgb(0, 0, 200);
        let again = render(
            texture_delta(id, None, [1, 1], vec![blue]),
            &textured_rect(id, area),
        );
        assert_pixel_near(&again, 24, 20, [0, 0, 200, 255], 1);
    }

    #[test]
    fn a_patch_updates_part_of_a_texture() {
        let id = TextureId::User(1);
        let red = Color32::from_rgb(200, 0, 0);
        let green = Color32::from_rgb(0, 200, 0);
        let mut target = offscreen(WIDTH, HEIGHT);
        // A rectangle 16 wide on a 2-texel texture: 8 pixels a texel.
        let area = rect(0.0, 0.0, 16.0, 8.0);

        let whole = texture_delta(id, None, [2, 1], vec![red, red]);
        let before = render_ui(&mut target, [0.0; 3], &textured_rect(id, area), whole, 1.0);
        assert_pixel_near(&before, 12, 4, [200, 0, 0, 255], 1);

        let patch = texture_delta(id, Some([1, 0]), [1, 1], vec![green]);
        let after = render_ui(&mut target, [0.0; 3], &textured_rect(id, area), patch, 1.0);
        assert_pixel_near(&after, 4, 4, [200, 0, 0, 255], 1);
        assert_pixel_near(&after, 12, 4, [0, 200, 0, 255], 1);
    }

    #[test]
    fn a_patch_of_an_unknown_texture_is_ignored() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let id = TextureId::User(3);
        let patch = texture_delta(id, Some([0, 0]), [1, 1], vec![Color32::WHITE]);
        let rgba = render_ui(
            &mut target,
            [0.0; 3],
            &textured_rect(id, rect(0.0, 0.0, 8.0, 8.0)),
            patch,
            1.0,
        );
        assert_all_pixels_near(&rgba, [0, 0, 0, 255], 0);
    }

    #[test]
    fn a_frame_larger_than_the_buffers_grows_them_and_draws_all_of_it() {
        let id = TextureId::User(2);
        let mut mesh = Mesh::with_texture(id);
        // 3000 rectangles: 240 KB of vertices, over 10 times the first buffer.
        for _ in 0..3000 {
            mesh.add_rect_with_uv(
                rect(0.0, 0.0, 2.0, 2.0),
                rect(0.0, 0.0, 1.0, 1.0),
                Color32::WHITE,
            );
        }
        // The last one is what proves the end of the buffer arrived.
        mesh.add_rect_with_uv(
            rect(20.0, 20.0, 30.0, 30.0),
            rect(0.0, 0.0, 1.0, 1.0),
            Color32::WHITE,
        );
        let primitives = vec![ClippedPrimitive {
            clip_rect: Rect::EVERYTHING,
            primitive: Primitive::Mesh(mesh),
        }];
        let mut target = offscreen(WIDTH, HEIGHT);
        let white = texture_delta(id, None, [1, 1], vec![Color32::WHITE]);
        let rgba = render_ui(&mut target, [0.0; 3], &primitives, white, 1.0);
        assert_pixel_near(&rgba, 1, 1, [255; 4], 1);
        assert_pixel_near(&rgba, 25, 25, [255; 4], 1);
        assert_pixel_near(&rgba, 40, 40, [0, 0, 0, 255], 0);

        // A smaller frame afterwards reuses the larger buffers.
        let small = textured_rect(id, rect(40.0, 10.0, 50.0, 20.0));
        let rgba = render_ui(&mut target, [0.0; 3], &small, TexturesDelta::default(), 1.0);
        assert_pixel_near(&rgba, 45, 15, [255; 4], 1);
        assert_pixel_near(&rgba, 25, 25, [0, 0, 0, 255], 0);
    }

    #[test]
    fn a_scale_above_one_scales_the_meshes_and_the_clip() {
        let mut target = offscreen(WIDTH, HEIGHT);
        // The same 64x48 pixels as a 32x24 points screen at 2 pixels a point.
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(rect(0.0, 0.0, 32.0, 24.0)),
            viewports: std::iter::once((
                egui::ViewportId::ROOT,
                egui::ViewportInfo {
                    native_pixels_per_point: Some(2.0),
                    ..egui::ViewportInfo::default()
                },
            ))
            .collect(),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ui.painter().rect_filled(
                rect(4.0, 4.0, 20.0, 16.0),
                egui::CornerRadius::ZERO,
                Color32::from_rgb(200, 100, 50),
            );
        });
        assert!((output.pixels_per_point - 2.0).abs() < f32::EPSILON);
        let primitives = ctx.tessellate(std::mem::take(&mut output.shapes), 2.0);
        let textures = std::mem::take(&mut output.textures_delta);
        let rgba = render_ui(&mut target, clear_color(), &primitives, textures, 2.0);
        // Points 4..20 by 4..16 are pixels 8..40 by 8..32.
        assert_pixel_near(&rgba, 24, 20, ORANGE, 2);
        assert_pixel_near(&rgba, 44, 20, CLEAR_BYTES, 1);
        assert_pixel_near(&rgba, 24, 36, CLEAR_BYTES, 1);
    }

    #[test]
    fn a_pixels_per_point_that_is_not_positive_draws_nothing() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let ctx = egui::Context::default();
        let (primitives, textures, _) = rect_frame(
            &ctx,
            rect(8.0, 8.0, 40.0, 32.0),
            Color32::from_rgb(200, 100, 50),
        );
        let rgba = render_ui(&mut target, clear_color(), &primitives, textures, 0.0);
        assert_all_pixels_near(&rgba, CLEAR_BYTES, 1);
    }

    #[test]
    fn the_buffer_grows_to_the_next_power_of_two_and_never_shrinks() {
        assert_eq!(grown_capacity(16_384, 100), 16_384);
        assert_eq!(grown_capacity(16_384, 16_384), 16_384);
        assert_eq!(grown_capacity(16_384, 16_385), 32_768);
        assert_eq!(grown_capacity(16_384, 240_000), 262_144);
        assert_eq!(grown_capacity(262_144, 16_385), 262_144);
    }

    #[test]
    fn a_fitted_buffer_shrinks_only_under_half() {
        assert_eq!(fitted_capacity(1000, 500), 1000);
        assert_eq!(fitted_capacity(1000, 499), 499);
        assert_eq!(fitted_capacity(1000, 1000), 1000);
        assert_eq!(fitted_capacity(1000, 1001), 1024);
        // Just grown, the same contents keep it.
        assert_eq!(fitted_capacity(1024, 513), 1024);
    }

    #[test]
    fn the_vertex_layout_matches_the_shader() {
        // pos (2 f32), uv (2 f32), color (4 bytes): `ui.wgsl` and the vertex
        // attributes of the pipeline assume 20 bytes.
        assert_eq!(size_of::<Vertex>(), 20);
    }

    #[test]
    fn scissor_rounds_to_the_nearest_pixel() {
        let target = [64, 48];
        assert_eq!(
            scissor_rect(rect(8.0, 8.0, 40.0, 32.0), 1.0, target),
            Some([8, 8, 32, 24])
        );
        assert_eq!(
            scissor_rect(rect(8.4, 8.6, 39.6, 31.4), 1.0, target),
            Some([8, 9, 32, 22])
        );
        assert_eq!(
            scissor_rect(rect(4.0, 4.0, 20.0, 16.0), 2.0, target),
            Some([8, 8, 32, 24])
        );
    }

    #[test]
    fn scissor_is_clamped_to_the_target() {
        let target = [64, 48];
        assert_eq!(
            scissor_rect(rect(-10.0, -10.0, 100.0, 100.0), 1.0, target),
            Some([0, 0, 64, 48])
        );
        assert_eq!(
            scissor_rect(Rect::EVERYTHING, 1.0, target),
            Some([0, 0, 64, 48])
        );
        assert_eq!(
            scissor_rect(rect(60.0, 40.0, 100.0, 100.0), 1.0, target),
            Some([60, 40, 4, 8])
        );
    }

    #[test]
    fn scissor_is_none_when_nothing_is_left() {
        let target = [64, 48];
        // Outside on each side, empty, inverted, and not a number.
        for clip in [
            rect(64.0, 0.0, 80.0, 10.0),
            rect(0.0, 48.0, 10.0, 60.0),
            rect(-20.0, 0.0, 0.0, 10.0),
            rect(0.0, -20.0, 10.0, 0.0),
            rect(20.0, 20.0, 20.0, 30.0),
            rect(30.0, 20.0, 20.0, 30.0),
            rect(f32::NAN, f32::NAN, f32::NAN, f32::NAN),
        ] {
            assert_eq!(scissor_rect(clip, 1.0, target), None, "{clip:?}");
        }
    }

    #[test]
    fn a_frame_records_its_timings_in_the_open_metrics_frame() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let ctx = egui::Context::default();
        let (primitives, mut textures, ppp) =
            rect_frame(&ctx, rect(8.0, 8.0, 40.0, 32.0), Color32::WHITE);
        let mut metrics = Metrics::new();
        target
            .render(
                &clear_scene([0.0; 3]),
                Some(UiFrame {
                    primitives: &primitives,
                    textures: &textures,
                    pixels_per_point: ppp,
                    unchanged: false,
                }),
                &mut metrics,
            )
            .expect("render");
        textures.clear();
        metrics.end_frame(Instant::now());
        // A frame with a UI records its UI work and its submit; an offscreen
        // target has no surface to acquire.
        assert!(metrics.timing(RENDER_UI).is_some(), "render.ui");
        assert!(metrics.timing(RENDER_SUBMIT).is_some(), "render.submit");
        assert!(metrics.timing(RENDER_ACQUIRE).is_none(), "render.acquire");

        // Without a UI there is no UI work to report.
        let mut metrics = Metrics::new();
        target
            .render(&clear_scene([0.0; 3]), None, &mut metrics)
            .expect("render");
        metrics.end_frame(Instant::now());
        assert!(metrics.timing(RENDER_UI).is_none(), "render.ui");
        assert!(metrics.timing(RENDER_SUBMIT).is_some(), "render.submit");
    }

    #[test]
    fn an_unchanged_frame_is_drawn_from_what_was_uploaded() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let ctx = egui::Context::default();
        let area = rect(8.0, 8.0, 40.0, 32.0);
        let (white, textures, ppp) = rect_frame(&ctx, area, Color32::WHITE);
        let drawn_white = render_ui(&mut target, [0.0; 3], &white, textures, ppp);
        let (red, mut textures, _) = rect_frame(&ctx, area, Color32::RED);
        textures.clear();
        let frame = |primitives, textures, scale, unchanged| UiFrame {
            primitives,
            textures,
            pixels_per_point: scale,
            unchanged,
        };
        let none = TexturesDelta::default();
        let render = |target: &mut Offscreen, primitives, scale, unchanged| {
            let ui = Some(frame(primitives, &none, scale, unchanged));
            target
                .render(&clear_scene([0.0; 3]), ui, &mut Metrics::new())
                .expect("render");
            read(target)
        };

        // Said to be unchanged, the white one is drawn again.
        assert_eq!(render(&mut target, &red, ppp, true), drawn_white);
        // Not at another scale, for which what was uploaded was not made.
        assert_ne!(render(&mut target, &red, 2.0 * ppp, true), drawn_white);
        // Nor when the frame says it changed, and then that one is kept.
        let drawn_red = render(&mut target, &red, ppp, false);
        assert_ne!(drawn_red, drawn_white);
        assert_eq!(render(&mut target, &white, ppp, true), drawn_red);
        // A changed frame that was skipped, so never prepared, is not taken
        // for the one that was: the next uploads what it is given.
        let skipped = frame(&white, &none, ppp, false);
        target.painter.apply_sets(&target.gpu, &skipped);
        assert_eq!(render(&mut target, &white, ppp, true), drawn_white);
    }
}
