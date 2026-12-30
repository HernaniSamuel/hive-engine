//! The sky: one triangle over the whole target, drawn after the fill of the
//! blocks and only where no block is (`sky.wgsl`).
//!
//! It is part of the scene pass, not a pass of its own, which would have to
//! keep the depth buffer between passes. Its cost is that of the pixels no
//! block covers.

use bytemuck::{Pod, Zeroable};
use glam::Vec3;

use crate::depth::DEPTH_FORMAT;
use crate::scene::{Scene, SceneCamera, SceneSky, pixel_size, sanitised_camera};
use crate::shaders::{SKY_SOURCE, create_module};

/// The sky's uniform, `Sky` in `sky.wgsl`: eight `vec4<f32>`, what each holds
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
        Self {
            forward: axis(Vec3::NEG_Z, 1.0, pixel_size(camera.fov_y, size.1)),
            right: axis(Vec3::X, half_width, 0.0),
            up: axis(Vec3::Y, half_height, 0.0),
            clear: with(clear, sky.amount),
            horizon: with(sky.horizon, sky.body.bend),
            zenith: with(sky.zenith, 0.0),
            body: with(sky.body.direction, sky.body.radius),
            body_color: with(sky.body.color, sky.body.hole),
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
