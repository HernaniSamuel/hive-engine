//! The cube pipeline: instanced, lit, depth-tested cubes.
//!
//! One painter per device, built by one constructor for both
//! [`Renderer`](crate::Renderer) and [`Offscreen`](crate::Offscreen), so they
//! cannot draw differently. The shader is `cube.wgsl`.

use crate::depth::DEPTH_FORMAT;
use crate::scene::{CubeInstance, SceneCamera, view_projection};
use crate::shaders::{CUBE_SOURCE, create_module};
use crate::ui::GrowBuffer;

/// Vertices of a cube: six faces of two triangles, generated in the shader
/// from `vertex_index` (there is no vertex buffer).
const VERTICES_PER_CUBE: u32 = 36;

/// How many cubes the instance buffer holds before it first grows (a power of
/// two, since it grows to powers of two). A few, so the sandbox's one cube and
/// the tests never reallocate.
const INITIAL_CUBES: u64 = 64;

/// The size of the camera uniform: one `mat4x4<f32>`.
const CAMERA_BYTES: u64 = 64;

/// The cube shader's state on one device: pipeline, the camera uniform and the
/// instance buffer.
pub(crate) struct CubePainter {
    pipeline: wgpu::RenderPipeline,
    /// Kept so a reloaded shader gets a pipeline of the same shape.
    layout: wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
    camera: wgpu::Buffer,
    camera_group: wgpu::BindGroup,
    instances: GrowBuffer,
    /// Cubes in the instance buffer, set by `prepare` and read by `paint`.
    count: u32,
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
        let pipeline = create_pipeline(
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
            pipeline,
            layout,
            color_format,
            camera,
            camera_group,
            instances,
            count: 0,
        }
    }

    /// A module for the cube shader `source` and a pipeline with it, with the
    /// layout and target format of the one in use. Errors in `source` go to
    /// the device's error scope, not to the caller: build it inside one
    /// (`shaders::checked`).
    pub(crate) fn build_pipeline(
        &self,
        device: &wgpu::Device,
        source: &str,
    ) -> (wgpu::ShaderModule, wgpu::RenderPipeline) {
        let module = create_module(device, "hive cube", source);
        let pipeline = create_pipeline(device, &module, &self.layout, self.color_format);
        (module, pipeline)
    }

    /// Draws with `pipeline` from now on (one made by
    /// [`build_pipeline`](Self::build_pipeline) that had no error).
    pub(crate) fn set_pipeline(&mut self, pipeline: wgpu::RenderPipeline) {
        self.pipeline = pipeline;
    }

    /// Uploads the camera for a target of `size` pixels and the `cubes`; what
    /// [`paint`](Self::paint) then draws. Nothing is uploaded for no cubes.
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &SceneCamera,
        cubes: &[CubeInstance],
        size: (u32, u32),
    ) {
        self.count = 0;
        if cubes.is_empty() {
            return;
        }
        let aspect = size.0 as f32 / size.1 as f32;
        let matrix = view_projection(camera, aspect);
        queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(&matrix.to_cols_array()));

        let bytes: &[u8] = bytemuck::cast_slice(cubes);
        self.instances.reserve(device, bytes.len() as u64);
        queue.write_buffer(&self.instances.buffer, 0, bytes);
        // A scene with more than `u32::MAX` cubes would need 128 GiB of them;
        // the draw call counts instances in a `u32`.
        self.count = u32::try_from(cubes.len()).unwrap_or(u32::MAX);
    }

    /// Draws what [`prepare`](Self::prepare) uploaded, into a pass that has
    /// the depth attachment.
    pub(crate) fn paint(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.count == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.camera_group, &[]);
        pass.set_vertex_buffer(0, self.instances.buffer.slice(..));
        pass.draw(0..VERTICES_PER_CUBE, 0..self.count);
    }
}

/// The cube pipeline for a target viewed as `color_format`.
fn create_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("hive cube"),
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
            entry_point: Some("fs_main"),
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

    use super::*;
    use crate::Scene;
    use crate::test_support::{
        CLEAR_BYTES, assert_all_pixels_near, clear_color, linear_to_srgb_byte, offscreen,
        origin_camera, read, srgb_to_linear,
    };

    const WIDTH: u32 = 64;
    const HEIGHT: u32 = 64;

    // Copies of the constants of `cube.wgsl`: changing the shader's light for
    // good means changing these (and the reference image) too.
    const SUN: [f32; 3] = [0.3, 1.0, 0.5];
    const AMBIENT: f32 = 0.25;
    const DIFFUSE: f32 = 0.75;

    /// A cube of `size` at `center`, sRGB grey `grey`.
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
                },
                None,
                &mut metrics,
            )
            .expect("render");
        metrics.end_frame(Instant::now());
        assert!(metrics.timing(RENDER_SCENE).is_some());
    }
}
