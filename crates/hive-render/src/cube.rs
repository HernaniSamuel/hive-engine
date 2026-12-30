//! The cube pipeline: instanced, lit, depth-tested cubes, and the chunks'
//! instance buffers that stay on the GPU between frames (the chunks that are
//! meshes go to [`MeshPainter`](crate::mesh::MeshPainter)).
//!
//! One painter per device, built by one constructor for both
//! [`Renderer`](crate::Renderer) and [`Offscreen`](crate::Offscreen), so they
//! cannot draw differently. The shader is `cube.wgsl`; group 0 is the camera
//! and group 1 the block textures ([`BlockTextureGroup`]), which the mesh
//! pipeline binds too.
//!
//! Each shader has three pipelines ([`Pipelines`], built together): the fill,
//! the fill with edges, and the x-ray pass's. [`PipelineKind`] holds the state
//! the cube and mesh painters share for them.

use std::collections::BTreeMap;

use bytemuck::{Pod, Zeroable};
use glam::Mat4;

use crate::culling::{ChunkCounts, Frustum};
use crate::depth::DEPTH_FORMAT;
use crate::scene::{ChunkGeometry, CubeInstance, SceneChunk, SceneLight};
use crate::settings::Wireframe;
use crate::shaders::{CUBE_SOURCE, create_module};
use crate::textures::BlockTextureGroup;
use crate::ui::GrowBuffer;

/// Vertices of a cube: six faces of two triangles, generated in the shader
/// from `vertex_index` (there is no vertex buffer).
const VERTICES_PER_CUBE: u32 = 36;

/// Triangles of a cube: two a face.
pub(crate) const TRIANGLES_PER_CUBE: u64 = 12;

/// How many cubes the instance buffer holds before it first grows (a power of
/// two, since it grows to powers of two). A few, so the sandbox's one cube and
/// the tests never reallocate.
const INITIAL_CUBES: u64 = 64;

/// The camera uniform of the shaders, group 0: `Camera` in `cube.wgsl`,
/// `mesh.wgsl` and `lines.wgsl` (which declares only the matrix, its first
/// field).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct CameraUniform {
    /// World space to clip space, by columns.
    view_projection: [f32; 16],
    /// `x` is the size of a pixel at distance 1
    /// ([`pixel_size`](crate::scene::pixel_size)); the rest only fill the
    /// `vec4`.
    pixel: [f32; 4],
    /// The unit direction towards the light, and in `w` its strength, from a
    /// sanitised [`SceneLight`].
    light: [f32; 4],
}

impl CameraUniform {
    /// The uniform of a frame drawn with `view_projection` on a target where a
    /// pixel at distance 1 is `pixel_size` blocks, lit by `light`, sanitised
    /// here.
    pub(crate) fn new(view_projection: &Mat4, pixel_size: f32, light: SceneLight) -> Self {
        let SceneLight {
            direction: [x, y, z],
            strength,
        } = light.sanitised();
        Self {
            view_projection: view_projection.to_cols_array(),
            pixel: [pixel_size, 0.0, 0.0, 0.0],
            light: [x, y, z, strength],
        }
    }
}

/// The size of the camera uniform: a `mat4x4<f32>` and two `vec4<f32>`.
const CAMERA_BYTES: u64 = size_of::<CameraUniform>() as u64;

/// One chunk's cubes on the GPU.
struct ChunkBuffer {
    /// The `SceneChunk::version` these cubes were uploaded for.
    version: u64,
    /// `None` until the chunk has a cube: an empty chunk has no buffer.
    instances: Option<GrowBuffer>,
    /// Cubes to draw; may be less than the buffer holds.
    count: u32,
    /// The `SceneChunk::size` these cubes were uploaded with: the edge of the
    /// box they lie in.
    size: u32,
    /// Whether this frame draws the chunk: it has cubes and the view sees it.
    /// Set by `prepare`; the draw and the counts read nothing else.
    visible: bool,
}

/// What to do with the chunk buffers for a scene, decided before any GPU call.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ChunkPlan {
    /// Indices into the scene's chunks whose geometry must be uploaded: new
    /// origins and changed versions, in scene order.
    pub(crate) upload: Vec<usize>,
    /// Stored origins the scene no longer has (for this kind of geometry), in
    /// origin order.
    pub(crate) free: Vec<[i64; 3]>,
}

