// The mesh pipeline's shader: the quads of a chunk mesh (`MeshVertex` in
// `hive-mesh`, 32 bytes) lit like the instanced cubes of `cube.wgsl`.
//
// Two vertex buffers: the mesh's vertices, with positions relative to the
// chunk, and one instance per chunk drawn, its origin in world space (a draw
// call a chunk, with `first_instance` choosing which origin; the instance
// buffer is written every frame by `mesh.rs`). The indices are the mesh's own.

struct Camera {
    // World space to clip space: reverse-Z, infinite far plane.
    view_projection: mat4x4<f32>,
};
@group(0) @binding(0) var<uniform> camera: Camera;

// The light of `cube.wgsl`, constant for constant: the two shaders must agree
// so that a chunk looks the same drawn as cubes or as a mesh. The GPU test
// `a_meshed_block_draws_the_pixels_of_its_cube` and the three-mode screenshot
// test of `hive` catch a drift, and a change made for good goes in both
// shaders (and in the tests' copies, and the reference images).
const SUN_DIRECTION: vec3<f32> = normalize(vec3<f32>(0.3, 1.0, 0.5));
const AMBIENT: f32 = 0.25;
const DIFFUSE: f32 = 0.75;

struct Vertex {
    @location(0) position: vec3<f32>,
    // 0 to 5: +X, -X, +Y, -Y, +Z, -Z (`Face::index`), the order of `cube.wgsl`.
    @location(1) face: u32,
    @location(2) color: vec4<f32>,
    // Per instance: the chunk's minimum corner, in world space.
    @location(3) origin: vec3<f32>,
};

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) normal: vec3<f32>,
    @location(1) @interpolate(flat) color: vec3<f32>,
};

// The unit vector along axis 0 (x), 1 (y) or 2 (z).
fn axis(index: u32) -> vec3<f32> {
    return vec3<f32>(f32(index == 0u), f32(index == 1u), f32(index == 2u));
}

@vertex
fn vs_main(vertex: Vertex) -> VertexOutput {
    // Face 2i is +axis i and 2i + 1 is -axis i.
    let negative = (vertex.face % 2u) == 1u;
    let normal = select(1.0, -1.0, negative) * axis(vertex.face / 2u);

    var out: VertexOutput;
    out.position = camera.view_projection * vec4<f32>(vertex.origin + vertex.position, 1.0);
    out.normal = normal;
    out.color = vertex.color.rgb;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let light = AMBIENT + DIFFUSE * max(dot(in.normal, SUN_DIRECTION), 0.0);
    return vec4<f32>(in.color * light, 1.0);
}
