// The cube pipeline's shader: instanced, lit cubes with flat per-face normals.
//
// No vertex buffer: the 36 corners of a cube come from `vertex_index`, and one
// instance per cube comes from the instance buffer (`CubeInstance` in
// `scene.rs`, 32 bytes). The constants of the light are here, not in Rust, so
// that hot reload can tune them; the GPU test `a_cube_has_the_shade_the_shader_gives`
// mirrors them as copies, so a change made for good goes there too (and into
// the reference image).

struct Camera {
    // World space to clip space: reverse-Z, infinite far plane.
    view_projection: mat4x4<f32>,
};
@group(0) @binding(0) var<uniform> camera: Camera;

// The direction towards the sun, normalized.
const SUN_DIRECTION: vec3<f32> = normalize(vec3<f32>(0.3, 1.0, 0.5));
// Light that reaches every face, and the part that depends on the angle to the
// sun. Linear, so the colors below multiply in linear space and the sRGB view
// of the target does the encoding. `mesh.wgsl` copies all three constants: they
// must agree, so that a chunk looks the same drawn as cubes or as a mesh.
const AMBIENT: f32 = 0.25;
const DIFFUSE: f32 = 0.75;

struct Instance {
    @location(0) center: vec3<f32>,
    @location(1) size: f32,
    @location(2) color: vec4<f32>,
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
fn vs_main(@builtin(vertex_index) vertex: u32, instance: Instance) -> VertexOutput {
    // Six vertices a face, two counter-clockwise triangles; faces come in the
    // order +X, -X, +Y, -Y, +Z, -Z.
    let face = vertex / 6u;
    let corner = vertex % 6u;

    // For the positive face of axis i, the next two axes (cyclically) are
    // `across` and `up`, and across x up = the normal: seen from outside they
    // are right and up, so the order below is counter-clockwise. The negative
    // face swaps them to keep it so.
    let along = face / 2u;
    let negative = (face % 2u) == 1u;
    var across = axis((along + 1u) % 3u);
    var up = axis((along + 2u) % 3u);
    var normal = axis(along);
    if negative {
        let swap = across;
        across = up;
        up = swap;
        normal = -normal;
    }

    // Corners of the quad, as (-1 or +1) steps along `across` and `up`: the
    // triangles are (0, 1, 2) and (3, 4, 5) of
    // (-,-) (+,-) (+,+) (-,-) (+,+) (-,+).
    let right = corner == 1u || corner == 2u || corner == 4u;
    let top = corner == 2u || corner == 4u || corner == 5u;
    let step_across = select(-1.0, 1.0, right);
    let step_up = select(-1.0, 1.0, top);

    let world = instance.center + 0.5 * instance.size * (normal + step_across * across + step_up * up);
    var out: VertexOutput;
    out.position = camera.view_projection * vec4<f32>(world, 1.0);
    out.normal = normal;
    out.color = instance.color.rgb;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let light = AMBIENT + DIFFUSE * max(dot(in.normal, SUN_DIRECTION), 0.0);
    return vec4<f32>(in.color * light, 1.0);
}
