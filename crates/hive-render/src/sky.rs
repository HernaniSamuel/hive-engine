//! The sky: one triangle over the whole target, drawn after the fill of the
//! blocks and only where no block is (`sky.wgsl`).
//!
//! It is part of the scene pass, not a pass of its own, which would have to
//! keep the depth buffer between passes. Its cost is that of the pixels no
//! block covers.
//!
//! The clouds' pattern is placed here: the camera and the wind's drift are
//! taken modulo the noise's period in `f64`, so that the shader's `f32` keeps
//! its precision far from the origin and after hours of wind.

use bytemuck::{Pod, Zeroable};
use glam::Vec3;

use crate::depth::DEPTH_FORMAT;
use crate::scene::{Scene, SceneCamera, SceneSky, pixel_size, sanitised_camera};
use crate::shaders::{SKY_SOURCE, create_module};

/// The period of the clouds' noise, in cells: `NOISE_PERIOD` in `sky.wgsl`.
const NOISE_PERIOD: f64 = 256.0;

/// The cells of the clouds' pattern over the point of the world at `x`, `z`:
/// the position over `size`, less `drift`, modulo [`NOISE_PERIOD`]. All finite,
/// `size` over 0. Each of the two is reduced before they are subtracted, so
/// that a large one does not take the other's precision. The result is in
/// 0..=256 (256 where rounding reaches the period, which is the same as 0).
fn cloud_origin(x: f32, z: f32, size: f32, drift: [f64; 2]) -> [f32; 2] {
    let reduce = |n: f64| n.rem_euclid(NOISE_PERIOD);
    let cells = |position: f32, drift: f64| {
        let position = reduce(f64::from(position) / f64::from(size));
        reduce(position - reduce(drift)) as f32
    };
    [cells(x, drift[0]), cells(z, drift[1])]
}

/// The sky's uniform, `Sky` in `sky.wgsl`: nine `vec4<f32>`, what each holds
/// told there.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct SkyUniform {
    forward: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    clear: [f32; 4],
    horizon: [f32; 4],
    zenith: [f32; 4],
    body: [f32; 4],
    body_color: [f32; 4],
    clouds: [f32; 4],
}

impl SkyUniform {
    /// The uniform of `sky`, already sanitised, seen by `camera` on a target of
    /// `size` pixels and mixed over `clear`.
    fn new(sky: &SceneSky, camera: &SceneCamera, clear: [f32; 3], size: (u32, u32)) -> Self {
        let camera = sanitised_camera(camera);
        let half_height = (camera.fov_y / 2.0).tan();
        let half_width = half_height * size.0 as f32 / size.1 as f32;
        let axis = |local: Vec3, scale: f32, w: f32| {
            let [x, y, z] = (camera.rotation * local * scale).to_array();
            [x, y, z, w]
        };
        let with = |[x, y, z]: [f32; 3], w: f32| [x, y, z, w];
        // A clear color that is not finite would reach the sky through the mix
        // even where the sky covers it wholly.
        let clear = clear.map(|c| if c.is_finite() { c } else { 0.0 });
        let clouds = &sky.clouds;
        let [x, y, z] = camera.position.to_array();
        let origin = cloud_origin(x, z, clouds.size, clouds.drift);
        let height = (clouds.height - y) / clouds.size;
        Self {
            forward: axis(Vec3::NEG_Z, 1.0, pixel_size(camera.fov_y, size.1)),
            right: axis(Vec3::X, half_width, 0.0),
            up: axis(Vec3::Y, half_height, 0.0),
            clear: with(clear, sky.amount),
            horizon: with(sky.horizon, sky.body.bend),
            zenith: with(sky.zenith, clouds.brightness),
            body: with(sky.body.direction, sky.body.radius),
            body_color: with(sky.body.color, sky.body.hole),
            clouds: [origin[0], origin[1], height, clouds.cover],
        }
    }
}

/// The sky shader's state on one device: the pipeline, its uniform and whether
/// the last scene had a sky.
pub(crate) struct SkyPainter {
    pipeline: wgpu::RenderPipeline,
    /// Kept so a reloaded shader gets a pipeline of the same shape.
    layout: wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
    uniform: wgpu::Buffer,
    group: wgpu::BindGroup,
    visible: bool,
}

