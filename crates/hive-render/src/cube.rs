//! The cube pipeline: instanced, lit, depth-tested cubes, and the chunks'
//! instance buffers that stay on the GPU between frames (the chunks that are
//! meshes go to [`MeshPainter`](crate::mesh::MeshPainter)).
//!
//! One painter per device, built by one constructor for both
//! [`Renderer`](crate::Renderer) and [`Offscreen`](crate::Offscreen), so they
//! cannot draw differently. The shader is `cube.wgsl`.

use std::collections::BTreeMap;

use crate::depth::DEPTH_FORMAT;
use crate::scene::{ChunkGeometry, CubeInstance, SceneCamera, SceneChunk, view_projection};
use crate::settings::Wireframe;
use crate::shaders::{CUBE_SOURCE, create_module};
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

/// The size of the camera uniform: one `mat4x4<f32>`.
const CAMERA_BYTES: u64 = 64;

/// One chunk's cubes on the GPU.
struct ChunkBuffer {
    /// The `SceneChunk::version` these cubes were uploaded for.
    version: u64,
    /// `None` until the chunk has a cube: an empty chunk has no buffer.
    instances: Option<GrowBuffer>,
    /// Cubes to draw; may be less than the buffer holds.
    count: u32,
}

/// What to do with the chunk buffers for a scene, decided before any GPU call.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ChunkPlan {
    /// Indices into the scene's chunks whose geometry must be uploaded: new
    /// origins and changed versions, in scene order.
    pub(crate) upload: Vec<usize>,
    /// Stored origins the scene no longer has (for this kind of geometry), in
    /// origin order.
    pub(crate) free: Vec<[i32; 3]>,
}

