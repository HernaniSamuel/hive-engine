//! The crosshair: a plus in the middle of the target with a dark edge, drawn
//! last in the scene pass.
//!
//! [`rects`] gives its rectangles in whole pixels from the target's size; the
//! painter turns them into clip space and draws them with `crosshair.wgsl`.

use bytemuck::{Pod, Zeroable};

use crate::depth::DEPTH_FORMAT;
use crate::shaders::{CROSSHAIR_SOURCE, create_module};

/// The height, in pixels, per pixel of thickness: 2 px at 1080p.
const HEIGHT_PER_THICKNESS_PIXEL: i32 = 540;

/// The height, in pixels, per pixel of length: 20 px at 1080p.
const HEIGHT_PER_LENGTH_PIXEL: i32 = 54;

/// The shortest bar, in thicknesses, so that a small target still shows a plus
/// and not a dot.
const MIN_LENGTH_IN_THICKNESSES: i32 = 5;

/// The width, in pixels, of the dark edge around the crosshair.
const EDGE_WIDTH: i32 = 1;

/// Vertices of the four rectangles: two triangles each.
const VERTICES: usize = 4 * 6;

/// A rectangle of whole pixels: columns `x0..x1` and rows `y0..y1`, rows from
/// the top. It may reach outside a target smaller than the crosshair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PixelRect {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl PixelRect {
    /// The rectangle of `width` by `height` in the middle of a target of
    /// `target` pixels. Each side must have the parity of the target's, so
    /// that the margins are equal.
    fn centred(target: (i32, i32), width: i32, height: i32) -> Self {
        let x0 = (target.0 - width) / 2;
        let y0 = (target.1 - height) / 2;
        Self {
            x0,
            y0,
            x1: x0 + width,
            y1: y0 + height,
        }
    }

    /// This rectangle with `by` pixels added on every side.
    fn grown(self, by: i32) -> Self {
        Self {
            x0: self.x0 - by,
            y0: self.y0 - by,
            x1: self.x1 + by,
            y1: self.y1 + by,
        }
    }
}

/// The crosshair's rectangles for a target of `size` pixels, in the order they
/// are drawn: the dark ones (the two bars grown by the edge), then the
/// horizontal and the vertical bar.
///
/// For a height `h`, the thickness is `t = max(1, round(h / 540))` and the
/// length `max(5 t, round(h / 54))`; each is made 1 px larger where its parity
/// differs from that of the target's side it is centred on, so that the bars
/// fall on whole pixels and are exactly in the middle.
pub(crate) fn rects(size: (u32, u32)) -> [PixelRect; 4] {
    // A texture side is at most a few thousand pixels, far inside `i32`.
    let target = (size.0 as i32, size.1 as i32);
    let rounded = |divisor: i32| (target.1 + divisor / 2) / divisor;
    let thickness = rounded(HEIGHT_PER_THICKNESS_PIXEL).max(1);
    let length = rounded(HEIGHT_PER_LENGTH_PIXEL).max(MIN_LENGTH_IN_THICKNESSES * thickness);
    let matching = |length: i32, side: i32| length + ((length ^ side) & 1);
    let horizontal = PixelRect::centred(
        target,
        matching(length, target.0),
        matching(thickness, target.1),
    );
    let vertical = PixelRect::centred(
        target,
        matching(thickness, target.0),
        matching(length, target.1),
    );
    [
        horizontal.grown(EDGE_WIDTH),
        vertical.grown(EDGE_WIDTH),
        horizontal,
        vertical,
    ]
}

/// One corner: a clip-space position and the crosshair's color, linear RGB.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct Vertex {
    position: [f32; 2],
    color: [f32; 3],
}

/// The two triangles of each of [`rects`], in clip space.
fn vertices(size: (u32, u32), color: [f32; 3]) -> [Vertex; VERTICES] {
    let corner = |x: i32, y: i32| Vertex {
        position: [
            x as f32 / size.0 as f32 * 2.0 - 1.0,
            1.0 - y as f32 / size.1 as f32 * 2.0,
        ],
        color,
    };
    let mut out = [Vertex::zeroed(); VERTICES];
    for (quad, r) in out.chunks_exact_mut(6).zip(rects(size)) {
        let [a, b, c, d] = [
            corner(r.x0, r.y0),
            corner(r.x1, r.y0),
            corner(r.x1, r.y1),
            corner(r.x0, r.y1),
        ];
        quad.copy_from_slice(&[a, b, c, a, c, d]);
    }
    out
}