impl SkyPainter {
    /// Builds the pipeline for a target viewed as `color_format`.
    pub(crate) fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat) -> Self {
        let group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hive sky"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(size_of::<SkyUniform>() as u64),
                },
                count: None,
            }],
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hive sky uniform"),
            size: size_of::<SkyUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hive sky"),
            layout: &group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hive sky"),
            bind_group_layouts: &[Some(&group_layout)],
            immediate_size: 0,
        });
        let pipeline = create_pipeline(
            device,
            &create_module(device, "hive sky", SKY_SOURCE),
            &layout,
            color_format,
        );
        Self {
            pipeline,
            layout,
            color_format,
            uniform,
            group,
            visible: false,
        }
    }

    /// A module for the sky shader `source` and a pipeline with it, with the
    /// layout and target format of the one in use. Errors in `source` go to the
    /// device's error scope, not to the caller: build it inside one
    /// (`shaders::checked`).
    pub(crate) fn build_pipeline(
        &self,
        device: &wgpu::Device,
        source: &str,
    ) -> (wgpu::ShaderModule, wgpu::RenderPipeline) {
        let module = create_module(device, "hive sky", source);
        let pipeline = create_pipeline(device, &module, &self.layout, self.color_format);
        (module, pipeline)
    }

    /// Draws with `pipeline` from now on (one made by
    /// [`build_pipeline`](Self::build_pipeline) that had no error).
    pub(crate) fn set_pipeline(&mut self, pipeline: wgpu::RenderPipeline) {
        self.pipeline = pipeline;
    }

    /// Uploads the sky of `scene` for a target of `size` pixels, or remembers
    /// that there is none. What [`paint`](Self::paint) then draws.
    pub(crate) fn prepare(&mut self, queue: &wgpu::Queue, scene: &Scene<'_>, size: (u32, u32)) {
        let sky = scene.sky.and_then(SceneSky::sanitised);
        self.visible = sky.is_some();
        if let Some(sky) = sky {
            let uniform = SkyUniform::new(&sky, &scene.camera, scene.clear, size);
            queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
        }
    }

    /// Draws what [`prepare`](Self::prepare) uploaded, into the scene pass,
    /// which must already hold the depth of every block.
    pub(crate) fn paint(&self, pass: &mut wgpu::RenderPass<'_>) {
        if !self.visible {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// The sky pipeline for a target viewed as `color_format`.
fn create_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("hive sky"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        // The triangle is at infinity, depth 0: it passes where the depth is
        // still the cleared one, and fails where a block is nearer.
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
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
    use super::*;

    /// 2^40 blocks, which an `f32` holds exactly.
    const FAR: f32 = 1_099_511_627_776.0;

    fn assert_cells(got: [f32; 2], want: [f32; 2]) {
        for (got, want) in got.into_iter().zip(want) {
            assert!((got - want).abs() < 1e-3, "{got} {want}");
        }
    }

    #[test]
    fn the_clouds_origin_is_reduced_modulo_the_period() {
        // 1000 / 100 = 10 cells, and -300 / 100 = -3 cells, less the drift.
        assert_cells(
            cloud_origin(1000.0, -300.0, 100.0, [2.5, -1.0]),
            [7.5, 254.0],
        );
        assert_cells(cloud_origin(0.0, 0.0, 400.0, [256.0, -512.0]), [0.0; 2]);
    }

    #[test]
    fn the_clouds_origin_is_right_far_from_the_worlds_origin_and_after_a_long_drift() {
        // 2^40 = 24576 modulo 256 * 400, and 24576 / 400 = 61.44.
        assert_cells(cloud_origin(FAR, -FAR, 400.0, [0.0; 2]), [61.44, 194.56]);
        // 2^40 cells are whole periods: only the quarter and the position stay.
        let drift = f64::from(FAR) + 0.25;
        assert_cells(
            cloud_origin(100.0, FAR, 400.0, [drift, -drift]),
            [0.0, 61.69],
        );
    }
}
