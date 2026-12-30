//! The mesh pipeline: lit, depth-tested chunk meshes, and the chunks' storage
//! buffers that stay on the GPU between frames (ADR 0014), drawn with one index
//! buffer shared by every chunk.
//!
//! One painter per device, built by one constructor for both
//! [`Renderer`](crate::Renderer) and [`Offscreen`](crate::Offscreen), like the
//! [cube painter](crate::cube::CubePainter) whose camera uniform it reads and
//! whose upload rule it follows: per origin, a new version uploads whatever
//! the chunk carries. The shader is `mesh.wgsl`, with the camera in group 0,
//! the [block textures](crate::textures) in group 1 and the chunk's records in
//! group 2.
//!
//! The records are [`MeshQuad`](hive_mesh::MeshQuad)s as `hive-mesh` made
//! them, 8 bytes a face, uploaded with no conversion into a storage buffer a
//! chunk (ADR 0042). There is no vertex buffer of the mesh: `mesh.wgsl` reads
//! record `vertex_index / 4` and computes its corner `vertex_index % 4`. The
//! corners are chunk-local, so each chunk is one instance of an instance buffer
//! of origins that is written every frame, and one `draw_indexed` call with
//! `first_instance` choosing the instance.
//!
//! A mesh has no indices (see [`ChunkMesh`](hive_mesh::ChunkMesh)): every quad
//! is the triangles `0 1 2  0 2 3` of its four vertices, the same for all
//! chunks, so the painter keeps one `u32` index buffer, filled with that
//! pattern for as many quads as it holds and grown when an uploaded mesh has
//! more. A chunk draws the first 6 indices a quad of it.
//!
//! Since the shader derives the record and the corner from `vertex_index`, a
//! draw's base vertex must stay a multiple of 4, and 4 times the chunk's first
//! record: it is 0 here, with a buffer a chunk, and a later design that merges
//! meshes into one buffer (multi-draw indirect, phase 2) has to keep it so.

use std::collections::BTreeMap;

use crate::cube::{ChunkPlan, PipelineKind, Pipelines, plan_chunks};
use crate::culling::{ChunkCounts, Frustum};
use crate::scene::{ChunkGeometry, SceneChunk};
use crate::settings::Wireframe;
use crate::shaders::{MESH_SOURCE, create_module};
use crate::textures::BlockTextureGroup;
use crate::ui::GrowBuffer;

/// How many chunk origins the instance buffer holds before it first grows (a
/// power of two, since it grows to powers of two). Enough for a small scene; a
/// streamed terrain, of thousands of chunks, grows it on its first frames.
const INITIAL_CHUNKS: u64 = 16;

/// Bytes of one origin in the instance buffer: a world-space `[f32; 3]`.
const ORIGIN_BYTES: u64 = size_of::<[f32; 3]>() as u64;

/// The corners of one quad's two triangles, the diagonal from the first to the
/// third as on `cube.wgsl`'s cubes: what every quad of a
/// [`ChunkMesh`](hive_mesh::ChunkMesh) is drawn with.
const QUAD_PATTERN: [u32; 6] = [0, 1, 2, 0, 2, 3];

/// Bytes of the indices of one quad.
const QUAD_INDEX_BYTES: u64 = size_of::<[u32; 6]>() as u64;

/// The bytes the shared index buffer is made with: enough for 2 730 quads, so
/// that the terrain's chunks never grow it (the M15 plan).
const INITIAL_INDEX_BYTES: u64 = 64 << 10;

/// The indices of the first `quads` quads of a mesh.
fn quad_indices(quads: u32) -> impl Iterator<Item = u32> {
    (0..quads).flat_map(|quad| QUAD_PATTERN.map(|corner| 4 * quad + corner))
}

/// The index buffer every chunk is drawn with. It is filled for as many whole
/// quads as it holds, so its capacity alone says which meshes it serves. It
/// only grows: a mesh that shrinks does not give its indices back, since
/// another may need them.
struct QuadIndices {
    buffer: GrowBuffer,
}

impl QuadIndices {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let indices = Self {
            buffer: GrowBuffer::new(
                device,
                "hive mesh quad indices",
                wgpu::BufferUsages::INDEX,
                INITIAL_INDEX_BYTES,
            ),
        };
        indices.fill(queue);
        indices
    }

    /// Makes the buffer hold the indices of `quads` quads, filling the new one
    /// if it has to replace it.
    fn reserve(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, quads: u32) {
        let before = self.buffer.capacity();
        self.buffer
            .reserve(device, u64::from(quads) * QUAD_INDEX_BYTES);
        if self.buffer.capacity() != before {
            self.fill(queue);
        }
    }

    fn fill(&self, queue: &wgpu::Queue) {
        // A chunk has at most 196 608 quads (a naive mesh of a full one), so
        // the count of a buffer that holds one fits a `u32`.
        let quads = u32::try_from(self.buffer.capacity() / QUAD_INDEX_BYTES).unwrap_or(u32::MAX);
        let indices: Vec<u32> = quad_indices(quads).collect();
        queue.write_buffer(&self.buffer.buffer, 0, bytemuck::cast_slice(&indices));
    }
}

/// The attribute of an origin, the only one: the mesh is read from storage.
const ORIGIN_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x3];

/// One chunk's records on the GPU, and the bind group that reads them.
struct QuadBuffer {
    buffer: GrowBuffer,
    /// Of `buffer` as it is now: made again whenever that is replaced.
    group: wgpu::BindGroup,
}

/// The bind group of a chunk's records, group 2 of the mesh shader.
fn quad_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffer: &GrowBuffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("hive chunk quads"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.buffer.as_entire_binding(),
        }],
    })
}