/// The crosshair shader's state on one device: the pipeline, the vertex buffer
/// and whether the last scene asked for a crosshair.
pub(crate) struct CrosshairPainter {
    pipeline: wgpu::RenderPipeline,
    /// Kept so a reloaded shader gets a pipeline of the same shape.
    layout: wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
    vertices: wgpu::Buffer,
    visible: bool,
}

impl CrosshairPainter {
    /// Builds the pipeline for a target viewed as `color_format`.
    pub(crate) fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat) -> Self {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hive crosshair"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let pipeline = create_pipeline(
            device,
            &create_module(device, "hive crosshair", CROSSHAIR_SOURCE),
            &layout,
            color_format,
        );
        let vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hive crosshair vertices"),
            size: (VERTICES * size_of::<Vertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            layout,
            color_format,
            vertices,
            visible: false,
        }
    }

    /// A module for the crosshair shader `source` and a pipeline with it, with
    /// the layout and target format of the one in use. Errors in `source` go to
    /// the device's error scope, not to the caller: build it inside one
    /// (`shaders::checked`).
    pub(crate) fn build_pipeline(
        &self,
        device: &wgpu::Device,
        source: &str,
    ) -> (wgpu::ShaderModule, wgpu::RenderPipeline) {
        let module = create_module(device, "hive crosshair", source);
        let pipeline = create_pipeline(device, &module, &self.layout, self.color_format);
        (module, pipeline)
    }

    /// Draws with `pipeline` from now on (one made by
    /// [`build_pipeline`](Self::build_pipeline) that had no error).
    pub(crate) fn set_pipeline(&mut self, pipeline: wgpu::RenderPipeline) {
        self.pipeline = pipeline;
    }

    /// Uploads the crosshair of `color` for a target of `size` pixels, or
    /// remembers that there is none. What [`paint`](Self::paint) then draws.
    pub(crate) fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        color: Option<[f32; 3]>,
        size: (u32, u32),
    ) {
        self.visible = color.is_some();
        if let Some(color) = color {
            queue.write_buffer(
                &self.vertices,
                0,
                bytemuck::cast_slice(&vertices(size, color)),
            );
        }
    }

    /// Draws what [`prepare`](Self::prepare) uploaded, into the scene pass.
    pub(crate) fn paint(&self, pass: &mut wgpu::RenderPass<'_>) {
        if !self.visible {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.draw(0..VERTICES as u32, 0..1);
    }
}

