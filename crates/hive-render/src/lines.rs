//! The line pipelines: the edges of the scene's boxes, hidden where something
//! is in front of them, and the borders of its chunks, drawn over everything.
//!
//! One painter per device, built by one constructor for both
//! [`Renderer`](crate::Renderer) and [`Offscreen`](crate::Offscreen), like the
//! cube painter whose camera uniform it reads. The shader is `lines.wgsl`.

use bytemuck::{Pod, Zeroable};

use crate::depth::DEPTH_FORMAT;
use crate::scene::{SceneBox, SceneChunk};
use crate::shaders::{LINES_SOURCE, create_module};
use crate::ui::GrowBuffer;

/// Vertices of a box's outline: 12 edges of two vertices.
const VERTICES_PER_BOX: usize = 24;

/// Bytes of one vertex of a chunk border: a world-space `[f32; 3]`.
const VERTEX_BYTES: u64 = size_of::<[f32; 3]>() as u64;

/// One vertex of a box's outline: a world-space position and the box's color,
/// linear RGB.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct BoxVertex {
    position: [f32; 3],
    color: [f32; 3],
}

/// Bytes of one [`BoxVertex`].
const BOX_VERTEX_BYTES: u64 = size_of::<BoxVertex>() as u64;

/// How many boxes a vertex buffer holds before it first grows (a power of
/// two, since it grows to powers of two): a few more than the sandbox's one
/// chunk, so a small scene never reallocates.
const INITIAL_BOXES: u64 = 16;

/// The 24 vertices of the twelve edges of the cube of `size` blocks whose
/// minimum corner is `origin`, two a line (`LineList`).
///
/// The corners are computed in `f32` from the integers, so they are exact to
/// 2^24 (a block beyond that is rounded: ADR 0010 leaves rendering that
/// far from the origin to a later ADR). The edges come grouped by axis: first
/// the four along x, then y, then z.
pub(crate) fn box_edges(origin: [i64; 3], size: u32) -> [[f32; 3]; VERTICES_PER_BOX] {
    let min = origin.map(|c| c as f32);
    let max = [
        min[0] + size as f32,
        min[1] + size as f32,
        min[2] + size as f32,
    ];
    edges_between(min, max)
}

/// The 24 vertices of the twelve edges of the box from `min` to `max`, two a
/// line, grouped as [`box_edges`] says.
fn edges_between(min: [f32; 3], max: [f32; 3]) -> [[f32; 3]; VERTICES_PER_BOX] {
    // Corner `bits` has the maximum on axis `a` when bit `a` of `bits` is set.
    let corner = |bits: usize| {
        [0, 1, 2].map(|axis| {
            if (bits >> axis) & 1 == 1 {
                max[axis]
            } else {
                min[axis]
            }
        })
    };
    let mut edges = [[0.0; 3]; VERTICES_PER_BOX];
    let mut next = 0;
    for axis in 0..3 {
        for bits in 0..8usize {
            // Each edge once: from its corner with the minimum on its axis.
            if (bits >> axis) & 1 == 0 {
                edges[next] = corner(bits);
                edges[next + 1] = corner(bits | (1 << axis));
                next += 2;
            }
        }
    }
    edges
}

/// The line shader's two pipelines, built from one module and swapped
/// together.
pub(crate) struct LinePipelines {
    /// The chunk borders: no depth test.
    borders: wgpu::RenderPipeline,
    /// The scene's boxes: tested against the depth, without writing it.
    boxes: wgpu::RenderPipeline,
}

/// The line shader's state on one device: the pipelines, the vertex buffers of
/// the last scene's borders and boxes, and whether the borders are drawn.
pub(crate) struct LinePainter {
    pipelines: LinePipelines,
    /// Kept so a reloaded shader gets pipelines of the same shape.
    layout: wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
    border_vertices: GrowBuffer,
    /// The border vertices of the scene being prepared, kept between frames so
    /// a frame allocates only when the scene has more chunks than ever before.
    border_scratch: Vec<[f32; 3]>,
    /// Border vertices in the buffer, set by `prepare`.
    border_count: u32,
    box_vertices: GrowBuffer,
    /// As `border_scratch`, for the boxes.
    box_scratch: Vec<BoxVertex>,
    /// As `border_count`, for the boxes.
    box_count: u32,
    borders_enabled: bool,
}