/// The layout of [`quad_group`]: a read-only storage buffer, in the vertex
/// stage.
fn quad_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("hive chunk quads"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

/// One chunk's mesh on the GPU.
struct MeshBuffer {
    /// The `SceneChunk::version` this mesh was uploaded for.
    version: u64,
    /// The records; `None` while the chunk has nothing to draw: an empty mesh
    /// has no buffer. A chunk that is remeshed reuses its buffer, unless its
    /// mesh grew past it or fell under half of it.
    records: Option<QuadBuffer>,
    /// Quads to draw; may be less than the buffer holds, and is 0 for a chunk
    /// whose mesh is empty.
    quads: u32,
    /// The `SceneChunk::size` this mesh was uploaded with: the edge of the box
    /// it lies in.
    size: u32,
    /// Whether this frame draws the chunk: it has a mesh and the view sees it.
    /// Set by `prepare`; the draws, the origins and the counts read nothing
    /// else.
    visible: bool,
}

/// The mesh shader's state on one device: pipelines, the chunks' buffers, the
/// shared index buffer and the buffer of the origins of the chunks drawn.
pub(crate) struct MeshPainter {
    pipelines: Pipelines,
    wireframe: Wireframe,
    /// Kept so a reloaded shader gets a pipeline of the same shape.
    layout: wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
    /// The layout of every chunk's bind group.
    quad_layout: wgpu::BindGroupLayout,
    indices: QuadIndices,
    /// One origin a chunk drawn, in draw order; written every frame.
    origins: GrowBuffer,
    /// The origins of the scene being prepared, kept between frames so a frame
    /// allocates only when the scene has more chunks than ever before.
    scratch: Vec<[f32; 3]>,
    /// The chunks' buffers by origin: the scene's last, in origin order (a
    /// fixed draw order, ADR 0004).
    chunks: BTreeMap<[i64; 3], MeshBuffer>,
    /// The chunks drawn and left out in the frame, set by `prepare`.
    in_view: ChunkCounts,
}

impl MeshPainter {
    /// Builds the pipeline for a target viewed as `color_format`, reading the
    /// camera through `camera_layout` (the cube painter's) and the block
    /// textures through the layout of `textures`.
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        color_format: wgpu::TextureFormat,
        camera_layout: &wgpu::BindGroupLayout,
        textures: &BlockTextureGroup,
    ) -> Self {
        let quad_layout = quad_layout(device);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hive mesh"),
            bind_group_layouts: &[
                Some(camera_layout),
                Some(textures.layout()),
                Some(&quad_layout),
            ],
            immediate_size: 0,
        });
        let pipelines = create_pipelines(
            device,
            &create_module(device, "hive mesh", MESH_SOURCE),
            &layout,
            color_format,
        );
        let origins = GrowBuffer::new(
            device,
            "hive mesh origins",
            wgpu::BufferUsages::VERTEX,
            INITIAL_CHUNKS * ORIGIN_BYTES,
        );
        Self {
            pipelines,
            wireframe: Wireframe::default(),
            layout,
            color_format,
            quad_layout,
            indices: QuadIndices::new(device, queue),
            origins,
            scratch: Vec::new(),
            chunks: BTreeMap::new(),
            in_view: ChunkCounts::default(),
        }
    }

    /// A module for the mesh shader `source` and the pipelines with it, with
    /// the layout and target format of the ones in use. Errors in `source` go
    /// to the device's error scope, not to the caller: build them inside one
    /// (`shaders::checked`), which catches a source that lacks any of the
    /// fragment entry points as well as one that does not compile.
    pub(crate) fn build_pipelines(
        &self,
        device: &wgpu::Device,
        source: &str,
    ) -> (wgpu::ShaderModule, Pipelines) {
        let module = create_module(device, "hive mesh", source);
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

    /// Uploads the meshes of the `chunks` whose version changed, frees the
    /// buffers of chunks that no longer carry a mesh, chooses the chunks to
    /// draw (those `frustum` sees, or all of them with none) and writes their
    /// origins. What [`paint`](Self::paint) then draws. Returns how many chunks
    /// were uploaded.
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        chunks: &[SceneChunk<'_>],
        frustum: Option<&Frustum>,
    ) -> u32 {
        let ChunkPlan { upload, free } = plan_chunks(
            chunks,
            &self.chunks,
            |chunk| chunk.version,
            |geometry| matches!(geometry, ChunkGeometry::Mesh(_)),
        );
        for origin in &free {
            self.chunks.remove(origin);
        }
        for &index in &upload {
            self.upload_chunk(device, queue, &chunks[index]);
        }

        let mut in_view = ChunkCounts::default();
        for (&origin, chunk) in &mut self.chunks {
            chunk.visible = in_view.decide(frustum, origin, chunk.size, chunk.quads > 0);
        }
        self.in_view = in_view;

        // The draw order is the map's, and `paint` draws the visible chunks,
        // so the origins are those of the chunks it draws.
        self.scratch.clear();
        self.scratch.extend(
            self.chunks
                .iter()
                .filter(|(_, chunk)| chunk.visible)
                .map(|(origin, _)| origin.map(|c| c as f32)),
        );
        if !self.scratch.is_empty() {
            let bytes: &[u8] = bytemuck::cast_slice(&self.scratch);
            self.origins.reserve(device, bytes.len() as u64);
            queue.write_buffer(&self.origins.buffer, 0, bytes);
        }
        // A mesh is written once per upload, so the plan's length is the
        // frame's count, however many chunks were drawn.
        u32::try_from(upload.len()).unwrap_or(u32::MAX)
    }

    /// Writes `chunk`'s mesh into its buffer, making it for a new origin, and
    /// grows the index buffer if the mesh needs more quads than it holds. A
    /// chunk that carries no mesh is left alone (the plan never asks for one).
    fn upload_chunk(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, chunk: &SceneChunk<'_>) {
        let ChunkGeometry::Mesh(mesh) = chunk.geometry else {
            return;
        };
        let quads = u32::try_from(mesh.quad_count()).unwrap_or(u32::MAX);
        self.indices.reserve(device, queue, quads);
        let stored = self.chunks.entry(chunk.origin).or_insert(MeshBuffer {
            version: chunk.version,
            records: None,
            quads: 0,
            size: chunk.size,
            visible: false,
        });
        stored.version = chunk.version;
        stored.size = chunk.size;
        stored.quads = quads;
        if mesh.is_empty() {
            stored.records = None;
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(&mesh.quads);
        let needed = bytes.len() as u64;
        let records = stored.records.get_or_insert_with(|| {
            let buffer = GrowBuffer::new(
                device,
                "hive chunk quads",
                wgpu::BufferUsages::STORAGE,
                needed,
            );
            let group = quad_group(device, &self.quad_layout, &buffer);
            QuadBuffer { buffer, group }
        });
        if records.buffer.fit(device, needed) {
            records.group = quad_group(device, &self.quad_layout, &records.buffer);
        }
        queue.write_buffer(&records.buffer.buffer, 0, bytes);
    }

    /// The bytes of every chunk's buffer of records, drawn or not, and of the
    /// shared index buffer.
    pub(crate) fn buffer_bytes(&self) -> u64 {
        let records: u64 = self
            .chunks
            .values()
            .filter_map(|chunk| chunk.records.as_ref())
            .map(|records| records.buffer.capacity())
            .sum();
        self.indices.buffer.capacity() + records
    }

    /// The chunks of meshes [`paint`](Self::paint) draws and leaves out.
    pub(crate) fn in_view(&self) -> ChunkCounts {
        self.in_view
    }

    /// Triangles [`paint`](Self::paint) draws: two a quad of the visible
    /// meshes.
    pub(crate) fn triangles(&self) -> u64 {
        self.chunks
            .values()
            .filter(|chunk| chunk.visible)
            .map(|chunk| u64::from(chunk.quads) * 2)
            .sum()
    }

    /// Draws what [`prepare`](Self::prepare) uploaded, into a pass that has
    /// the depth attachment, reading the camera from `camera` and the block
    /// textures from `textures`.
    pub(crate) fn paint(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        camera: &wgpu::BindGroup,
        textures: &wgpu::BindGroup,
    ) {
        self.draw(
            pass,
            camera,
            textures,
            self.pipelines.fill_for(self.wireframe),
        );
    }

    /// With the wireframe at `XRay`, draws the same chunks again with the
    /// pipeline of the grey edges of hidden faces, after [`paint`](Self::paint);
    /// otherwise nothing. The one `draw` serves both, so they cannot disagree
    /// on which chunk is which instance of the origins buffer.
    pub(crate) fn paint_xray(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        camera: &wgpu::BindGroup,
        textures: &wgpu::BindGroup,
    ) {
        if self.wireframe == Wireframe::XRay {
            self.draw(pass, camera, textures, &self.pipelines.xray);
        }
    }

    /// One `draw_indexed` a visible chunk, with `pipeline`.
    fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        camera: &wgpu::BindGroup,
        textures: &wgpu::BindGroup,
        pipeline: &wgpu::RenderPipeline,
    ) {
        let mut instance = 0_u32;
        for chunk in self.chunks.values().filter(|chunk| chunk.visible) {
            // A visible chunk has quads, and so a buffer.
            let Some(records) = &chunk.records else {
                continue;
            };
            // The first chunk drawn sets the pipeline and the buffers every
            // draw shares.
            if instance == 0 {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, camera, &[]);
                pass.set_bind_group(1, textures, &[]);
                pass.set_vertex_buffer(0, self.origins.buffer.slice(..));
                pass.set_index_buffer(
                    self.indices.buffer.buffer.slice(..),
                    wgpu::IndexFormat::Uint32,
                );
            }
            pass.set_bind_group(2, &records.group, &[]);
            // `first_instance` picks this chunk's origin: the instance buffer
            // has one a chunk drawn, in this order.
            // The base vertex is 0: `mesh.wgsl` reads the record of a vertex
            // from `vertex_index / 4` and its corner from `vertex_index % 4`.
            // The upload reserved the shared indices for this many quads.
            pass.draw_indexed(0..6 * chunk.quads, 0, instance..instance + 1);
            instance += 1;
        }
    }
}