/// The crosshair pipeline for a target viewed as `color_format`.
fn create_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("hive crosshair"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x3],
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        // The scene pass has a depth buffer; the crosshair is over all of it.
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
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
    use hive_diagnostics::Metrics;

    use super::*;
    use crate::test_support::{
        CLEAR_BYTES, clear_color, linear_to_srgb_byte, offscreen, origin_camera, read,
    };
    use crate::{CubeInstance, Offscreen, Scene};

    /// A copy of `EDGE_COLOR` in `crosshair.wgsl`.
    const EDGE: f32 = 0.01;

    const WHITE: [u8; 4] = [255; 4];

    /// Every rectangle is as far from the left side as from the right, and from
    /// the top as from the bottom.
    fn assert_centred(size: (u32, u32)) {
        for r in rects(size) {
            assert_eq!(r.x0 + r.x1, size.0 as i32, "{size:?}: {r:?}");
            assert_eq!(r.y0 + r.y1, size.1 as i32, "{size:?}: {r:?}");
        }
    }

    fn sides(r: PixelRect) -> (i32, i32) {
        (r.x1 - r.x0, r.y1 - r.y0)
    }

    #[test]
    fn at_1080p_the_bars_are_2_by_20_pixels_with_a_1_pixel_edge() {
        let [edge_h, edge_v, h, v] = rects((1920, 1080));
        assert_eq!(sides(h), (20, 2));
        assert_eq!(sides(v), (2, 20));
        assert_eq!(sides(edge_h), (22, 4));
        assert_eq!(sides(edge_v), (4, 22));
        assert_eq!(edge_h, h.grown(1));
        assert_eq!(edge_v, v.grown(1));
        assert_centred((1920, 1080));
    }

    #[test]
    fn odd_sides_get_odd_bars_so_they_stay_centred() {
        let [_, _, h, v] = rects((1919, 1079));
        assert_eq!(sides(h), (21, 3));
        assert_eq!(sides(v), (3, 21));
        assert_centred((1919, 1079));
        // One side even and one odd: each dimension follows its own side.
        let [_, _, h, v] = rects((1920, 1079));
        assert_eq!(sides(h), (20, 3));
        assert_eq!(sides(v), (2, 21));
        assert_centred((1920, 1079));
    }

    #[test]
    fn a_small_target_keeps_a_length_of_five_thicknesses() {
        // h / 54 rounds to 3, under 5 thicknesses of 1.
        let [_, _, h, v] = rects((320, 180));
        assert_eq!(sides(h), (6, 2));
        assert_eq!(sides(v), (2, 6));
        for size in [(320, 180), (1, 1), (1, 2), (2, 1), (7, 3), (64, 64)] {
            assert_centred(size);
        }
    }

    #[test]
    fn a_large_target_has_thicker_and_longer_bars() {
        let [_, _, h, _] = rects((3840, 2160));
        assert_eq!(sides(h), (40, 4));
    }

    fn scene(cubes: &[CubeInstance], crosshair: Option<[f32; 3]>) -> Scene<'_> {
        Scene {
            clear: clear_color(),
            light: crate::SceneLight::default(),
            sky: None,
            camera: origin_camera(),
            cubes,
            chunks: &[],
            boxes: &[],
            crosshair,
        }
    }

    fn draw(target: &mut Offscreen, scene: &Scene<'_>) -> Vec<u8> {
        target
            .render(scene, None, &mut Metrics::new())
            .expect("render");
        read(target)
    }

    #[test]
    fn exactly_the_crosshairs_pixels_are_drawn_over_the_cubes() {
        for size in [(64_u32, 64_u32), (63, 65)] {
            let mut target = offscreen(size.0, size.1);
            // A cube that covers the middle, which the crosshair must cover.
            let cubes = [CubeInstance {
                center: [0.0, 0.0, -3.0],
                size: 1.0,
                color: [0.5, 0.0, 0.0],
                textures: [hive_mesh::NO_TEXTURE; 6],
            }];
            let without = draw(&mut target, &scene(&cubes, None));
            let with = draw(&mut target, &scene(&cubes, Some([1.0; 3])));
            let [edge_h, edge_v, h, v] = rects(size);
            let inside = |r: PixelRect, x: i32, y: i32| {
                (r.x0..r.x1).contains(&x) && (r.y0..r.y1).contains(&y)
            };
            let edge = linear_to_srgb_byte(EDGE);
            let pixels = with.chunks_exact(4).zip(without.chunks_exact(4));
            for (i, (got, before)) in pixels.enumerate() {
                let (x, y) = ((i as u32 % size.0) as i32, (i as u32 / size.0) as i32);
                if inside(h, x, y) || inside(v, x, y) {
                    assert_eq!(got, WHITE, "{size:?} at {x}, {y}");
                } else if inside(edge_h, x, y) || inside(edge_v, x, y) {
                    assert!(
                        got[..3].iter().all(|c| c.abs_diff(edge) <= 1),
                        "{size:?} at {x}, {y}: {got:?}"
                    );
                } else {
                    assert_eq!(got, before, "{size:?} at {x}, {y}");
                }
            }
            // The corner is still the clear color: nothing spread.
            assert_eq!(&with[..4], &CLEAR_BYTES);
        }
    }

    #[test]
    fn a_reloaded_source_changes_the_edge_and_a_bad_one_is_refused() {
        let mut target = offscreen(64, 64);
        let scene = scene(&[], Some([1.0; 3]));
        let before = draw(&mut target, &scene);

        let broken = CROSSHAIR_SOURCE.replace("fn fs_main", "fn fragment_main");
        assert_ne!(broken, CROSSHAIR_SOURCE, "the shader's text changed");
        pollster::block_on(target.reload_shader("crosshair", &broken)).expect_err("no fs_main");
        assert_eq!(draw(&mut target, &scene), before);

        let red_edge =
            CROSSHAIR_SOURCE.replace("vec3<f32>(0.01, 0.01, 0.01)", "vec3<f32>(1.0, 0.0, 0.0)");
        assert_ne!(red_edge, CROSSHAIR_SOURCE, "the shader's text changed");
        pollster::block_on(target.reload_shader("crosshair", &red_edge)).expect("valid source");
        let after = draw(&mut target, &scene);
        let red = |rgba: &[u8]| {
            rgba.chunks_exact(4)
                .filter(|p| **p == [255, 0, 0, 255])
                .count()
        };
        assert_eq!(red(&before), 0);
        assert!(red(&after) > 0, "the edge is not red");
    }
}