/// Compares the scene's chunks whose geometry `wanted` accepts with the stored
/// ones (`version` reads the version a stored value was uploaded for). The
/// cube painter and the mesh painter each call it with their own kind, so a
/// chunk that changes kind is uploaded by one and freed by the other. Pure, so
/// the rule is tested without a GPU.
pub(crate) fn plan_chunks<T>(
    scene: &[SceneChunk<'_>],
    stored: &BTreeMap<[i64; 3], T>,
    version: impl Fn(&T) -> u64,
    wanted: impl Fn(&ChunkGeometry<'_>) -> bool,
) -> ChunkPlan {
    let upload = scene
        .iter()
        .enumerate()
        .filter(|(_, chunk)| wanted(&chunk.geometry))
        .filter(|(_, chunk)| stored.get(&chunk.origin).map(&version) != Some(chunk.version))
        .map(|(index, _)| index)
        .collect();

    // One sorted copy of the wanted origins, searched for each stored one:
    // right whatever the scene holds (a repeated origin included), at the cost
    // of one allocation a frame, small beside the scene's own work.
    let mut present: Vec<[i64; 3]> = scene
        .iter()
        .filter(|chunk| wanted(&chunk.geometry))
        .map(|chunk| chunk.origin)
        .collect();
    present.sort_unstable();
    let free = stored
        .keys()
        .filter(|origin| present.binary_search(origin).is_err())
        .copied()
        .collect();
    ChunkPlan { upload, free }
}

/// The pipelines of one scene shader (cubes or meshes), which differ in their
/// fragment entry point and, for the x-ray one, in the state of the pass: all
/// are made together, from one source, so a reload swaps them all or none.
pub(crate) struct Pipelines {
    /// The lit faces (`fs_main`).
    pub(crate) fill: wgpu::RenderPipeline,
    /// The lit faces with the edges of their triangles in black
    /// (`fs_wireframe`), in the same state as `fill`.
    pub(crate) edged: wgpu::RenderPipeline,
    /// The edges of the faces behind others, in grey (`fs_xray`), drawn after
    /// the fill: see [`PipelineKind::XRay`].
    pub(crate) xray: wgpu::RenderPipeline,
}

impl Pipelines {
    /// The pipeline that draws the fill for `wireframe`: switching the setting
    /// builds nothing, it picks. `XRay` draws the edged fill too; its grey
    /// edges come from [`xray`](Self::xray) in a pass after it.
    pub(crate) fn fill_for(&self, wireframe: Wireframe) -> &wgpu::RenderPipeline {
        match wireframe {
            Wireframe::Off => &self.fill,
            Wireframe::On | Wireframe::XRay => &self.edged,
        }
    }
}

/// The state of a scene pipeline that the cube and mesh pipelines share, so
/// that a chunk drawn as cubes or as a mesh is tested, culled and blended the
/// same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PipelineKind {
    /// The lit faces: counter-clockwise front faces, back faces culled,
    /// reverse-Z with a `Greater` test that writes depth, no blending, no
    /// depth bias (a bias in the fill would move the faces the wireframe off
    /// draws).
    Fill,
    /// The grey edges of hidden faces. A face is hidden where it is farther
    /// than what the fill drew, so the test is `Less` (reverse-Z: farther is
    /// smaller) and writes nothing; back faces are drawn too, since the far
    /// side of a shape is geometry the mesher made; the fragment's coverage
    /// blends over the color (`ALPHA_BLENDING`) so the edges are soft as the
    /// fill's are. A small bias towards the camera makes a hidden face's edge
    /// that lies exactly on a visible one lose the `Less` test, so the black
    /// edge stays black.
    XRay,
}

/// The constant part of the x-ray pass's depth bias, in units of the smallest
/// step of the depth at the primitive (wgpu's `DepthBiasState`): 1 is enough
/// for a hidden face's edge that lies exactly on a visible one, whose depths
/// are the same to rounding. Positive is towards the camera in reverse-Z.
const XRAY_BIAS_CONSTANT: i32 = 1;

/// The part of the bias that grows with the primitive's depth slope: a hidden
/// face's fragments within a pixel or two of the edge it shares with a visible
/// face are behind it by about that many pixels' worth of its own slope, not
/// by rounding, so a constant is not enough. Chosen with the test
/// `a_hidden_edge_on_a_visible_one_leaves_it_black`: of the 69 pixels on the
/// silhouette of a cube seen from a corner, 69 stay grey at 0, 37 at 1, 8 at 4,
/// 2 at 6 and none at 8; the views that graze a face need more (6 of 71 at 8,
/// 0 at 16), at the price of cutting more of the hidden edges that end at a
/// silhouette, so 8 it is.
const XRAY_BIAS_SLOPE: f32 = 8.0;

impl PipelineKind {
    /// The primitive state of a pipeline of this kind.
    pub(crate) fn primitive(self) -> wgpu::PrimitiveState {
        wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: match self {
                Self::Fill => Some(wgpu::Face::Back),
                Self::XRay => None,
            },
            ..wgpu::PrimitiveState::default()
        }
    }

    /// The depth test of a pipeline of this kind.
    pub(crate) fn depth_stencil(self) -> wgpu::DepthStencilState {
        let (write, compare, bias) = match self {
            // Reverse-Z: nearer is greater.
            Self::Fill => (
                true,
                wgpu::CompareFunction::Greater,
                wgpu::DepthBiasState::default(),
            ),
            Self::XRay => (
                false,
                wgpu::CompareFunction::Less,
                wgpu::DepthBiasState {
                    constant: XRAY_BIAS_CONSTANT,
                    slope_scale: XRAY_BIAS_SLOPE,
                    clamp: 0.0,
                },
            ),
        };
        wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(write),
            depth_compare: Some(compare),
            stencil: wgpu::StencilState::default(),
            bias,
        }
    }

    /// The color target of a pipeline of this kind, for a target viewed as
    /// `format`.
    pub(crate) fn color_target(self, format: wgpu::TextureFormat) -> wgpu::ColorTargetState {
        wgpu::ColorTargetState {
            format,
            blend: match self {
                Self::Fill => None,
                Self::XRay => Some(wgpu::BlendState::ALPHA_BLENDING),
            },
            write_mask: wgpu::ColorWrites::ALL,
        }
    }
}

/// The cube shader's state on one device: pipelines, the camera uniform, the
/// instance buffer of the scene's loose cubes and one per chunk.
pub(crate) struct CubePainter {
    pipelines: Pipelines,
    wireframe: Wireframe,
    /// Kept so a reloaded shader gets a pipeline of the same shape.
    layout: wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
    camera: wgpu::Buffer,
    /// Kept so the line pipeline is made with the same layout and binds the
    /// same group.
    camera_layout: wgpu::BindGroupLayout,
    camera_group: wgpu::BindGroup,
    instances: GrowBuffer,
    /// Cubes in the instance buffer, set by `prepare` and read by `paint`.
    count: u32,
    /// The chunks' buffers by origin: the scene's last, in `ChunkPos` order of
    /// their origins (a fixed draw order, ADR 0004).
    chunks: BTreeMap<[i64; 3], ChunkBuffer>,
    /// The chunks drawn and left out in the frame, set by `prepare`.
    in_view: ChunkCounts,
}