impl LinePainter {
    /// Builds the pipelines for a target viewed as `color_format`, reading the
    /// camera through `camera_layout` (the cube painter's), with the borders
    /// on or off as `borders_enabled`.
    pub(crate) fn new(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        camera_layout: &wgpu::BindGroupLayout,
        borders_enabled: bool,
    ) -> Self {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hive lines"),
            bind_group_layouts: &[Some(camera_layout)],
            immediate_size: 0,
        });
        let pipelines = create_pipelines(
            device,
            &create_module(device, "hive lines", LINES_SOURCE),
            &layout,
            color_format,
        );
        let border_vertices = GrowBuffer::new(
            device,
            "hive chunk border vertices",
            wgpu::BufferUsages::VERTEX,
            INITIAL_BOXES * VERTICES_PER_BOX as u64 * VERTEX_BYTES,
        );
        let box_vertices = GrowBuffer::new(
            device,
            "hive box vertices",
            wgpu::BufferUsages::VERTEX,
            INITIAL_BOXES * VERTICES_PER_BOX as u64 * BOX_VERTEX_BYTES,
        );
        Self {
            pipelines,
            layout,
            color_format,
            border_vertices,
            border_scratch: Vec::new(),
            border_count: 0,
            box_vertices,
            box_scratch: Vec::new(),
            box_count: 0,
            borders_enabled,
        }
    }

    /// Whether [`paint_borders`](Self::paint_borders) draws from the next
    /// [`prepare`](Self::prepare) on.
    pub(crate) fn set_borders_enabled(&mut self, enabled: bool) {
        self.borders_enabled = enabled;
    }

    /// A module for the line shader `source` and both pipelines with it, with
    /// the layout and target format of those in use. Errors in `source` go to
    /// the device's error scope, not to the caller: build them inside one
    /// (`shaders::checked`).
    pub(crate) fn build_pipelines(
        &self,
        device: &wgpu::Device,
        source: &str,
    ) -> (wgpu::ShaderModule, LinePipelines) {
        let module = create_module(device, "hive lines", source);
        let pipelines = create_pipelines(device, &module, &self.layout, self.color_format);
        (module, pipelines)
    }

    /// Draws with `pipelines` from now on (made by
    /// [`build_pipelines`](Self::build_pipelines) with no error).
    pub(crate) fn set_pipelines(&mut self, pipelines: LinePipelines) {
        self.pipelines = pipelines;
    }

    /// Uploads the borders of `chunks` (when they are on) and the outlines of
    /// `boxes`, every frame (288 bytes a chunk and 576 a box: cheaper than
    /// finding out what changed), for the `paint_*` methods to draw.
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        chunks: &[SceneChunk<'_>],
        boxes: &[SceneBox],
    ) {
        self.border_scratch.clear();
        if self.borders_enabled {
            for chunk in chunks {
                self.border_scratch
                    .extend(box_edges(chunk.origin, chunk.size));
            }
        }
        self.border_count = upload(
            device,
            queue,
            &mut self.border_vertices,
            &self.border_scratch,
        );
        self.box_scratch.clear();
        for scene_box in boxes {
            let color = scene_box.color;
            self.box_scratch.extend(
                edges_between(scene_box.min, scene_box.max)
                    .map(|position| BoxVertex { position, color }),
            );
        }
        self.box_count = upload(device, queue, &mut self.box_vertices, &self.box_scratch);
    }

    /// Draws the outlines of the boxes [`prepare`](Self::prepare) uploaded,
    /// into the scene pass after everything that writes depth, reading the
    /// camera from `camera`.
    pub(crate) fn paint_boxes(&self, pass: &mut wgpu::RenderPass<'_>, camera: &wgpu::BindGroup) {
        draw_lines(
            pass,
            &self.pipelines.boxes,
            camera,
            &self.box_vertices,
            self.box_count,
        );
    }

    /// Draws the chunk borders [`prepare`](Self::prepare) uploaded, into the
    /// scene pass, reading the camera from `camera`.
    pub(crate) fn paint_borders(&self, pass: &mut wgpu::RenderPass<'_>, camera: &wgpu::BindGroup) {
        draw_lines(
            pass,
            &self.pipelines.borders,
            camera,
            &self.border_vertices,
            self.border_count,
        );
    }
}