/// Compares the scene's chunks whose geometry `wanted` accepts with the stored
/// ones (`version` reads the version a stored value was uploaded for). The
/// cube painter and the mesh painter each call it with their own kind, so a
/// chunk that changes kind is uploaded by one and freed by the other. Pure, so
/// the rule is tested without a GPU.
pub(crate) fn plan_chunks<T>(
    scene: &[SceneChunk<'_>],
    stored: &BTreeMap<[i32; 3], T>,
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
    let mut present: Vec<[i32; 3]> = scene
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

/// The pipelines of one scene shader (cubes or meshes), which differ only in
/// their fragment entry point: all are made together, from one source, so a
/// reload swaps them all or none.
pub(crate) struct Pipelines {
    /// The lit faces (`fs_main`).
    pub(crate) fill: wgpu::RenderPipeline,
    /// The lit faces with the edges of their triangles in black
    /// (`fs_wireframe`), in the same state as `fill`.
    pub(crate) edged: wgpu::RenderPipeline,
}

impl Pipelines {
    /// The pipeline that draws the fill for `wireframe`: switching the setting
    /// builds nothing, it picks.
    pub(crate) fn fill_for(&self, wireframe: Wireframe) -> &wgpu::RenderPipeline {
        match wireframe {
            Wireframe::Off => &self.fill,
            Wireframe::On => &self.edged,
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
    chunks: BTreeMap<[i32; 3], ChunkBuffer>,
}

impl CubePainter {
    /// Builds the pipeline for a target viewed as `color_format` (the sRGB
    /// form the 3D passes draw through).
    pub(crate) fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat) -> Self {
        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hive cube camera"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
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
            bind_group_layouts: &[Some(&camera_layout)],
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

    /// Uploads the camera for a target of `size` pixels (for every scene, with
    /// or without cubes: the lines of the frame read it too), the loose
    /// `cubes`, and the cubes of the `chunks` whose version changed; frees the
    /// buffers of chunks the scene no longer has. What
    /// [`paint`](Self::paint) then draws. Returns how many chunks were
    /// uploaded.
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &SceneCamera,
        cubes: &[CubeInstance],
        chunks: &[SceneChunk<'_>],
        size: (u32, u32),
    ) -> u32 {
        let aspect = size.0 as f32 / size.1 as f32;
        let matrix = view_projection(camera, aspect);
        queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(&matrix.to_cols_array()));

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
        });
        stored.version = chunk.version;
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

    /// Triangles [`paint`](Self::paint) draws: 12 a cube, loose or in a chunk.
    pub(crate) fn triangles(&self) -> u64 {
        let in_chunks: u64 = self
            .chunks
            .values()
            .filter(|chunk| chunk.instances.is_some())
            .map(|chunk| u64::from(chunk.count))
            .sum();
        (u64::from(self.count) + in_chunks) * TRIANGLES_PER_CUBE
    }

    /// Draws what [`prepare`](Self::prepare) uploaded, into a pass that has
    /// the depth attachment: the loose cubes, then the chunks.
    pub(crate) fn paint(&self, pass: &mut wgpu::RenderPass<'_>) {
        let mut bound = false;
        let mut bind = |pass: &mut wgpu::RenderPass<'_>| {
            if !bound {
                pass.set_pipeline(self.pipelines.fill_for(self.wireframe));
                pass.set_bind_group(0, &self.camera_group, &[]);
                bound = true;
            }
        };
        if self.count > 0 {
            bind(pass);
            pass.set_vertex_buffer(0, self.instances.buffer.slice(..));
            pass.draw(0..VERTICES_PER_CUBE, 0..self.count);
        }
        for chunk in self.chunks.values() {
            if let (Some(instances), true) = (&chunk.instances, chunk.count > 0) {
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
    let make =
        |label, fragment| create_pipeline(device, shader, layout, color_format, label, fragment);
    Pipelines {
        fill: make("hive cube", "fs_main"),
        edged: make("hive cube edged", "fs_wireframe"),
    }
}

/// One cube pipeline, whose fragment stage is the entry point `fragment`.
fn create_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
    label: &str,
    fragment: &str,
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
                // `CubeInstance`: center, size, color.
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3,
                    1 => Float32,
                    2 => Float32x4,
                ],
            })],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            // Counter-clockwise front faces, back faces culled: half the
            // fragments of a closed solid, and a camera inside a cube sees
            // none of it.
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: Some(wgpu::Face::Back),
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            // Reverse-Z: nearer is greater.
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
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
    use crate::Scene;
    use crate::test_support::{
        CLEAR_BYTES, assert_all_pixels_near, clear_color, gauge, linear_to_srgb_byte, offscreen,
        origin_camera, read, render_frame, set_wireframe, srgb_to_linear,
    };

    const WIDTH: u32 = 64;
    const HEIGHT: u32 = 64;

    // Copies of the constants of `cube.wgsl`: changing the shader's light for
    // good means changing these (and the reference image) too.
    const SUN: [f32; 3] = [0.3, 1.0, 0.5];
    const AMBIENT: f32 = 0.25;
    const DIFFUSE: f32 = 0.75;

    /// A cube of `size` at `center`, of linear RGB `color` (opaque).
    fn cube(center: [f32; 3], size: f32, color: [f32; 3]) -> CubeInstance {
        CubeInstance {
            center,
            size,
            color: [color[0], color[1], color[2], 1.0],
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
                    camera,
                    cubes,
                    chunks: &[],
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
                camera: origin_camera(),
                cubes: &cubes,
                chunks: &[],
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
                camera: origin_camera(),
                cubes: &cubes,
                chunks: &[],
            },
        );
        assert!(!dark_near(&rgba, diagonal));
        assert_near(pixel_at(&rgba, diagonal), lit, 2);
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

    fn chunk(origin: [i32; 3], version: u64) -> SceneChunk<'static> {
        SceneChunk {
            origin,
            size: 32,
            version,
            geometry: ChunkGeometry::Cubes(&[]),
        }
    }

    fn mesh_chunk(origin: [i32; 3], version: u64) -> SceneChunk<'static> {
        static EMPTY: ChunkMesh = ChunkMesh {
            vertices: Vec::new(),
            indices: Vec::new(),
        };
        SceneChunk {
            origin,
            size: 32,
            version,
            geometry: ChunkGeometry::Mesh(&EMPTY),
        }
    }

    fn stored(chunks: &[([i32; 3], u64)]) -> BTreeMap<[i32; 3], u64> {
        chunks.iter().copied().collect()
    }

    fn plan(scene: &[SceneChunk<'_>], stored: &BTreeMap<[i32; 3], u64>) -> ChunkPlan {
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
            origin: [0, 0, -32],
            size: 32,
            version,
            geometry: ChunkGeometry::Cubes(cubes),
        }
    }

    /// The pixel of `WIDTH`x`HEIGHT` where `view_projection` puts `point`
    /// seen by `origin_camera`.
    fn pixel_of(point: [f32; 3]) -> (u32, u32) {
        let matrix = view_projection(&origin_camera(), WIDTH as f32 / HEIGHT as f32);
        let clip = matrix * Vec3::from(point).extend(1.0);
        let ndc = clip.truncate() / clip.w;
        let x = (ndc.x * 0.5 + 0.5) * WIDTH as f32;
        let y = (0.5 - ndc.y * 0.5) * HEIGHT as f32;
        (x as u32, y as u32)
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
                camera: origin_camera(),
                cubes: &[],
                chunks,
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
                    camera: origin_camera(),
                    cubes: &far,
                    chunks: &chunks,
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
                    camera: origin_camera(),
                    cubes: &[],
                    chunks: &[],
                },
                None,
                &mut metrics,
            )
            .expect("render");
        metrics.end_frame(Instant::now());
        assert!(metrics.timing(RENDER_SCENE).is_some());
    }
}