impl CubePainter {
    /// Builds the pipeline for a target viewed as `color_format` (the sRGB
    /// form the 3D passes draw through), reading the block textures through
    /// the layout of `textures`.
    pub(crate) fn new(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        textures: &BlockTextureGroup,
    ) -> Self {
        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hive cube camera"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                // The fragment stage reads the light.
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(CAMERA_BYTES),
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hive cube"),
            bind_group_layouts: &[Some(&camera_layout), Some(textures.layout())],
            immediate_size: 0,
        });
        let pipelines = create_pipelines(
            device,
            &create_module(device, "hive cube", CUBE_SOURCE),
            &layout,
            color_format,
        );

        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hive cube camera"),
            size: CAMERA_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let camera_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hive cube camera"),
            layout: &camera_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            }],
        });
        let instances = GrowBuffer::new(
            device,
            "hive cube instances",
            wgpu::BufferUsages::VERTEX,
            INITIAL_CUBES * size_of::<CubeInstance>() as u64,
        );
        Self {
            pipelines,
            wireframe: Wireframe::default(),
            layout,
            color_format,
            camera,
            camera_layout,
            camera_group,
            instances,
            count: 0,
            chunks: BTreeMap::new(),
            in_view: ChunkCounts::default(),
        }
    }

    /// The layout of the camera uniform's bind group, which the line pipeline
    /// shares.
    pub(crate) fn camera_layout(&self) -> &wgpu::BindGroupLayout {
        &self.camera_layout
    }

    /// The bind group of the camera, written by [`prepare`](Self::prepare)
    /// for every scene.
    pub(crate) fn camera_group(&self) -> &wgpu::BindGroup {
        &self.camera_group
    }

    /// A module for the cube shader `source` and the pipelines with it, with
    /// the layout and target format of the ones in use. Errors in `source` go
    /// to the device's error scope, not to the caller: build them inside one
    /// (`shaders::checked`), which catches a source that lacks any of the
    /// fragment entry points as well as one that does not compile.
    pub(crate) fn build_pipelines(
        &self,
        device: &wgpu::Device,
        source: &str,
    ) -> (wgpu::ShaderModule, Pipelines) {
        let module = create_module(device, "hive cube", source);
        let pipelines = create_pipelines(device, &module, &self.layout, self.color_format);
        (module, pipelines)
    }

    /// Draws with `pipelines` from now on (ones made by
    /// [`build_pipelines`](Self::build_pipelines) that had no error).
    pub(crate) fn set_pipelines(&mut self, pipelines: Pipelines) {
        self.pipelines = pipelines;
    }

    /// Draws the faces with the edges of their triangles, or without, for the
    /// frames after this call.
    pub(crate) fn set_wireframe(&mut self, wireframe: Wireframe) {
        self.wireframe = wireframe;
    }

    /// Uploads the camera's uniform `camera` (for every scene, with
    /// or without cubes: the lines of the frame read it too), the loose
    /// `cubes`, and the cubes of the `chunks` whose version changed; frees the
    /// buffers of chunks the scene no longer has; and chooses the chunks to
    /// draw, those `frustum` sees, or all of them with none. What
    /// [`paint`](Self::paint) then draws. Returns how many chunks were
    /// uploaded.
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &CameraUniform,
        cubes: &[CubeInstance],
        chunks: &[SceneChunk<'_>],
        frustum: Option<&Frustum>,
    ) -> u32 {
        queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(camera));

        self.count = 0;
        if !cubes.is_empty() {
            let bytes: &[u8] = bytemuck::cast_slice(cubes);
            self.instances.reserve(device, bytes.len() as u64);
            queue.write_buffer(&self.instances.buffer, 0, bytes);
            self.count = instance_count(cubes);
        }

        let plan = plan_chunks(
            chunks,
            &self.chunks,
            |chunk| chunk.version,
            |geometry| matches!(geometry, ChunkGeometry::Cubes(_)),
        );
        for origin in &plan.free {
            self.chunks.remove(origin);
        }
        for &index in &plan.upload {
            self.upload_chunk(device, queue, &chunks[index]);
        }
        let mut in_view = ChunkCounts::default();
        for (&origin, chunk) in &mut self.chunks {
            chunk.visible = in_view.decide(frustum, origin, chunk.size, chunk.count > 0);
        }
        self.in_view = in_view;
        // A chunk buffer is written once per upload, so the plan's length is
        // the frame's count, however many chunks were drawn.
        u32::try_from(plan.upload.len()).unwrap_or(u32::MAX)
    }

    /// Writes `chunk`'s cubes into its buffer, making it for a new origin. A
    /// chunk that carries no cubes is left alone (the plan never asks for one).
    fn upload_chunk(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, chunk: &SceneChunk<'_>) {
        let ChunkGeometry::Cubes(cubes) = chunk.geometry else {
            return;
        };
        let stored = self.chunks.entry(chunk.origin).or_insert(ChunkBuffer {
            version: chunk.version,
            instances: None,
            count: 0,
            size: chunk.size,
            visible: false,
        });
        stored.version = chunk.version;
        stored.size = chunk.size;
        stored.count = instance_count(cubes);
        if cubes.is_empty() {
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(cubes);
        let buffer = stored.instances.get_or_insert_with(|| {
            GrowBuffer::new(
                device,
                "hive chunk instances",
                wgpu::BufferUsages::VERTEX,
                bytes.len() as u64,
            )
        });
        buffer.reserve(device, bytes.len() as u64);
        queue.write_buffer(&buffer.buffer, 0, bytes);
    }

    /// How many chunks have buffers, for the tests of what is freed.
    #[cfg(test)]
    pub(crate) fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// The bytes of every chunk's buffers, drawn or not.
    pub(crate) fn buffer_bytes(&self) -> u64 {
        self.chunks
            .values()
            .filter_map(|chunk| chunk.instances.as_ref())
            .map(GrowBuffer::capacity)
            .sum()
    }

    /// The chunks of cubes [`paint`](Self::paint) draws and leaves out.
    pub(crate) fn in_view(&self) -> ChunkCounts {
        self.in_view
    }

    /// Triangles [`paint`](Self::paint) draws: 12 a cube, loose or in a chunk
    /// drawn.
    pub(crate) fn triangles(&self) -> u64 {
        let in_chunks: u64 = self
            .chunks
            .values()
            .filter(|chunk| chunk.visible)
            .map(|chunk| u64::from(chunk.count))
            .sum();
        (u64::from(self.count) + in_chunks) * TRIANGLES_PER_CUBE
    }

    /// Draws what [`prepare`](Self::prepare) uploaded, into a pass that has
    /// the depth attachment: the loose cubes, then the chunks, with the block
    /// textures bound from `textures`.
    pub(crate) fn paint(&self, pass: &mut wgpu::RenderPass<'_>, textures: &wgpu::BindGroup) {
        self.draw(pass, textures, self.pipelines.fill_for(self.wireframe));
    }

    /// With the wireframe at `XRay`, draws the same cubes again with the
    /// pipeline of the grey edges of hidden faces, after [`paint`](Self::paint);
    /// otherwise nothing. The one `draw` serves both, so they cannot disagree
    /// on what is drawn.
    pub(crate) fn paint_xray(&self, pass: &mut wgpu::RenderPass<'_>, textures: &wgpu::BindGroup) {
        if self.wireframe == Wireframe::XRay {
            self.draw(pass, textures, &self.pipelines.xray);
        }
    }

    /// The draw calls for the loose cubes and the visible chunks' cubes with
    /// `pipeline`.
    fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        textures: &wgpu::BindGroup,
        pipeline: &wgpu::RenderPipeline,
    ) {
        let mut bound = false;
        let mut bind = |pass: &mut wgpu::RenderPass<'_>| {
            if !bound {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &self.camera_group, &[]);
                pass.set_bind_group(1, textures, &[]);
                bound = true;
            }
        };
        if self.count > 0 {
            bind(pass);
            pass.set_vertex_buffer(0, self.instances.buffer.slice(..));
            pass.draw(0..VERTICES_PER_CUBE, 0..self.count);
        }
        for chunk in self.chunks.values().filter(|chunk| chunk.visible) {
            if let Some(instances) = &chunk.instances {
                bind(pass);
                pass.set_vertex_buffer(0, instances.buffer.slice(..));
                pass.draw(0..VERTICES_PER_CUBE, 0..chunk.count);
            }
        }
    }
}