/// The mesh pipelines for a target viewed as `color_format`.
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
        fill: make("hive mesh", "fs_main", PipelineKind::Fill),
        edged: make("hive mesh edged", "fs_wireframe", PipelineKind::Fill),
        xray: make("hive mesh x-ray", "fs_xray", PipelineKind::XRay),
    }
}

/// One mesh pipeline, whose fragment stage is the entry point `fragment` and
/// whose state is that of `kind`, the cubes' own (`PipelineKind`), so a mesh
/// and a cube agree on what is in front.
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
                array_stride: ORIGIN_BYTES,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &ORIGIN_ATTRIBUTES,
            })],
        },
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
    use hive_mesh::{ChunkMesh, Face, FaceLook, NO_TEXTURE};

    use super::*;
    use crate::test_support::{
        CLEAR_BYTES, assert_all_pixels_near, assert_matches_golden, block_mesh, clear_color, gauge,
        looking_at, naive_block_mesh, offscreen, origin_camera, pixel_of, read, render_frame,
        set_wireframe, srgb_to_linear,
    };
    use crate::{
        CubeInstance, RENDER_CHUNK_UPLOADS, RENDER_CHUNKS_KIB, RENDER_TRIANGLES, Scene, Wireframe,
    };

    const WIDTH: u32 = 64;
    const HEIGHT: u32 = 64;

    /// The origin the chunk tests put their one chunk at, so that the blocks
    /// of cells `[0, 0, 0]` to `[6, 0, 0]` (two apart) are all in view of the
    /// origin camera: their `+Z` faces lie at z = -7, where the view is 9.8
    /// blocks wide.
    const ORIGIN: [i64; 3] = [-4, -1, -8];

    fn grey(srgb: f32) -> [f32; 3] {
        [srgb_to_linear(srgb); 3]
    }

    /// A chunk carrying `mesh` at `origin`, as `version` says.
    fn with(origin: [i64; 3], version: u64, mesh: &ChunkMesh) -> SceneChunk<'_> {
        SceneChunk {
            origin,
            size: 32,
            version,
            geometry: ChunkGeometry::Mesh(mesh),
        }
    }

    /// A scene of `cubes` and `chunks` seen by `camera` over the test clear
    /// color.
    fn scene<'a>(
        camera: crate::SceneCamera,
        cubes: &'a [CubeInstance],
        chunks: &'a [SceneChunk<'a>],
    ) -> Scene<'a> {
        Scene {
            clear: clear_color(),
            light: crate::SceneLight::default(),
            sky: None,
            camera,
            cubes,
            chunks,
            boxes: &[],
            crosshair: None,
        }
    }

    /// Renders `chunks` seen by the origin camera and returns the pixels and
    /// the frame's `render.chunk_uploads`.
    fn draw_on(target: &mut crate::Offscreen, chunks: &[SceneChunk<'_>]) -> (Vec<u8>, u64) {
        let (rgba, metrics) = render_frame(
            target,
            &Scene {
                clear: clear_color(),
                light: crate::SceneLight::default(),
                sky: None,
                camera: origin_camera(),
                cubes: &[],
                chunks,
                boxes: &[],
                crosshair: None,
            },
        );
        (rgba, gauge(&metrics, RENDER_CHUNK_UPLOADS))
    }

    fn pixel_at(rgba: &[u8], (x, y): (u32, u32)) -> [u8; 4] {
        let i = ((y * WIDTH + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    /// Whether the pixel where the origin camera sees the middle of the `+Z`
    /// face of the block at `cell` of a chunk at `origin` is not the clear
    /// color.
    fn block_is_drawn(rgba: &[u8], origin: [i64; 3], cell: [i64; 3]) -> bool {
        let middle = [0, 1, 2].map(|a| (origin[a] + cell[a]) as f32 + 0.5);
        let at = pixel_of(
            &origin_camera(),
            (WIDTH, HEIGHT),
            [middle[0], middle[1], middle[2] + 0.5],
        );
        let pixel = pixel_at(rgba, at);
        pixel
            .iter()
            .zip(CLEAR_BYTES)
            .any(|(got, clear)| got.abs_diff(clear) > 8)
    }

    // The pure part.

    #[test]
    fn the_shared_indices_follow_the_pattern_of_a_quad() {
        let first: Vec<u32> = quad_indices(3).collect();
        assert_eq!(
            first,
            [0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7, 8, 9, 10, 8, 10, 11]
        );
        assert_eq!(quad_indices(0).count(), 0);
        // What the buffer is made with holds 2 730 whole quads.
        assert_eq!(INITIAL_INDEX_BYTES / QUAD_INDEX_BYTES, 2730);
    }

    // On the GPU.

    /// The pictures of one block seen from a corner, with `wireframe`: drawn
    /// as a one-block mesh, and as a cube at the same place.
    fn meshed_and_cube_pictures(wireframe: Wireframe) -> (Vec<u8>, Vec<u8>) {
        let color = grey(0.8);
        let mesh = block_mesh(&[[0, 0, 0]], color);
        assert_eq!(mesh.triangle_count(), 12);
        // The block's middle, and a camera up, right and in front of it.
        let middle = [-3.5, -0.5, -7.5];
        let camera = looking_at(Vec3::new(-0.5, 2.5, -4.5), Vec3::from(middle));
        let mut target = offscreen(WIDTH, HEIGHT);
        set_wireframe(&mut target, wireframe);
        let chunks = [with(ORIGIN, 1, &mesh)];
        let (meshed, _) = render_frame(&mut target, &scene(camera, &[], &chunks));
        let cube = [CubeInstance {
            center: middle,
            size: 1.0,
            color,
            textures: [NO_TEXTURE; 6],
        }];
        let mut target = offscreen(WIDTH, HEIGHT);
        set_wireframe(&mut target, wireframe);
        let (cubes, _) = render_frame(&mut target, &scene(camera, &cube, &[]));
        (meshed, cubes)
    }

    /// The largest difference in a channel between two pictures.
    fn worst_difference(a: &[u8], b: &[u8]) -> u8 {
        a.iter()
            .zip(b)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn a_meshed_block_draws_the_pixels_of_its_cube() {
        // From a corner of the block, so that three faces show with their own
        // shades: the mesh's winding, diagonal, face index and light all have
        // to agree with `cube.wgsl` for the two pictures to match.
        let (meshed, cubes) = meshed_and_cube_pictures(Wireframe::Off);

        // Each pixel the same: the vertices are the same whole and half
        // numbers, so a driver rasterizes them alike; one level of slack for
        // a driver that does not.
        let worst = worst_difference(&meshed, &cubes);
        assert!(worst <= 1, "the pictures differ by {worst}");

        // And it is a picture of three shades, not of the clear color.
        let mut shades: Vec<[u8; 4]> = meshed
            .chunks_exact(4)
            .map(|p| [p[0], p[1], p[2], p[3]])
            .filter(|p| *p != CLEAR_BYTES)
            .collect();
        shades.sort_unstable();
        shades.dedup();
        assert!(shades.len() >= 3, "{} shades", shades.len());
    }

    #[test]
    fn a_meshed_block_draws_the_pixels_of_its_cube_with_the_wireframe_on() {
        // The edge test is copied in the two shaders: a drift between the
        // copies, or between the quad coordinate of a cube's vertex and a
        // mesh's, shows here as a pixel that differs.
        let (meshed, cubes) = meshed_and_cube_pictures(Wireframe::On);
        let worst = worst_difference(&meshed, &cubes);
        assert!(worst <= 1, "the pictures differ by {worst}");

        // The edges are drawn, and only darken: no pixel is lighter than
        // with the wireframe off, and some are darker by a lot (a black edge
        // over a lit face).
        let (plain, _) = meshed_and_cube_pictures(Wireframe::Off);
        let lighter = meshed
            .iter()
            .zip(&plain)
            .filter(|(on, off)| on > off)
            .count();
        assert_eq!(lighter, 0, "channels lighter with the wireframe on");
        let black = meshed
            .chunks_exact(4)
            .filter(|p| p[..3].iter().all(|&c| c <= 2))
            .count();
        assert!(black > 20, "{black} black pixels: the edges are missing");
    }

    #[test]
    fn a_mesh_is_uploaded_again_only_when_its_version_changes() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let one = block_mesh(&[[0, 0, 0]], grey(0.8));
        let other = block_mesh(&[[2, 0, 0]], grey(0.8));

        let (rgba, uploads) = draw_on(&mut target, &[with(ORIGIN, 1, &one)]);
        assert!(block_is_drawn(&rgba, ORIGIN, [0, 0, 0]));
        assert_eq!(uploads, 1);

        // Same version, another mesh: the renderer trusts the version, so the
        // GPU still holds the first and nothing is uploaded.
        let (rgba, uploads) = draw_on(&mut target, &[with(ORIGIN, 1, &other)]);
        assert!(block_is_drawn(&rgba, ORIGIN, [0, 0, 0]));
        assert!(!block_is_drawn(&rgba, ORIGIN, [2, 0, 0]));
        assert_eq!(uploads, 0);

        let (rgba, uploads) = draw_on(&mut target, &[with(ORIGIN, 2, &other)]);
        assert!(!block_is_drawn(&rgba, ORIGIN, [0, 0, 0]));
        assert!(block_is_drawn(&rgba, ORIGIN, [2, 0, 0]));
        assert_eq!(uploads, 1);

        let (_, uploads) = draw_on(&mut target, &[with(ORIGIN, 2, &other)]);
        assert_eq!(uploads, 0);
    }

    #[test]
    fn a_chunk_that_changes_from_cubes_to_a_mesh_frees_the_cube_buffer() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let cubes = [CubeInstance {
            center: [-3.5, -0.5, -7.5],
            size: 1.0,
            color: [0.5; 3],
            textures: [NO_TEXTURE; 6],
        }];
        let as_cubes = SceneChunk {
            origin: ORIGIN,
            size: 32,
            version: 1,
            geometry: ChunkGeometry::Cubes(&cubes),
        };
        let mesh = block_mesh(&[[0, 0, 0]], grey(0.8));

        let (rgba, uploads) = draw_on(&mut target, &[as_cubes]);
        assert!(block_is_drawn(&rgba, ORIGIN, [0, 0, 0]));
        assert_eq!(uploads, 1);
        assert_eq!(target.cubes.chunk_count(), 1);
        assert!(target.meshes.chunks.is_empty());

        // The mesh at a new version: uploaded, and the cubes are gone.
        let (rgba, uploads) = draw_on(&mut target, &[with(ORIGIN, 2, &mesh)]);
        assert!(block_is_drawn(&rgba, ORIGIN, [0, 0, 0]));
        assert_eq!(uploads, 1);
        assert_eq!(target.cubes.chunk_count(), 0);
        assert_eq!(target.meshes.chunks.len(), 1);

        // And back.
        let (rgba, uploads) = draw_on(
            &mut target,
            &[SceneChunk {
                version: 3,
                ..as_cubes
            }],
        );
        assert!(block_is_drawn(&rgba, ORIGIN, [0, 0, 0]));
        assert_eq!(uploads, 1);
        assert_eq!(target.cubes.chunk_count(), 1);
        assert!(target.meshes.chunks.is_empty());
    }

    #[test]
    fn a_mesh_missing_from_the_scene_is_freed_and_not_drawn() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let mesh = block_mesh(&[[0, 0, 0]], grey(0.8));
        draw_on(&mut target, &[with(ORIGIN, 1, &mesh)]);
        assert_eq!(target.meshes.chunks.len(), 1);

        let (rgba, uploads) = draw_on(&mut target, &[]);
        assert!(target.meshes.chunks.is_empty());
        assert_all_pixels_near(&rgba, CLEAR_BYTES, 1);
        assert_eq!(uploads, 0);
    }

    #[test]
    fn a_mesh_of_half_the_size_or_more_reuses_its_buffer() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let big = block_mesh(&[[0, 0, 0], [2, 0, 0], [4, 0, 0]], grey(0.8));
        let small = block_mesh(&[[0, 0, 0], [2, 0, 0]], grey(0.8));

        draw_on(&mut target, &[with(ORIGIN, 1, &big)]);
        let buffer = |target: &crate::Offscreen| {
            let records = target.meshes.chunks[&ORIGIN].records.as_ref();
            records.expect("a mesh").buffer.buffer.clone()
        };
        let before = buffer(&target);

        let (rgba, uploads) = draw_on(&mut target, &[with(ORIGIN, 2, &small)]);
        assert_eq!(uploads, 1);
        // The same buffer (`Buffer` compares by identity), and the stale end of
        // the old mesh is not drawn.
        assert!(buffer(&target) == before, "the buffer was made again");
        assert!(block_is_drawn(&rgba, ORIGIN, [0, 0, 0]));
        assert!(block_is_drawn(&rgba, ORIGIN, [2, 0, 0]));
        assert!(!block_is_drawn(&rgba, ORIGIN, [4, 0, 0]));
    }

    /// Renders `chunks` and returns the frame's `render.chunks_kib`.
    fn chunks_kib(target: &mut crate::Offscreen, chunks: &[SceneChunk<'_>]) -> u64 {
        let (_, metrics) = render_frame(target, &scene(origin_camera(), &[], chunks));
        gauge(&metrics, RENDER_CHUNKS_KIB)
    }

    #[test]
    fn the_memory_of_the_chunks_buffers_follows_them() {
        let mut target = offscreen(WIDTH, HEIGHT);
        // Records of 8 bytes, not to be drawn right: 12 KiB and 1 KiB.
        let of_quads = |quads: usize| {
            let mut mesh = ChunkMesh::new();
            for _ in 0..quads {
                mesh.push_quad([0; 3], Face::PosZ, FaceLook::new(grey(0.8), NO_TEXTURE));
            }
            mesh
        };
        let big = of_quads(1536);
        let small = of_quads(128);
        let empty = ChunkMesh::new();
        let elsewhere = [ORIGIN[0], ORIGIN[1] + 32, ORIGIN[2]];
        // The index buffer is one for all chunks, and there with none.
        let indices = INITIAL_INDEX_BYTES / 1024;
        let big_kib = indices + 12;
        let both_kib = indices + 24;
        assert_eq!(chunks_kib(&mut target, &[]), indices);

        // A chunk out of view counts as much as one drawn, and the indices
        // once.
        let two = [with(ORIGIN, 1, &big), with(elsewhere, 1, &big)];
        assert_eq!(chunks_kib(&mut target, &two), both_kib);
        assert_eq!(chunks_kib(&mut target, &two[..1]), big_kib);

        // Under half of the buffer: a new one, of its size.
        let shrunk = [with(ORIGIN, 2, &small)];
        assert_eq!(chunks_kib(&mut target, &shrunk), indices + 1);
        assert_eq!(chunks_kib(&mut target, &shrunk), indices + 1);

        // Growing again goes to the next power of two, as any buffer that only
        // grows: 16 KiB of records for 12.
        assert_eq!(
            chunks_kib(&mut target, &[with(ORIGIN, 3, &big)]),
            indices + 16
        );
        assert_eq!(chunks_kib(&mut target, &[with(ORIGIN, 4, &empty)]), indices);
        assert!(target.meshes.chunks[&ORIGIN].records.is_none());

        // A chunk of cubes counts too.
        let cubes = [CubeInstance {
            center: [-3.5, -0.5, -7.5],
            size: 1.0,
            color: [0.5; 3],
            textures: [NO_TEXTURE; 6],
        }];
        let as_cubes = SceneChunk {
            origin: ORIGIN,
            size: 32,
            version: 5,
            geometry: ChunkGeometry::Cubes(&cubes),
        };
        assert_eq!(chunks_kib(&mut target, &[as_cubes]), indices + 1);
        assert_eq!(chunks_kib(&mut target, &[]), indices);
    }

    #[test]
    fn a_chunk_uploaded_first_is_still_drawn_after_a_larger_one_grew_the_indices() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let small = block_mesh(&[[0, 0, 0]], grey(0.8));
        // One quad more than the index buffer is made for, the last one at a
        // place of its own: it is drawn only if the new buffer is filled past
        // the old one's end.
        let held = INITIAL_INDEX_BYTES / QUAD_INDEX_BYTES;
        let mut large = ChunkMesh::new();
        let look = FaceLook::new(grey(0.8), NO_TEXTURE);
        for _ in 0..held {
            large.push_quad([0; 3], Face::PosZ, look);
        }
        large.push_quad([4, 0, 0], Face::PosZ, look);
        let above = [ORIGIN[0], ORIGIN[1] + 2, ORIGIN[2]];

        draw_on(&mut target, &[with(ORIGIN, 1, &small)]);
        assert_eq!(target.meshes.indices.buffer.capacity(), INITIAL_INDEX_BYTES);
        let scene = [with(ORIGIN, 1, &small), with(above, 1, &large)];
        let (rgba, uploads) = draw_on(&mut target, &scene);
        assert_eq!(uploads, 1);
        assert_eq!(
            target.meshes.indices.buffer.capacity(),
            2 * INITIAL_INDEX_BYTES
        );
        assert!(block_is_drawn(&rgba, ORIGIN, [0, 0, 0]));
        assert!(block_is_drawn(&rgba, above, [0, 0, 0]));
        assert!(block_is_drawn(&rgba, above, [4, 0, 0]));
    }

    #[test]
    fn a_mesh_that_grows_and_then_shrinks_is_drawn_from_its_new_buffer() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let small = block_mesh(&[[0, 0, 0]], grey(0.8));
        let cells: Vec<[i64; 3]> = (0..4).map(|i| [i * 2, 0, 0]).collect();
        let big = block_mesh(&cells, grey(0.8));
        // At a place of its own, so the old records would show.
        let last = block_mesh(&[[6, 0, 0]], grey(0.8));
        let capacity = |target: &crate::Offscreen| {
            let records = target.meshes.chunks[&ORIGIN].records.as_ref();
            records.expect("a mesh").buffer.capacity()
        };

        draw_on(&mut target, &[with(ORIGIN, 1, &small)]);
        // A block's 6 records of 8 bytes, and then 24 of them, rounded up.
        assert_eq!(capacity(&target), 48);
        let (rgba, uploads) = draw_on(&mut target, &[with(ORIGIN, 2, &big)]);
        assert_eq!(uploads, 1);
        assert_eq!(capacity(&target), 256);
        for &cell in &cells {
            assert!(block_is_drawn(&rgba, ORIGIN, cell), "{cell:?}");
        }

        let (rgba, _) = draw_on(&mut target, &[with(ORIGIN, 3, &last)]);
        assert_eq!(capacity(&target), 48);
        assert!(block_is_drawn(&rgba, ORIGIN, [6, 0, 0]));
        for cell in [[0, 0, 0], [2, 0, 0], [4, 0, 0]] {
            assert!(!block_is_drawn(&rgba, ORIGIN, cell), "{cell:?}");
        }
    }

    /// The camera that looks straight at the middle of the `face` of the
    /// rectangle of `size` blocks at `cell` of a chunk at [`ORIGIN`], from 4
    /// blocks away, so that no other face of those blocks is in front.
    fn head_on(cell: [u8; 3], size: [u8; 3], face: Face) -> crate::SceneCamera {
        let normal = Vec3::from(face.normal().map(|c| c as f32));
        let middle = Vec3::from(
            [0, 1, 2].map(|a| ORIGIN[a] as f32 + f32::from(cell[a]) + f32::from(size[a]) / 2.0),
        );
        crate::SceneCamera {
            position: middle + normal * 4.5,
            // The camera looks along −Z.
            rotation: Quat::from_rotation_arc(Vec3::NEG_Z, -normal),
            fov_y: 70.0_f32.to_radians(),
        }
    }

    #[test]
    fn a_rectangle_draws_the_pixels_of_the_cubes_it_covers() {
        const SIZE: u32 = 128;
        // Not one of the steps a mesh keeps, so both take the rounded one.
        let color = FaceLook::new([0.6, 0.3, 0.1], NO_TEXTURE);
        for face in Face::ALL {
            // 3, 4 and 5 blocks along x, y and z, so that two swapped sizes
            // show, ending at the chunk's far corner.
            let mut size = [3, 4, 5];
            size[face.axis()] = 1;
            let cell = size.map(|size| 32 - size);
            let mut mesh = ChunkMesh::new();
            mesh.push_rect(cell, size, face, color);

            let mut cubes = Vec::new();
            for x in cell[0]..32 {
                for y in cell[1]..32 {
                    for z in cell[2]..32 {
                        let at = [x, y, z];
                        cubes.push(CubeInstance {
                            center: [0, 1, 2].map(|a| ORIGIN[a] as f32 + f32::from(at[a]) + 0.5),
                            size: 1.0,
                            color: color.color(),
                            textures: [NO_TEXTURE; 6],
                        });
                    }
                }
            }
            assert_eq!(cubes.len(), size.iter().map(|&s| usize::from(s)).product());

            let camera = head_on(cell, size, face);
            let chunks = [with(ORIGIN, 1, &mesh)];
            let mut target = offscreen(SIZE, SIZE);
            let (meshed, _) = render_frame(&mut target, &scene(camera, &[], &chunks));
            let mut target = offscreen(SIZE, SIZE);
            let (from_cubes, _) = render_frame(&mut target, &scene(camera, &cubes, &[]));
            let worst = worst_difference(&meshed, &from_cubes);
            assert!(worst <= 1, "{face:?}: the pictures differ by {worst}");
            let drawn = meshed
                .chunks_exact(4)
                .filter(|p| p[..] != CLEAR_BYTES)
                .count();
            assert!(drawn > 500, "{face:?}: {drawn} pixels drawn");
        }
    }

    #[test]
    fn an_empty_mesh_draws_nothing_and_counts_as_an_upload() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let empty = ChunkMesh::new();
        let scene = [with(ORIGIN, 1, &empty)];
        let (rgba, uploads) = draw_on(&mut target, &scene);
        assert_all_pixels_near(&rgba, CLEAR_BYTES, 1);
        assert_eq!(uploads, 1);
        let (_, uploads) = draw_on(&mut target, &scene);
        assert_eq!(uploads, 0);

        // A mesh that becomes empty is not drawn from its old buffers.
        let mesh = block_mesh(&[[0, 0, 0]], grey(0.8));
        let (rgba, _) = draw_on(&mut target, &[with(ORIGIN, 2, &mesh)]);
        assert!(block_is_drawn(&rgba, ORIGIN, [0, 0, 0]));
        let (rgba, uploads) = draw_on(&mut target, &[with(ORIGIN, 3, &empty)]);
        assert_all_pixels_near(&rgba, CLEAR_BYTES, 1);
        assert_eq!(uploads, 1);
    }

    #[test]
    fn each_chunk_is_drawn_at_its_own_origin_with_an_empty_one_between() {
        // Three chunks in origin order; the middle one has nothing to draw, so
        // the third must take the second instance of the origin buffer, not
        // the third.
        let mut target = offscreen(WIDTH, HEIGHT);
        let mesh = block_mesh(&[[0, 0, 0]], grey(0.8));
        let empty = ChunkMesh::new();
        let left = [-3, 0, -6];
        let middle = [0, 0, -6];
        let right = [2, 0, -6];
        let scene = [
            with(left, 1, &mesh),
            with(middle, 1, &empty),
            with(right, 1, &mesh),
        ];
        let (rgba, uploads) = draw_on(&mut target, &scene);
        assert_eq!(uploads, 3);
        assert!(block_is_drawn(&rgba, left, [0, 0, 0]));
        assert!(!block_is_drawn(&rgba, middle, [0, 0, 0]));
        assert!(block_is_drawn(&rgba, right, [0, 0, 0]));
    }

    #[test]
    fn more_chunks_than_the_first_origin_buffer_holds_are_all_drawn() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let mesh = block_mesh(&[[0, 0, 0]], grey(0.8));
        // A grid of 11 by 3 blocks in view at z = -11, where the view is 15
        // blocks wide.
        let count = INITIAL_CHUNKS as i64 * 2 + 1;
        let origins: Vec<[i64; 3]> = (0..count).map(|i| [i % 11 - 5, i / 11 - 1, -12]).collect();
        let scene: Vec<SceneChunk<'_>> = origins.iter().map(|&o| with(o, 1, &mesh)).collect();
        let (rgba, _) = draw_on(&mut target, &scene);
        // The ends and the middle: with one origin wrong, one of them is
        // not where it should be.
        for i in [0, count as usize / 2, count as usize - 1] {
            assert!(block_is_drawn(&rgba, origins[i], [0, 0, 0]), "chunk {i}");
        }
    }

    #[test]
    fn the_triangle_gauge_counts_cubes_and_meshes() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let loose = [CubeInstance {
            center: [0.0, 0.0, -9.0],
            size: 1.0,
            color: [0.5; 3],
            textures: [NO_TEXTURE; 6],
        }];
        let chunk_cubes = [CubeInstance {
            center: [0.0, 0.0, -9.0],
            size: 1.0,
            color: [0.5; 3],
            textures: [NO_TEXTURE; 6],
        }; 2];
        let two = block_mesh(&[[0, 0, 0], [2, 0, 0]], grey(0.8));
        let chunks = [
            with(ORIGIN, 1, &two),
            SceneChunk {
                // A box that holds the cubes, which are in view.
                origin: [-16, -16, -32],
                size: 32,
                version: 1,
                geometry: ChunkGeometry::Cubes(&chunk_cubes),
            },
        ];
        let frame =
            |target: &mut crate::Offscreen, cubes: &[CubeInstance], chunks: &[SceneChunk<'_>]| {
                let (_, metrics) = render_frame(
                    target,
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
                );
                gauge(&metrics, RENDER_TRIANGLES)
            };
        // 1 loose cube, 2 cubes of a chunk and a mesh of 2 blocks: 12 each.
        assert_eq!(frame(&mut target, &loose, &chunks), 12 * (1 + 2 + 2));
        // The same scene again: nothing was uploaded, and it still draws.
        assert_eq!(frame(&mut target, &loose, &chunks), 12 * 5);
        assert_eq!(frame(&mut target, &[], &chunks[..1]), 24);
        assert_eq!(frame(&mut target, &[], &[]), 0);
    }

    /// The reference image of the wireframe: `tests/golden/wireframe.png`.
    ///
    /// A loose cube and a culled mesh of an L of five blocks (an arm of three
    /// along X and one of three up, sharing the corner), at 320x180, seen from
    /// low and to the right so that the arms' top faces are at a grazing
    /// angle, with the wireframe on. The mesh shows only the faces no block
    /// hides, so no edge appears between two blocks of the L; the cube shows
    /// all six of its faces' edges that face the camera. The picture is the
    /// edge function of the shaders, the light and the view together; changing
    /// any of them for good means a new reference, which the owner accepts.
    #[test]
    fn wireframe() {
        const GOLDEN_WIDTH: u32 = 320;
        const GOLDEN_HEIGHT: u32 = 180;
        let mut target = offscreen(GOLDEN_WIDTH, GOLDEN_HEIGHT);
        set_wireframe(&mut target, Wireframe::On);
        let mesh = block_mesh(
            &[[0, 0, 0], [1, 0, 0], [2, 0, 0], [0, 1, 0], [0, 2, 0]],
            [0.8, 0.45, 0.2].map(srgb_to_linear),
        );
        let [r, g, b] = [0.3, 0.5, 0.85].map(srgb_to_linear);
        let cube = [CubeInstance {
            center: [4.5, 0.5, 1.0],
            size: 1.0,
            color: [r, g, b],
            textures: [NO_TEXTURE; 6],
        }];
        let chunks = [with([0, 0, 0], 1, &mesh)];
        target
            .render(
                &Scene {
                    clear: [0.1, 0.1, 0.12].map(srgb_to_linear),
                    light: crate::SceneLight::default(),
                    sky: None,
                    camera: looking_at(Vec3::new(5.5, 1.7, 4.0), Vec3::new(2.3, 1.2, 0.5)),
                    cubes: &cube,
                    chunks: &chunks,
                    boxes: &[],
                    crosshair: None,
                },
                None,
                &mut hive_diagnostics::Metrics::new(),
            )
            .expect("render");
        assert_matches_golden("wireframe", GOLDEN_WIDTH, GOLDEN_HEIGHT, &read(&target));
    }

    /// The reference image of the x-ray view: `tests/golden/wireframe_xray.png`.
    ///
    /// A naive mesh of two blocks side by side (12 quads: each block's six
    /// faces, so the two that face each other between them are in the mesh),
    /// at 320x180, seen from above, in front and to the right, with the
    /// wireframe at `x-ray`. The three visible faces of each block show black
    /// edges; the faces behind them, and the face between the blocks, show
    /// grey ones through the front. The picture is the x-ray pipeline's depth
    /// test and bias, the edge function and the light together; changing any
    /// of them for good means a new reference, which the owner accepts.
    #[test]
    fn wireframe_xray() {
        const GOLDEN_WIDTH: u32 = 320;
        const GOLDEN_HEIGHT: u32 = 180;
        let mut target = offscreen(GOLDEN_WIDTH, GOLDEN_HEIGHT);
        set_wireframe(&mut target, Wireframe::XRay);
        let mesh = naive_block_mesh(
            &[[0, 0, 0], [1, 0, 0]],
            [0.8, 0.45, 0.2].map(srgb_to_linear),
        );
        assert_eq!(mesh.quad_count(), 12);
        let chunks = [with([0, 0, 0], 1, &mesh)];
        target
            .render(
                &Scene {
                    clear: [0.1, 0.1, 0.12].map(srgb_to_linear),
                    light: crate::SceneLight::default(),
                    sky: None,
                    camera: looking_at(Vec3::new(2.7, 2.0, 3.0), Vec3::new(1.0, 0.5, 0.5)),
                    cubes: &[],
                    chunks: &chunks,
                    boxes: &[],
                    crosshair: None,
                },
                None,
                &mut hive_diagnostics::Metrics::new(),
            )
            .expect("render");
        assert_matches_golden(
            "wireframe_xray",
            GOLDEN_WIDTH,
            GOLDEN_HEIGHT,
            &read(&target),
        );
    }

    #[test]
    fn x_ray_draws_each_chunk_at_its_own_origin_with_an_empty_one_between() {
        // As `each_chunk_is_drawn_at_its_own_origin_with_an_empty_one_between`,
        // for the x-ray pass, which walks the chunks by the same function as
        // the fill: the picture with the empty chunk is the picture without it.
        let mesh = naive_block_mesh(&[[0, 0, 0], [1, 0, 0]], grey(0.8));
        let empty = ChunkMesh::new();
        let camera = looking_at(Vec3::new(1.0, 2.0, 1.0), Vec3::new(-0.5, -1.0, -8.0));
        let picture = |chunks: &[SceneChunk<'_>]| {
            let mut target = offscreen(WIDTH, HEIGHT);
            set_wireframe(&mut target, Wireframe::XRay);
            render_frame(&mut target, &scene(camera, &[], chunks)).0
        };
        let left = [-3, 0, -8];
        let right = [2, 0, -8];
        let without = picture(&[with(left, 1, &mesh), with(right, 1, &mesh)]);
        let with_empty = picture(&[
            with(left, 1, &mesh),
            with([0, 0, -8], 1, &empty),
            with(right, 1, &mesh),
        ]);
        assert_eq!(with_empty, without);
        // And both chunks are drawn: the picture is not the clear color.
        let drawn = without
            .chunks_exact(4)
            .filter(|p| p[..] != CLEAR_BYTES)
            .count();
        assert!(drawn > 100, "{drawn} pixels drawn");
    }

    #[test]
    fn the_naive_mesh_shows_its_inner_face_in_x_ray_and_the_culling_mesh_does_not() {
        // Two touching blocks seen from the front, a little above: the face
        // between them is hidden by the front faces. In `x-ray` the naive
        // mesh's two quads there show as grey edges; the culling mesh has no
        // face there, so its picture has fewer grey pixels.
        let camera = looking_at(Vec3::new(2.0, 2.4, 2.0), Vec3::new(1.0, 0.5, 0.5));
        let grey_pixels = |mesh: &ChunkMesh| {
            let mut target = offscreen(WIDTH, HEIGHT);
            set_wireframe(&mut target, Wireframe::XRay);
            let chunks = [with([0, 0, 0], 1, mesh)];
            let (rgba, _) = render_frame(&mut target, &scene(camera, &[], &chunks));
            let grey = crate::test_support::linear_to_srgb_byte(0.35);
            rgba.chunks_exact(4)
                .filter(|p| p[..3].iter().all(|&c| c.abs_diff(grey) <= 12))
                .count()
        };
        let cells = [[0, 0, 0], [1, 0, 0]];
        let color = [0.9, 0.1, 0.1];
        let naive = grey_pixels(&naive_block_mesh(&cells, color));
        let culled = grey_pixels(&block_mesh(&cells, color));
        assert!(
            naive > culled,
            "{naive} grey pixels naive, {culled} culling"
        );
    }

    #[test]
    fn the_triangle_gauge_does_not_count_the_x_ray_pass() {
        let mesh = naive_block_mesh(&[[0, 0, 0], [1, 0, 0]], grey(0.8));
        let chunks = [with(ORIGIN, 1, &mesh)];
        let mut triangles = Vec::new();
        for wireframe in [Wireframe::Off, Wireframe::XRay] {
            let mut target = offscreen(WIDTH, HEIGHT);
            set_wireframe(&mut target, wireframe);
            let (_, metrics) = render_frame(&mut target, &scene(origin_camera(), &[], &chunks));
            triangles.push(gauge(&metrics, RENDER_TRIANGLES));
        }
        assert_eq!(triangles, [24, 24]);
    }
}