/// Writes `vertices` into `buffer`, growing it if needed, and returns how many
/// they are. Writes nothing when there are none.
fn upload<V: Pod>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    buffer: &mut GrowBuffer,
    vertices: &[V],
) -> u32 {
    if !vertices.is_empty() {
        let bytes: &[u8] = bytemuck::cast_slice(vertices);
        buffer.reserve(device, bytes.len() as u64);
        queue.write_buffer(&buffer.buffer, 0, bytes);
    }
    u32::try_from(vertices.len()).unwrap_or(u32::MAX)
}

/// Draws the first `count` vertices of `vertices` with `pipeline`; nothing
/// when there are none.
fn draw_lines(
    pass: &mut wgpu::RenderPass<'_>,
    pipeline: &wgpu::RenderPipeline,
    camera: &wgpu::BindGroup,
    vertices: &GrowBuffer,
    count: u32,
) {
    if count == 0 {
        return;
    }
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, camera, &[]);
    pass.set_vertex_buffer(0, vertices.buffer.slice(..));
    pass.draw(0..count, 0..1);
}

/// Both line pipelines for a target viewed as `color_format`.
fn create_pipelines(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
) -> LinePipelines {
    let pipeline = |label, vertex, fragment, buffer: wgpu::VertexBufferLayout<'_>, compare| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(vertex),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(buffer)],
            },
            primitive: wgpu::PrimitiveState {
                // 1 px lines: wgpu has no line width, and the web has none.
                topology: wgpu::PrimitiveTopology::LineList,
                ..wgpu::PrimitiveState::default()
            },
            // Neither writes depth: nothing after them tests against a line.
            // No bias: WebGPU allows none on lines.
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(compare),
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
    };
    LinePipelines {
        // The borders show through the cubes, so there is no depth test.
        borders: pipeline(
            "hive chunk borders",
            "vs_main",
            "fs_main",
            wgpu::VertexBufferLayout {
                array_stride: VERTEX_BYTES,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3],
            },
            wgpu::CompareFunction::Always,
        ),
        // Reverse-Z: nearer is greater, and a line on a surface still shows.
        boxes: pipeline(
            "hive boxes",
            "vs_box",
            "fs_box",
            wgpu::VertexBufferLayout {
                array_stride: BOX_VERTEX_BYTES,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
            },
            wgpu::CompareFunction::GreaterEqual,
        ),
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;
    use hive_assets::{TextureArray, TextureImage};
    use hive_diagnostics::Metrics;

    use super::*;
    use crate::test_support::{
        CLEAR_BYTES, assert_all_pixels_near, assert_matches_golden, clear_color,
        linear_to_srgb_byte, looking_at, offscreen, origin_camera, pixel_of, read, srgb_to_linear,
    };
    use crate::{
        ChunkGeometry, CubeInstance, Offscreen, RenderSettings, Scene, SceneBox, SceneCamera,
    };

    const WIDTH: u32 = 64;
    const HEIGHT: u32 = 64;

    /// The reference image's size (ADR 0011: about 320x180).
    const GOLDEN_WIDTH: u32 = 320;
    const GOLDEN_HEIGHT: u32 = 180;

    /// A copy of `BORDER_COLOR` in `lines.wgsl`: changing it for good means
    /// changing this (and the reference image) too.
    const BORDER: [f32; 3] = [1.0, 0.85, 0.1];

    fn border_bytes() -> [u8; 4] {
        let [r, g, b] = BORDER.map(linear_to_srgb_byte);
        [r, g, b, 255]
    }

    fn chunk(origin: [i64; 3], size: u32) -> SceneChunk<'static> {
        SceneChunk {
            origin,
            size,
            version: 1,
            geometry: ChunkGeometry::Cubes(&[]),
        }
    }

    fn borders(on: bool) -> RenderSettings {
        RenderSettings {
            chunk_borders: on,
            ..RenderSettings::default()
        }
    }

    /// An offscreen target of `width`x`height` with the borders on.
    fn with_borders(width: u32, height: u32) -> Offscreen {
        let mut target = offscreen(width, height);
        target.apply_settings(&borders(true));
        target
    }

    /// Renders `chunks` and `cubes` seen from the origin and returns the pixels.
    fn draw(target: &mut Offscreen, cubes: &[CubeInstance], chunks: &[SceneChunk<'_>]) -> Vec<u8> {
        target
            .render(
                &Scene {
                    clear: clear_color(),
                    light: crate::SceneLight::default(),
                    sky: None,
                    camera: origin_camera(),
                    cubes,
                    chunks,
                    boxes: &[],
                    crosshair: None,
                },
                None,
                &mut Metrics::new(),
            )
            .expect("render");
        read(target)
    }

    /// Whether a pixel of the 3x3 around `at` is `want`, +-2 a channel.
    fn color_near(rgba: &[u8], width: u32, height: u32, at: (u32, u32), want: [u8; 4]) -> bool {
        (at.1.saturating_sub(1)..=(at.1 + 1).min(height - 1)).any(|y| {
            (at.0.saturating_sub(1)..=(at.0 + 1).min(width - 1)).any(|x| {
                let i = ((y * width + x) * 4) as usize;
                rgba[i..i + 4]
                    .iter()
                    .zip(want)
                    .all(|(got, want)| got.abs_diff(want) <= 2)
            })
        })
    }

    /// Whether a pixel of the 3x3 around `at` is the border color.
    fn border_near(rgba: &[u8], width: u32, height: u32, at: (u32, u32)) -> bool {
        color_near(rgba, width, height, at, border_bytes())
    }

    /// The midpoints of the twelve edges of a box, for the tests that look for
    /// them.
    fn edge_midpoints(origin: [i64; 3], size: u32) -> Vec<[f32; 3]> {
        box_edges(origin, size)
            .chunks_exact(2)
            .map(|edge| {
                let (a, b) = (Vec3::from(edge[0]), Vec3::from(edge[1]));
                ((a + b) * 0.5).to_array()
            })
            .collect()
    }

    // The pure part. Every corner here is a whole number, so the vertices are
    // compared as integers.

    fn whole(vertices: &[[f32; 3]]) -> Vec<[i64; 3]> {
        vertices.iter().map(|v| v.map(|c| c as i64)).collect()
    }

    #[test]
    fn a_box_has_twelve_edges_between_its_eight_corners() {
        let vertices = whole(&box_edges([-32, 64, 0], 32));
        assert_eq!(vertices.len(), 24);

        let corners: Vec<[i64; 3]> = (0..8)
            .map(|bits| {
                [
                    if bits & 1 == 0 { -32 } else { 0 },
                    if bits & 2 == 0 { 64 } else { 96 },
                    if bits & 4 == 0 { 0 } else { 32 },
                ]
            })
            .collect();
        for vertex in &vertices {
            assert!(corners.contains(vertex), "{vertex:?} is not a corner");
        }
        // Each corner meets three edges.
        for corner in &corners {
            assert_eq!(vertices.iter().filter(|v| *v == corner).count(), 3);
        }
        // Each edge runs along exactly one axis, the whole size, and no edge
        // appears twice (either way round).
        let mut seen: Vec<[[i64; 3]; 2]> = Vec::new();
        for edge in vertices.chunks_exact(2) {
            let (a, b) = (edge[0], edge[1]);
            let lengths: Vec<i64> = (0..3).map(|i| (a[i] - b[i]).abs()).collect();
            assert_eq!(lengths.iter().filter(|&&l| l != 0).count(), 1, "{edge:?}");
            assert_eq!(lengths.iter().sum::<i64>(), 32, "{edge:?}");
            assert!(
                !seen.contains(&[a, b]) && !seen.contains(&[b, a]),
                "{edge:?}"
            );
            seen.push([a, b]);
        }
    }

    #[test]
    fn a_box_of_one_block_at_the_origin_is_the_unit_cube() {
        let vertices = whole(&box_edges([0, 0, 0], 1));
        assert!(vertices.iter().flatten().all(|&c| c == 0 || c == 1));
    }

    #[test]
    fn the_corners_are_exact_up_to_two_to_the_24() {
        // f32 holds every integer up to 2^24, so a box that ends there has its
        // far corner exactly, and a negative one its near corner.
        let vertices = whole(&box_edges([(1 << 24) - 32, -(1 << 24), 0], 32));
        let xs = || vertices.iter().map(|v| v[0]);
        assert_eq!(xs().max(), Some(1 << 24));
        assert_eq!(xs().min(), Some((1 << 24) - 32));
        assert_eq!(vertices.iter().map(|v| v[1]).min(), Some(-(1 << 24)));
    }

    // On the GPU.

    #[test]
    fn every_edge_of_a_chunk_is_drawn_in_the_border_color() {
        let mut target = with_borders(WIDTH, HEIGHT);
        // In front of the camera, the near face wholly inside the picture
        // (half the view is 4.2 m wide at 6 m).
        let origin = [-4, -4, -14];
        let rgba = draw(&mut target, &[], &[chunk(origin, 8)]);
        for midpoint in edge_midpoints(origin, 8) {
            let at = pixel_of(&origin_camera(), (WIDTH, HEIGHT), midpoint);
            assert!(
                border_near(&rgba, WIDTH, HEIGHT, at),
                "no border color near {at:?} (the edge's midpoint {midpoint:?})"
            );
        }
        // Lines, not a fill: the corner of the picture is untouched.
        assert_eq!(&rgba[..4], &CLEAR_BYTES);
    }

    #[test]
    fn with_the_borders_off_nothing_is_drawn_and_on_again_they_return() {
        let mut target = with_borders(WIDTH, HEIGHT);
        let scene = [chunk([-4, -4, -14], 8)];
        target.apply_settings(&borders(false));
        assert_all_pixels_near(&draw(&mut target, &[], &scene), CLEAR_BYTES, 1);
        target.apply_settings(&borders(true));
        let rgba = draw(&mut target, &[], &scene);
        let at = pixel_of(&origin_camera(), (WIDTH, HEIGHT), [0.0, -4.0, -6.0]);
        assert!(border_near(&rgba, WIDTH, HEIGHT, at));
    }

    #[test]
    fn a_scene_with_no_chunks_draws_no_borders() {
        let mut target = with_borders(WIDTH, HEIGHT);
        assert_all_pixels_near(&draw(&mut target, &[], &[]), CLEAR_BYTES, 1);
    }

    #[test]
    fn borders_show_over_the_cubes_in_front_of_them() {
        let mut target = with_borders(WIDTH, HEIGHT);
        // The box's near face is at z = -6 and a cube covers the middle of the
        // picture at z = -2: the near face's top edge, at y = 1, is hidden
        // behind it, and drawn anyway.
        let cube = CubeInstance {
            center: [0.0, 0.0, -3.0],
            size: 2.0,
            color: [1.0, 0.0, 0.0],
            textures: [hive_mesh::NO_TEXTURE; 6],
        };
        let rgba = draw(&mut target, &[cube], &[chunk([-1, -1, -8], 2)]);
        let hidden = pixel_of(&origin_camera(), (WIDTH, HEIGHT), [0.0, 1.0, -6.0]);
        assert!(border_near(&rgba, WIDTH, HEIGHT, hidden), "{hidden:?}");
        // And it is still the cube around it: the middle is its red, not the
        // border color.
        let middle = ((HEIGHT / 2 * WIDTH + WIDTH / 2) * 4) as usize;
        assert!(rgba[middle] > rgba[middle + 1], "the cube is not drawn");
    }

    #[test]
    fn more_chunks_than_the_first_buffer_holds_are_all_drawn() {
        // A wide target, so that 17 boxes of one block, 2 m apart, are well
        // apart on the screen and an edge found is that box's.
        let (width, height) = (256, 64);
        let mut target = with_borders(width, height);
        let count = INITIAL_BOXES as i64 + 1;
        let chunks: Vec<SceneChunk<'_>> =
            (0..count).map(|i| chunk([2 * i - 16, 0, -12], 1)).collect();
        let rgba = draw(&mut target, &[], &chunks);
        for i in [0, count - 1] {
            let at = pixel_of(
                &origin_camera(),
                (width, height),
                [(2 * i - 16) as f32 + 0.5, 1.0, -11.0],
            );
            assert!(border_near(&rgba, width, height, at), "chunk {i} at {at:?}");
        }
    }

    #[test]
    fn a_lines_source_that_draws_red_changes_the_border_color() {
        let mut target = with_borders(WIDTH, HEIGHT);
        let scene = [chunk([-4, -4, -14], 8)];
        let at = pixel_of(&origin_camera(), (WIDTH, HEIGHT), [0.0, -4.0, -6.0]);
        assert!(border_near(
            &draw(&mut target, &[], &scene),
            WIDTH,
            HEIGHT,
            at
        ));

        let red = LINES_SOURCE.replace(
            "return vec4<f32>(BORDER_COLOR, 1.0);",
            "return vec4<f32>(1.0, 0.0, 0.0, 1.0);",
        );
        assert_ne!(red, LINES_SOURCE, "the shader's text changed");
        pollster::block_on(target.reload_shader("lines", &red)).expect("valid source");
        let rgba = draw(&mut target, &[], &scene);
        assert!(!border_near(&rgba, WIDTH, HEIGHT, at));
        assert!(
            color_near(&rgba, WIDTH, HEIGHT, at, [255, 0, 0, 255]),
            "no red near {at:?}"
        );
    }

    /// The reference image of the borders: `tests/golden/chunk_borders.png`.
    ///
    /// A chunk of 8 blocks with a floor and a few towers of cubes in it, seen
    /// from one of its corners at 320x180. No edge is exactly along a pixel row
    /// or column, but the near vertical edge stays in one column for about 50
    /// px and two shallow top edges in one row for about 15, so two adapters
    /// may differ by a pixel along them: at most a few dozen pixels, far under
    /// the 288 the tolerance allows. The picture is the borders' color, the
    /// cubes' light, and the view, together; changing any of them for good
    /// means a new reference, which the owner accepts.
    #[test]
    fn chunk_borders() {
        let mut target = with_borders(GOLDEN_WIDTH, GOLDEN_HEIGHT);
        // A checkerboard floor over the chunk, a red column and a blue one, and
        // two green blocks: sRGB colors, as a game writes them.
        let mut blocks: Vec<([i64; 3], [f32; 3])> = Vec::new();
        for x in 0..8 {
            for z in 0..8 {
                let grey = if (x + z) % 2 == 0 { 0.8 } else { 0.45 };
                blocks.push(([x, 0, z], [grey; 3]));
            }
        }
        for y in 1..4 {
            blocks.push(([1, y, 1], [0.8, 0.2, 0.2]));
        }
        for y in 1..3 {
            blocks.push(([6, y, 5], [0.3, 0.4, 0.9]));
        }
        blocks.push(([1, 1, 6], [0.2, 0.7, 0.2]));
        blocks.push(([2, 1, 6], [0.2, 0.7, 0.2]));
        let cubes: Vec<CubeInstance> = blocks
            .into_iter()
            .map(|([x, y, z], color)| {
                let [r, g, b] = color.map(srgb_to_linear);
                CubeInstance {
                    center: [x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5],
                    size: 1.0,
                    color: [r, g, b],
                    textures: [hive_mesh::NO_TEXTURE; 6],
                }
            })
            .collect();
        target
            .render(
                &Scene {
                    clear: [0.1, 0.1, 0.12].map(srgb_to_linear),
                    light: crate::SceneLight::default(),
                    sky: None,
                    camera: looking_at(Vec3::new(14.0, 11.0, 16.0), Vec3::new(4.0, 4.0, 4.0)),
                    cubes: &[],
                    chunks: &[SceneChunk {
                        origin: [0, 0, 0],
                        size: 8,
                        version: 1,
                        geometry: ChunkGeometry::Cubes(&cubes),
                    }],
                    boxes: &[],
                    crosshair: None,
                },
                None,
                &mut Metrics::new(),
            )
            .expect("render");
        assert_matches_golden("chunk_borders", GOLDEN_WIDTH, GOLDEN_HEIGHT, &read(&target));
    }

    // Boxes.

    const GREEN: [u8; 4] = [0, 255, 0, 255];

    /// A red cube of one block at the origin, and a camera that sees three of
    /// its faces, placed so that the edges behind it fall a few pixels away from
    /// those in sight (3.6 px at 128x128).
    fn corner_view() -> (CubeInstance, SceneCamera) {
        let cube = CubeInstance {
            center: [0.0; 3],
            size: 1.0,
            color: [1.0, 0.0, 0.0],
            textures: [hive_mesh::NO_TEXTURE; 6],
        };
        (cube, looking_at(Vec3::new(0.9, 1.7, 2.3), Vec3::ZERO))
    }

    /// A green box 2 mm larger than the unit cube at the origin on every side.
    fn box_around_the_cube() -> SceneBox {
        SceneBox {
            min: [-0.502; 3],
            max: [0.502; 3],
            color: [0.0, 1.0, 0.0],
        }
    }

    fn box_scene<'a>(cubes: &'a [CubeInstance], boxes: &'a [SceneBox]) -> Scene<'a> {
        Scene {
            clear: clear_color(),
            light: crate::SceneLight::default(),
            sky: None,
            camera: corner_view().1,
            cubes,
            chunks: &[],
            boxes,
            crosshair: None,
        }
    }

    fn draw_scene(target: &mut Offscreen, scene: &Scene<'_>) -> Vec<u8> {
        target
            .render(scene, None, &mut Metrics::new())
            .expect("render");
        read(target)
    }

    #[test]
    fn a_boxs_near_edges_show_and_those_behind_a_cube_do_not() {
        let size = (128, 128);
        let mut target = offscreen(size.0, size.1);
        let (cube, camera) = corner_view();
        let scene_box = box_around_the_cube();
        let rgba = draw_scene(&mut target, &box_scene(&[cube], &[scene_box]));
        let edges = edges_between(scene_box.min, scene_box.max);
        let mut hidden = 0;
        for edge in edges.chunks_exact(2) {
            let (a, b) = (Vec3::from(edge[0]), Vec3::from(edge[1]));
            let middle = (a + b) * 0.5;
            // The three edges that meet at the corner away from the camera,
            // where two of the middle's coordinates are negative.
            let behind = middle.to_array().iter().filter(|&&c| c < -0.1).count() == 2;
            let at = pixel_of(&camera, size, middle.to_array());
            assert_eq!(
                color_near(&rgba, size.0, size.1, at, GREEN),
                !behind,
                "edge at {middle} (pixel {at:?})"
            );
            hidden += usize::from(behind);
        }
        assert_eq!(hidden, 3);
    }

    #[test]
    fn boxes_are_drawn_with_the_borders_off_and_more_than_the_first_buffer_holds() {
        let (width, height) = (256, 64);
        let mut target = offscreen(width, height);
        // Off whatever the build profile: the boxes do not depend on them.
        target.apply_settings(&borders(false));
        let count = INITIAL_BOXES as i32 + 1;
        let boxes: Vec<SceneBox> = (0..count)
            .map(|i| {
                let x = (2 * i - 16) as f32;
                SceneBox {
                    min: [x, 0.0, -12.0],
                    max: [x + 1.0, 1.0, -11.0],
                    color: [0.0, 1.0, 0.0],
                }
            })
            .collect();
        let scene = Scene {
            light: crate::SceneLight::default(),
            sky: None,
            camera: origin_camera(),
            ..box_scene(&[], &boxes)
        };
        let rgba = draw_scene(&mut target, &scene);
        for i in [0, count - 1] {
            let at = pixel_of(
                &origin_camera(),
                (width, height),
                [(2 * i - 16) as f32 + 0.5, 1.0, -11.0],
            );
            assert!(
                color_near(&rgba, width, height, at, GREEN),
                "box {i} at {at:?}"
            );
        }
    }

    #[test]
    fn no_boxes_and_no_crosshair_leave_the_picture_as_it_was() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let (cube, _) = corner_view();
        let cubes = [cube];
        let before = draw_scene(&mut target, &box_scene(&cubes, &[]));
        let boxes = [box_around_the_cube()];
        let with = Scene {
            crosshair: Some([1.0; 3]),
            ..box_scene(&cubes, &boxes)
        };
        assert_ne!(draw_scene(&mut target, &with), before);
        // Nothing of the last frame's box or crosshair is left behind.
        assert_eq!(draw_scene(&mut target, &box_scene(&cubes, &[])), before);
    }

    #[test]
    fn a_reloaded_source_changes_the_boxes_and_a_bad_one_keeps_both_pipelines() {
        let mut target = with_borders(WIDTH, HEIGHT);
        let boxes = [box_around_the_cube()];
        let chunks = [chunk([-1, -1, -1], 2)];
        let scene = Scene {
            chunks: &chunks,
            ..box_scene(&[], &boxes)
        };
        let before = draw_scene(&mut target, &scene);
        let changed = LINES_SOURCE
            .replace(
                "return vec4<f32>(in.color, 1.0);",
                "return vec4<f32>(1.0 - in.color, 1.0);",
            )
            .replace(
                "return vec4<f32>(BORDER_COLOR, 1.0);",
                "return vec4<f32>(1.0, 0.0, 0.0, 1.0);",
            );
        assert_ne!(changed, LINES_SOURCE, "the shader's text changed");

        // The borders' stages are fine, so only the boxes' pipeline fails.
        let broken = changed.replace("fn fs_box", "fn fragment_box");
        pollster::block_on(target.reload_shader("lines", &broken)).expect_err("no fs_box");
        assert_eq!(draw_scene(&mut target, &scene), before);

        pollster::block_on(target.reload_shader("lines", &changed)).expect("valid source");
        let after = draw_scene(&mut target, &scene);
        let count =
            |rgba: &[u8], color: [u8; 4]| rgba.chunks_exact(4).filter(|p| **p == color).count();
        assert!(count(&before, GREEN) > 0);
        assert_eq!(count(&after, GREEN), 0);
        assert!(
            count(&after, [255, 0, 255, 255]) > 0,
            "the boxes are not magenta"
        );
        assert!(
            count(&after, [255, 0, 0, 255]) > 0,
            "the borders are not red"
        );
    }

    /// The reference image of the outline and the crosshair:
    /// `tests/golden/block_target.png`.
    ///
    /// A cube of bricks seen from above one corner at 320x180, the camera
    /// aimed at the middle of the upper brick of its +Z face, so the white
    /// crosshair with its dark edge is on one color, and the black outline, 2 mm out, shows on the nine
    /// edges in sight. A change of the box's depth test, the crosshair's size
    /// or color or the light means a new reference, which the owner accepts.
    #[test]
    fn block_target() {
        let mortar = [200, 195, 185, 255];
        let brick = [170, 80, 60, 255];
        // Two courses of bricks of 8x4 texels, the joints staggered by half.
        let texels: Vec<u8> = (0..8_u32 * 8)
            .flat_map(|i| {
                let (x, y) = (i % 8, i / 8);
                let joint = y % 4 == 3 || x == if y < 4 { 7 } else { 3 };
                if joint { mortar } else { brick }
            })
            .collect();
        let image = TextureImage::from_rgba8(8, texels).expect("a square power of two, opaque");
        let mut target = offscreen(GOLDEN_WIDTH, GOLDEN_HEIGHT);
        target.set_block_textures(&TextureArray::new(&[image]).expect("one size"));
        let cube = CubeInstance {
            center: [0.0; 3],
            size: 1.0,
            color: [1.0; 3],
            textures: [0; 6],
        };
        let outline = SceneBox {
            color: [0.0; 3],
            ..box_around_the_cube()
        };
        let rgba = draw_scene(
            &mut target,
            &Scene {
                clear: [0.45, 0.65, 0.85].map(srgb_to_linear),
                // Texel (3.5, 1.5) of the face's 8x8: the upper brick spans
                // columns 0 to 6 and rows 0 to 2.
                light: crate::SceneLight::default(),
                sky: None,
                camera: looking_at(
                    Vec3::new(1.1, 1.0, 2.0),
                    Vec3::new(3.5 / 8.0 - 0.5, 0.5 - 1.5 / 8.0, 0.5),
                ),
                cubes: &[cube],
                chunks: &[],
                boxes: &[outline],
                crosshair: Some([1.0; 3]),
            },
        );
        assert_matches_golden("block_target", GOLDEN_WIDTH, GOLDEN_HEIGHT, &rgba);
    }
}