/// `cubes.len()` as the draw call counts instances. A slice with more than
/// `u32::MAX` cubes would be 128 GiB; it is clamped, not an error.
fn instance_count(cubes: &[CubeInstance]) -> u32 {
    u32::try_from(cubes.len()).unwrap_or(u32::MAX)
}

/// The cube pipelines for a target viewed as `color_format`.
fn create_pipelines(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
) -> Pipelines {
    let make = |label, fragment, kind| {
        create_pipeline(device, shader, layout, color_format, label, fragment, kind)
    };
    Pipelines {
        fill: make("hive cube", "fs_main", PipelineKind::Fill),
        edged: make("hive cube edged", "fs_wireframe", PipelineKind::Fill),
        xray: make("hive cube x-ray", "fs_xray", PipelineKind::XRay),
    }
}

/// One cube pipeline, whose fragment stage is the entry point `fragment` and
/// whose state is that of `kind`.
fn create_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
    label: &str,
    fragment: &str,
    kind: PipelineKind,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<CubeInstance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                // `CubeInstance`: center, size, color, and the six layers as
                // two vectors of three.
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3,
                    1 => Float32,
                    2 => Float32x3,
                    3 => Uint32x3,
                    4 => Uint32x3,
                ],
            })],
        },
        // The fill's back faces are culled: half the fragments of a closed
        // solid, and a camera inside a cube sees none of it.
        primitive: kind.primitive(),
        depth_stencil: Some(kind.depth_stencil()),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(kind.color_target(color_format))],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use glam::{Quat, Vec3};
    use hive_diagnostics::Metrics;
    use hive_mesh::ChunkMesh;

    use super::*;
    use crate::test_support::{
        CLEAR_BYTES, assert_all_pixels_near, clear_color, gauge, linear_to_srgb_byte, offscreen,
        origin_camera, read, render_frame, set_wireframe, srgb_to_linear,
    };
    use crate::{Scene, SceneCamera, test_support};

    const WIDTH: u32 = 64;
    const HEIGHT: u32 = 64;

    // Copies of the direction of `SceneLight::default` and of the constants of
    // `cube.wgsl`: changing either for good means changing these (and the
    // reference image) too.
    const SUN: [f32; 3] = [0.3, 1.0, 0.5];
    const AMBIENT: f32 = 0.25;
    const DIFFUSE: f32 = 0.75;

    /// A cube of `size` at `center`, of linear RGB `color` (opaque).
    fn cube(center: [f32; 3], size: f32, color: [f32; 3]) -> CubeInstance {
        CubeInstance {
            center,
            size,
            color,
            textures: [hive_mesh::NO_TEXTURE; 6],
        }
    }

    /// Renders `cubes` seen by `camera` over the test clear color and returns
    /// the pixels.
    fn draw(camera: SceneCamera, cubes: &[CubeInstance]) -> Vec<u8> {
        let mut target = offscreen(WIDTH, HEIGHT);
        target
            .render(
                &Scene {
                    clear: clear_color(),
                    light: SceneLight::default(),
                    sky: None,
                    camera,
                    cubes,
                    chunks: &[],
                    boxes: &[],
                    crosshair: None,
                },
                None,
                &mut Metrics::new(),
            )
            .expect("render");
        read(&target)
    }

    fn centre(rgba: &[u8]) -> [u8; 4] {
        let i = (((HEIGHT / 2) * WIDTH + WIDTH / 2) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    /// The bytes a face with `normal` shows for a cube of linear `color`,
    /// from the mirrored constants.
    fn shade(color: [f32; 3], normal: [f32; 3]) -> [u8; 4] {
        let length = SUN.iter().map(|c| c * c).sum::<f32>().sqrt();
        let facing: f32 = normal.iter().zip(SUN).map(|(n, s)| n * s / length).sum();
        let light = AMBIENT + DIFFUSE * facing.max(0.0);
        let [r, g, b] = color.map(|c| linear_to_srgb_byte(c * light));
        [r, g, b, 255]
    }

    fn grey(srgb: f32) -> [f32; 3] {
        [srgb_to_linear(srgb); 3]
    }

    fn assert_near(got: [u8; 4], want: [u8; 4], tolerance: u8) {
        for (g, w) in got.iter().zip(want) {
            assert!(g.abs_diff(w) <= tolerance, "got {got:?}, expected {want:?}");
        }
    }

    #[test]
    fn a_cube_has_the_shade_the_shader_gives() {
        let color = grey(0.8);
        // The camera sees the +Z face of a cube straight ahead.
        let rgba = draw(origin_camera(), &[cube([0.0, 0.0, -3.0], 1.0, color)]);
        assert_near(centre(&rgba), shade(color, [0.0, 0.0, 1.0]), 2);
        // And it is a cube, not the clear color: the corner is untouched.
        assert_near([rgba[0], rgba[1], rgba[2], rgba[3]], CLEAR_BYTES, 1);
    }

    /// Whether a pixel of the 3x3 around `at` is dark: every channel under 64,
    /// where the face the tests look at is about 160. An edge pixel is black,
    /// or nearly, depending on how the point falls against the pixel grid.
    fn dark_near(rgba: &[u8], (x, y): (u32, u32)) -> bool {
        (y - 1..=y + 1).any(|y| {
            (x - 1..=x + 1).any(|x| {
                let i = ((y * WIDTH + x) * 4) as usize;
                rgba[i..i + 3].iter().all(|&c| c < 64)
            })
        })
    }

    #[test]
    fn with_the_wireframe_on_a_quads_diagonal_and_sides_are_black_and_its_triangles_are_lit() {
        let color = grey(0.8);
        let cubes = [cube([0.0, 0.0, -3.0], 1.0, color)];
        // The +Z face, at z = -2.5, spans x and y from -0.5 to 0.5: about 18 px
        // square in the middle of the picture. A point on its diagonal (u = v),
        // one on a side, one inside each triangle.
        let diagonal = pixel_of([0.1, 0.1, -2.5]);
        let side = pixel_of([0.5, 0.2, -2.5]);
        let lower_right = pixel_of([0.25, -0.25, -2.5]);
        let upper_left = pixel_of([-0.25, 0.25, -2.5]);

        let mut target = offscreen(WIDTH, HEIGHT);
        set_wireframe(&mut target, Wireframe::On);
        let (rgba, _) = render_frame(
            &mut target,
            &Scene {
                clear: clear_color(),
                light: SceneLight::default(),
                sky: None,
                camera: origin_camera(),
                cubes: &cubes,
                chunks: &[],
                boxes: &[],
                crosshair: None,
            },
        );
        assert!(dark_near(&rgba, diagonal), "no edge on the diagonal");
        assert!(dark_near(&rgba, side), "no edge on the side");
        let lit = shade(color, [0.0, 0.0, 1.0]);
        assert_near(pixel_at(&rgba, lower_right), lit, 2);
        assert_near(pixel_at(&rgba, upper_left), lit, 2);
        // And the picture's corner is still the clear color.
        assert_near([rgba[0], rgba[1], rgba[2], rgba[3]], CLEAR_BYTES, 1);

        // Off again: no edge on the face.
        set_wireframe(&mut target, Wireframe::Off);
        let (rgba, _) = render_frame(
            &mut target,
            &Scene {
                clear: clear_color(),
                light: SceneLight::default(),
                sky: None,
                camera: origin_camera(),
                cubes: &cubes,
                chunks: &[],
                boxes: &[],
                crosshair: None,
            },
        );
        assert!(!dark_near(&rgba, diagonal));
        assert_near(pixel_at(&rgba, diagonal), lit, 2);
    }

    /// The picture of `cubes` seen by `camera` with `wireframe`.
    fn draw_with(camera: SceneCamera, cubes: &[CubeInstance], wireframe: Wireframe) -> Vec<u8> {
        let mut target = offscreen(WIDTH, HEIGHT);
        set_wireframe(&mut target, wireframe);
        let (rgba, _) = render_frame(
            &mut target,
            &Scene {
                clear: clear_color(),
                light: SceneLight::default(),
                sky: None,
                camera,
                cubes,
                chunks: &[],
                boxes: &[],
                crosshair: None,
            },
        );
        rgba
    }

    /// Whether a pixel is the x-ray grey, linear 0.35 (`XRAY_COLOR`), within a
    /// few levels: an edge's own coverage is nearly 1 at its middle, and the
    /// tests' cubes are saturated colors, so no lit face is grey.
    fn is_xray_grey(pixel: &[u8]) -> bool {
        let grey = linear_to_srgb_byte(0.35);
        pixel[..3].iter().all(|&c| c.abs_diff(grey) <= 12)
    }

    /// How many pixels of `rgba` are the x-ray grey, inside the rectangle of
    /// pixels from `from` to `to`, both included.
    fn grey_pixels(rgba: &[u8], from: (u32, u32), to: (u32, u32)) -> usize {
        (from.1..=to.1)
            .flat_map(|y| (from.0..=to.0).map(move |x| (x, y)))
            .filter(|&at| is_xray_grey(&pixel_at(rgba, at)))
            .count()
    }

    /// A red cube, so that no lit face is grey.
    const RED: [f32; 3] = [0.9, 0.1, 0.1];

    #[test]
    fn a_block_behind_another_shows_grey_edges_where_hidden_and_black_ones_where_not() {
        // The near cube covers the middle of the picture, 18 px wide on its
        // front face; the far one, 2 wide at z = -5, starts at x = 0.5, so its
        // left edge is behind the near cube and its right edge, at x = 2.5, is
        // not.
        let near = cube([0.0, 0.0, -3.0], 1.0, RED);
        let far = cube([1.5, 0.0, -6.0], 2.0, RED);
        let behind = (pixel_of([-0.35, 0.35, -2.5]), pixel_of([0.35, -0.35, -2.5]));
        let right_edge = pixel_of([2.5, 0.0, -5.0]);

        let on = draw_with(origin_camera(), &[near, far], Wireframe::On);
        let xray = draw_with(origin_camera(), &[near, far], Wireframe::XRay);
        let near_alone = draw_with(origin_camera(), &[near], Wireframe::XRay);

        // `on` has no grey anywhere. In `x-ray` the far cube's edges show
        // through the near cube's face, beyond what the near cube's own
        // far side shows.
        assert_eq!(grey_pixels(&on, (0, 0), (WIDTH - 1, HEIGHT - 1)), 0);
        let through = grey_pixels(&xray, behind.0, behind.1);
        let own = grey_pixels(&near_alone, behind.0, behind.1);
        assert!(
            through >= own + 10,
            "{through} grey pixels behind the near cube, {own} with the far cube absent"
        );
        // The far cube's edge that nothing hides is black, as with `on`.
        assert!(dark_near(&on, right_edge), "no edge on the right, with on");
        assert!(dark_near(&xray, right_edge), "no edge on the right, x-ray");
    }

    #[test]
    fn a_hidden_edge_on_a_visible_one_leaves_it_black() {
        // One cube from a corner: the silhouette's six edges are each shared
        // by a visible face and a hidden one, so the hidden face's edge lies
        // exactly where the black one is, at the same depth. The depth bias is
        // what keeps it from drawing grey over the black.
        let cubes = [cube([0.0; 3], 1.0, RED)];
        for eye in [[0.9, 1.8, 1.5], [-1.4, 0.8, 1.9], [1.8, -1.2, -1.0]] {
            let camera = test_support::looking_at(Vec3::from(eye), Vec3::ZERO);
            let on = draw_with(camera, &cubes, Wireframe::On);
            let xray = draw_with(camera, &cubes, Wireframe::XRay);
            // The silhouette's pixels: black ones next to the clear color.
            let is_clear = |x: u32, y: u32| {
                let i = ((y * WIDTH + x) * 4) as usize;
                on[i..i + 4]
                    .iter()
                    .zip(CLEAR_BYTES)
                    .all(|(a, b)| a.abs_diff(b) <= 1)
            };
            let silhouette: Vec<usize> = (1..HEIGHT - 1)
                .flat_map(|y| (1..WIDTH - 1).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    let i = ((y * WIDTH + x) * 4) as usize;
                    on[i..i + 3].iter().all(|&c| c < 20)
                        && (is_clear(x - 1, y)
                            || is_clear(x + 1, y)
                            || is_clear(x, y - 1)
                            || is_clear(x, y + 1))
                })
                .map(|(x, y)| (y * WIDTH + x) as usize)
                .collect();
            assert!(
                silhouette.len() > 30,
                "{} silhouette pixels",
                silhouette.len()
            );
            let grey = silhouette
                .iter()
                .filter(|&&i| xray[i * 4..i * 4 + 3].iter().any(|&c| c > 64))
                .count();
            assert!(
                grey * 8 <= silhouette.len(),
                "{eye:?}: {grey} of {} silhouette pixels are not black with x-ray",
                silhouette.len()
            );
        }
    }

    #[test]
    fn x_ray_and_the_wireframe_off_count_the_same_triangles() {
        let cubes = [
            cube([0.0, 0.0, -3.0], 1.0, RED),
            cube([1.5, 0.0, -6.0], 2.0, RED),
        ];
        let mut triangles = Vec::new();
        for wireframe in [Wireframe::Off, Wireframe::On, Wireframe::XRay] {
            let mut target = offscreen(WIDTH, HEIGHT);
            set_wireframe(&mut target, wireframe);
            let (_, metrics) = render_frame(
                &mut target,
                &Scene {
                    clear: clear_color(),
                    light: SceneLight::default(),
                    sky: None,
                    camera: origin_camera(),
                    cubes: &cubes,
                    chunks: &[],
                    boxes: &[],
                    crosshair: None,
                },
            );
            triangles.push(gauge(&metrics, crate::RENDER_TRIANGLES));
        }
        assert_eq!(triangles, [24, 24, 24]);
    }

    #[test]
    fn the_faces_of_a_cube_have_the_shades_of_their_normals() {
        let color = grey(0.8);
        let cubes = [cube([0.0, 0.0, 0.0], 2.0, color)];
        // Looking at the origin from each side, the near face's normal points
        // back at the camera. The camera is 4 m from the middle, 3 m from
        // the face.
        let views = [
            (Vec3::new(4.0, 0.0, 0.0), [1.0, 0.0, 0.0]),
            (Vec3::new(-4.0, 0.0, 0.0), [-1.0, 0.0, 0.0]),
            (Vec3::new(0.0, 4.0, 0.0), [0.0, 1.0, 0.0]),
            (Vec3::new(0.0, -4.0, 0.0), [0.0, -1.0, 0.0]),
            (Vec3::new(0.0, 0.0, 4.0), [0.0, 0.0, 1.0]),
            (Vec3::new(0.0, 0.0, -4.0), [0.0, 0.0, -1.0]),
        ];
        for (position, normal) in views {
            let toward = -Vec3::from(normal);
            // Any up that is not the view direction: the roll does not matter
            // for the centre pixel.
            let up = if toward.y.abs() > 0.9 {
                Vec3::Z
            } else {
                Vec3::Y
            };
            let right = toward.cross(up).normalize();
            let camera = SceneCamera {
                position,
                rotation: Quat::from_mat3(&glam::Mat3::from_cols(
                    right,
                    right.cross(toward),
                    -toward,
                )),
                ..origin_camera()
            };
            let rgba = draw(camera, &cubes);
            assert_near(centre(&rgba), shade(color, normal), 2);
        }
    }

    #[test]
    fn a_cube_behind_the_camera_draws_nothing() {
        let rgba = draw(
            origin_camera(),
            &[
                cube([0.0, 0.0, 3.0], 1.0, grey(0.8)),
                cube([0.0, 0.0, 0.5], 0.2, grey(0.8)),
            ],
        );
        assert_all_pixels_near(&rgba, CLEAR_BYTES, 1);
    }

    #[test]
    fn of_two_overlapping_cubes_the_nearer_wins_in_either_order() {
        let near = cube([0.0, 0.0, -3.0], 1.0, [1.0, 0.0, 0.0]);
        let far = cube([0.0, 0.0, -6.0], 3.0, [0.0, 0.0, 1.0]);
        let want = shade([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        assert_near(centre(&draw(origin_camera(), &[near, far])), want, 2);
        assert_near(centre(&draw(origin_camera(), &[far, near])), want, 2);
        // The far one is bigger and shows around the near one: at 20 px from
        // the left it is 12 px from the near cube's edge (the near cube spans
        // about 23..41, the far one about 17..47 at 64 px and 70 degrees).
        let rgba = draw(origin_camera(), &[near, far]);
        let i = (((HEIGHT / 2) * WIDTH + 20) * 4) as usize;
        let side = [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]];
        assert_near(side, shade([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]), 2);
    }

    #[test]
    fn a_camera_inside_a_cube_sees_none_of_it() {
        let rgba = draw(origin_camera(), &[cube([0.0, 0.0, 0.0], 4.0, grey(0.8))]);
        assert_all_pixels_near(&rgba, CLEAR_BYTES, 1);
    }

    #[test]
    fn many_cubes_grow_the_instance_buffer_and_all_are_drawn() {
        // More than the initial capacity, in a row across the screen; the
        // middle one is the one the centre pixel shows.
        let count = INITIAL_CUBES as usize * 2 + 1;
        let cubes: Vec<CubeInstance> = (0..count)
            .map(|i| {
                cube(
                    [(i as f32 - (count / 2) as f32) * 0.5, 0.0, -5.0],
                    0.4,
                    grey(0.8),
                )
            })
            .collect();
        let rgba = draw(origin_camera(), &cubes);
        assert_near(centre(&rgba), shade(grey(0.8), [0.0, 0.0, 1.0]), 2);
    }

    // The decision of what to upload and free.

    fn chunk(origin: [i64; 3], version: u64) -> SceneChunk<'static> {
        SceneChunk {
            origin,
            size: 32,
            version,
            geometry: ChunkGeometry::Cubes(&[]),
        }
    }

    fn mesh_chunk(origin: [i64; 3], version: u64) -> SceneChunk<'static> {
        static EMPTY: ChunkMesh = ChunkMesh { quads: Vec::new() };
        SceneChunk {
            origin,
            size: 32,
            version,
            geometry: ChunkGeometry::Mesh(&EMPTY),
        }
    }

    fn stored(chunks: &[([i64; 3], u64)]) -> BTreeMap<[i64; 3], u64> {
        chunks.iter().copied().collect()
    }

    fn plan(scene: &[SceneChunk<'_>], stored: &BTreeMap<[i64; 3], u64>) -> ChunkPlan {
        plan_chunks(
            scene,
            stored,
            |version| *version,
            |geometry| matches!(geometry, ChunkGeometry::Cubes(_)),
        )
    }

    #[test]
    fn a_new_origin_is_uploaded() {
        let got = plan(&[chunk([0, 0, 0], 1)], &stored(&[]));
        assert_eq!(got.upload, [0]);
        assert!(got.free.is_empty());
    }

    #[test]
    fn the_same_version_uploads_nothing() {
        let got = plan(&[chunk([0, 0, 0], 4)], &stored(&[([0, 0, 0], 4)]));
        assert_eq!(got, ChunkPlan::default());
    }

    #[test]
    fn a_different_version_is_uploaded_whether_higher_or_lower() {
        // Versions are compared for equality, not order.
        let scene = [chunk([0, 0, 0], 5), chunk([32, 0, 0], 2)];
        let got = plan(&scene, &stored(&[([0, 0, 0], 4), ([32, 0, 0], 3)]));
        assert_eq!(got.upload, [0, 1]);
        assert!(got.free.is_empty());
    }

    #[test]
    fn an_absent_origin_is_freed() {
        let scene = [chunk([0, 0, 0], 1)];
        let got = plan(
            &scene,
            &stored(&[([-32, 0, 0], 1), ([0, 0, 0], 1), ([64, 0, 0], 7)]),
        );
        assert!(got.upload.is_empty());
        assert_eq!(got.free, [[-32, 0, 0], [64, 0, 0]]);
    }

    #[test]
    fn an_empty_scene_frees_everything() {
        let got = plan(&[], &stored(&[([0, 0, 0], 1), ([32, 0, 0], 1)]));
        assert_eq!(got.free, [[0, 0, 0], [32, 0, 0]]);
    }

    #[test]
    fn a_swapped_origin_uploads_the_new_one_and_frees_the_old_one() {
        // As many chunks as before, but not the same.
        let got = plan(&[chunk([32, 0, 0], 1)], &stored(&[([0, 0, 0], 1)]));
        assert_eq!(got.upload, [0]);
        assert_eq!(got.free, [[0, 0, 0]]);
    }

    #[test]
    fn a_repeated_origin_does_not_keep_another_chunk_alive() {
        let scene = [chunk([0, 0, 0], 1), chunk([0, 0, 0], 1)];
        let got = plan(&scene, &stored(&[([0, 0, 0], 1), ([32, 0, 0], 1)]));
        assert!(got.upload.is_empty());
        assert_eq!(got.free, [[32, 0, 0]]);
    }

    #[test]
    fn a_chunk_that_carries_a_mesh_is_not_the_cube_painters() {
        // The cube painter plans only for cubes: a mesh at an origin it holds
        // frees the cubes there, and a mesh at a new one uploads nothing.
        let scene = [mesh_chunk([0, 0, 0], 2), mesh_chunk([32, 0, 0], 1)];
        let got = plan(&scene, &stored(&[([0, 0, 0], 1)]));
        assert!(got.upload.is_empty());
        assert_eq!(got.free, [[0, 0, 0]]);
    }

    // On the GPU.

    /// The cubes of the chunk tests: one per chunk, in front of the camera,
    /// off the axis so that the centre pixel is not a coincidence.
    const CHUNK_CUBE: [f32; 3] = [1.0, 0.5, -4.0];

    fn chunk_cube(color: [f32; 3]) -> [CubeInstance; 1] {
        [cube(CHUNK_CUBE, 1.0, color)]
    }

    /// A chunk of `cubes` at a fixed origin, as the version says.
    fn with(version: u64, cubes: &[CubeInstance]) -> SceneChunk<'_> {
        SceneChunk {
            // A box that holds the cubes of these tests, the longest row
            // included.
            origin: [-64, -64, -64],
            size: 128,
            version,
            geometry: ChunkGeometry::Cubes(cubes),
        }
    }

    /// The pixel of `WIDTH`x`HEIGHT` where `view_projection` puts `point`
    /// seen by `origin_camera`.
    fn pixel_of(point: [f32; 3]) -> (u32, u32) {
        test_support::pixel_of(&origin_camera(), (WIDTH, HEIGHT), point)
    }

    fn pixel_at(rgba: &[u8], (x, y): (u32, u32)) -> [u8; 4] {
        let i = ((y * WIDTH + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    /// Renders `chunks` and returns the pixels and the frame's
    /// `render.chunk_uploads`.
    fn draw_on(target: &mut crate::Offscreen, chunks: &[SceneChunk<'_>]) -> (Vec<u8>, u64) {
        let (rgba, metrics) = render_frame(
            target,
            &Scene {
                clear: clear_color(),
                light: SceneLight::default(),
                sky: None,
                camera: origin_camera(),
                cubes: &[],
                chunks,
                boxes: &[],
                crosshair: None,
            },
        );
        (rgba, gauge(&metrics, crate::RENDER_CHUNK_UPLOADS))
    }

    #[test]
    fn a_chunk_is_drawn_where_the_view_puts_its_cubes() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let red = [1.0, 0.0, 0.0];
        let cubes = chunk_cube(red);
        let (rgba, uploads) = draw_on(&mut target, &[with(1, &cubes)]);
        // The +Z face is the one that covers the cube's middle from here.
        let want = shade(red, [0.0, 0.0, 1.0]);
        assert_near(pixel_at(&rgba, pixel_of(CHUNK_CUBE)), want, 2);
        assert_near([rgba[0], rgba[1], rgba[2], rgba[3]], CLEAR_BYTES, 1);
        assert_eq!(uploads, 1);
    }

    #[test]
    fn a_chunk_is_uploaded_again_only_when_its_version_changes() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let red = chunk_cube([1.0, 0.0, 0.0]);
        let blue = chunk_cube([0.0, 0.0, 1.0]);
        let at = pixel_of(CHUNK_CUBE);
        let face = [0.0, 0.0, 1.0];

        let (rgba, uploads) = draw_on(&mut target, &[with(1, &red)]);
        assert_near(pixel_at(&rgba, at), shade([1.0, 0.0, 0.0], face), 2);
        assert_eq!(uploads, 1);

        // Same version, other cubes: the renderer trusts the version, so the
        // GPU still holds the red ones and nothing is uploaded.
        let (rgba, uploads) = draw_on(&mut target, &[with(1, &blue)]);
        assert_near(pixel_at(&rgba, at), shade([1.0, 0.0, 0.0], face), 2);
        assert_eq!(uploads, 0);

        let (rgba, uploads) = draw_on(&mut target, &[with(2, &blue)]);
        assert_near(pixel_at(&rgba, at), shade([0.0, 0.0, 1.0], face), 2);
        assert_eq!(uploads, 1);

        let (_, uploads) = draw_on(&mut target, &[with(2, &blue)]);
        assert_eq!(uploads, 0);
    }

    #[test]
    fn a_chunk_missing_from_the_scene_is_freed_and_not_drawn() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let cubes = chunk_cube([1.0, 0.0, 0.0]);
        let scene = [with(1, &cubes)];
        draw_on(&mut target, &scene);
        assert_eq!(target.cubes.chunks.len(), 1);

        let (rgba, uploads) = draw_on(&mut target, &[]);
        assert!(target.cubes.chunks.is_empty());
        assert_all_pixels_near(&rgba, CLEAR_BYTES, 1);
        assert_eq!(uploads, 0);

        // Back again with the version it had: a new buffer, so it is uploaded.
        let (rgba, uploads) = draw_on(&mut target, &scene);
        assert_eq!(uploads, 1);
        assert_near(
            pixel_at(&rgba, pixel_of(CHUNK_CUBE)),
            shade([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            2,
        );
    }

    #[test]
    fn an_empty_chunk_counts_as_an_upload_and_draws_nothing() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let scene = [chunk([0, 0, 0], 1)];
        let (rgba, uploads) = draw_on(&mut target, &scene);
        assert_all_pixels_near(&rgba, CLEAR_BYTES, 1);
        assert_eq!(uploads, 1);
        let (_, uploads) = draw_on(&mut target, &scene);
        assert_eq!(uploads, 0);
    }

    #[test]
    fn a_chunk_that_grows_past_its_buffer_draws_all_its_cubes() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let few = [cube([-1.0, 0.0, -5.0], 0.4, grey(0.8))];
        // A row across the screen, the middle cube the one at the centre pixel.
        let count = INITIAL_CUBES as usize * 2 + 1;
        let many: Vec<CubeInstance> = (0..count)
            .map(|i| {
                cube(
                    [(i as f32 - (count / 2) as f32) * 0.5, 0.0, -5.0],
                    0.4,
                    grey(0.8),
                )
            })
            .collect();
        draw_on(&mut target, &[with(1, &few)]);
        let (rgba, uploads) = draw_on(&mut target, &[with(2, &many)]);
        assert_eq!(uploads, 1);
        assert_near(centre(&rgba), shade(grey(0.8), [0.0, 0.0, 1.0]), 2);
    }

    #[test]
    fn chunks_and_loose_cubes_draw_in_one_scene_with_depth() {
        let mut target = offscreen(WIDTH, HEIGHT);
        // A chunk's cube in front of a loose one, on the axis: the chunk's
        // wins whatever is drawn first.
        let near = [cube([0.0, 0.0, -3.0], 1.0, [1.0, 0.0, 0.0])];
        let far = [cube([0.0, 0.0, -6.0], 3.0, [0.0, 0.0, 1.0])];
        let chunks = [with(1, &near)];
        let mut metrics = Metrics::new();
        target
            .render(
                &Scene {
                    clear: clear_color(),
                    light: SceneLight::default(),
                    sky: None,
                    camera: origin_camera(),
                    cubes: &far,
                    chunks: &chunks,
                    boxes: &[],
                    crosshair: None,
                },
                None,
                &mut metrics,
            )
            .expect("render");
        let rgba = read(&target);
        assert_near(centre(&rgba), shade([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]), 2);
    }

    #[test]
    fn a_scene_records_its_time_with_or_without_cubes() {
        use crate::RENDER_SCENE;
        use hive_diagnostics::Instant;
        let mut target = offscreen(8, 8);
        let mut metrics = Metrics::new();
        target
            .render(
                &Scene {
                    clear: [0.0; 3],
                    light: SceneLight::default(),
                    sky: None,
                    camera: origin_camera(),
                    cubes: &[],
                    chunks: &[],
                    boxes: &[],
                    crosshair: None,
                },
                None,
                &mut metrics,
            )
            .expect("render");
        metrics.end_frame(Instant::now());
        assert!(metrics.timing(RENDER_SCENE).is_some());
    }
}
