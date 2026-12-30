// The mesh pipeline's shader: the faces of a chunk mesh (`MeshQuad` in
// `hive-mesh`, 8 bytes, ADR 0042) lit like the instanced cubes of `cube.wgsl`.
//
// The records are read from a storage buffer a chunk, and there is one vertex
// buffer: an instance per chunk drawn, its origin in world space (a draw call a
// chunk, with `first_instance` choosing which origin; the instance buffer is
// written every frame by `mesh.rs`). One index buffer, with the pattern of a
// quad, serves every chunk.

struct Camera {
    // World space to clip space: reverse-Z, infinite far plane.
    view_projection: mat4x4<f32>,
    // x: the size of a pixel at distance 1, in blocks, for this target and
    // field of view (`pixel_size` in `scene.rs`); the rest is unused.
    pixel: vec4<f32>,
    // xyz: the unit direction towards the light; w: its strength, 0 to 1
    // (`SceneLight` in `scene.rs`, which gives the default).
    light: vec4<f32>,
};
@group(0) @binding(0) var<uniform> camera: Camera;

// The blocks' texture array and the number of its layers in use (`textures.rs`):
// 0 with the setting off or with no textures, so no face is textured then.
struct Textures {
    layers: u32,
};
@group(1) @binding(0) var block_textures: texture_2d_array<f32>;
@group(1) @binding(1) var block_sampler: sampler;
@group(1) @binding(2) var<uniform> textures: Textures;

// The chunk's records, two words a face, bit 0 the lowest (ADR 0042, `MeshQuad`
// in `hive-mesh`, which packs them):
// - word 0: the block's x, y and z in the chunk (bits 0-4, 5-9, 10-14), the
//   face (15-17), the size less 1 along axis i + 1 (18-22) and along axis i + 2
//   (23-27) of a face of axis i, and the layer's high 4 bits (28-31);
// - word 1: red, green and blue as sRGB (0-7, 8-15, 16-23) and the layer's low
//   8 bits (24-31). The layer 4095 is none.
@group(2) @binding(0) var<storage, read> quads: array<vec2<u32>>;

// Where a point of a face falls in its texture, `u` to the right and `v` down
// as seen from outside: a side face's top row is towards +Y, the top face's
// towards -Z and the bottom face's towards +Z (the table of
// ARCHITECTURE.md). Whole and negative numbers are fine, the sampler repeats.
// `mesh.wgsl` and `cube.wgsl` copy this function: they must agree.
fn face_uv(face: u32, p: vec3<f32>) -> vec2<f32> {
    switch face {
        case 0u: {
            return vec2<f32>(-p.z, -p.y);
        }
        case 1u: {
            return vec2<f32>(p.z, -p.y);
        }
        case 2u: {
            return vec2<f32>(p.x, p.z);
        }
        case 3u: {
            return vec2<f32>(p.x, -p.z);
        }
        case 4u: {
            return vec2<f32>(p.x, -p.y);
        }
        default: {
            return vec2<f32>(-p.x, -p.y);
        }
    }
}

// The color of a face before the light: the texel of its texture, or `color`
// when `texture` is no layer in use. The sample is taken first and chosen with
// `select`, since WebGPU allows `textureSample` only in uniform control flow
// (an index past the array is clamped, not an error).
fn base_color(texture: u32, uv: vec2<f32>, color: vec3<f32>) -> vec3<f32> {
    let texel = textureSample(block_textures, block_sampler, uv, texture);
    return select(color, texel.rgb, texture < textures.layers);
}

// The light of `cube.wgsl`, constant for constant: the two shaders must agree
// so that a chunk looks the same drawn as cubes or as a mesh. The GPU test
// `a_meshed_block_draws_the_pixels_of_its_cube` and the screenshot tests of
// `hive` that compare the drawing modes catch a drift, and a change made for
// good goes in both shaders (and in the tests' copies, and the reference
// images).
const AMBIENT: f32 = 0.25;
const DIFFUSE: f32 = 0.75;

// The lit color of a face with `normal` and `color`: the light of `fs_main`
// and of `fs_wireframe`.
fn shade(normal: vec3<f32>, color: vec3<f32>) -> vec3<f32> {
    let facing = max(dot(normal, camera.light.xyz), 0.0);
    let light = AMBIENT + DIFFUSE * camera.light.w * facing;
    return color * light;
}

// How far a face's corners are moved outwards, along the two axes of the face,
// in pixels at the corner's distance (ADR 0040): where rectangles meet in a
// T-junction, rounding leaves single pixels of sky between them, and this hair
// of overlap closes them (measured in the ADR; `seam_tests.rs` counts the
// holes). `cube.wgsl` has the same constant: cubes and meshes must cover
// the same pixels.
const WIDEN: f32 = 1.0 / 32.0;

// The distances from an edge, in pixels, up to which it covers a fragment fully
// and from which it does not at all (see `edge_coverage`).
const EDGE_INNER: f32 = 0.5;
const EDGE_OUTER: f32 = 1.5;
// Keeps the two limits of `smoothstep` apart on a face seen edge-on, where the
// derivative is 0 (`smoothstep` is undefined when they are equal).
const MIN_WIDTH: f32 = 1e-6;
const EDGE_COLOR: vec3<f32> = vec3<f32>(0.0, 0.0, 0.0);
// The edges of hidden faces in `fs_xray`: mid grey, linear (about sRGB 0.63),
// so that it reads against the black of the visible edges and against the
// faces of any color.
const XRAY_COLOR: vec3<f32> = vec3<f32>(0.35, 0.35, 0.35);
// Less coverage than one level of an 8-bit channel is not drawn at all.
const XRAY_MIN_COVERAGE: f32 = 1.0 / 255.0;

// How much of the fragment the edges of its quad cover, 0 to 1. `quad` is the
// fragment's coordinate in the face's quad, (0, 0) to (1, 1), with the two
// triangles sharing the diagonal u = v. For each of the five edges the
// distance to it is measured in the quantity that is zero on it (u, v or
// u - v) and compared with how much that quantity changes across one pixel
// (`fwidthFine`): the edge covers the fragment fully within half a pixel and
// not at all past one and a half, a smooth border so that an adapter that
// rounds a derivative differently shades a pixel a little differently instead
// of flipping it. An edge shared by two faces is then about 2 px wide and a
// silhouette about 1 px. The four sides of the quad were moved `WIDEN` pixels
// outwards, so their distances are that much longer and the lines stay where
// they were; the diagonal was not moved. `cube.wgsl` has a copy of this function: the two must
// agree so that cubes and meshes draw the same edges.
//
// The derivatives are taken first, before any branch on the fragment's data:
// WebGPU computes them only in uniform control flow.
fn edge_coverage(quad: vec2<f32>) -> f32 {
    let diagonal = quad.x - quad.y;
    let width_u = max(fwidthFine(quad.x), MIN_WIDTH);
    let width_v = max(fwidthFine(quad.y), MIN_WIDTH);
    let width_d = max(fwidthFine(diagonal), MIN_WIDTH);
    let inner = EDGE_INNER + WIDEN;
    let outer = EDGE_OUTER + WIDEN;
    let along_u = 1.0 - smoothstep(inner * width_u, outer * width_u, min(quad.x, 1.0 - quad.x));
    let along_v = 1.0 - smoothstep(inner * width_v, outer * width_v, min(quad.y, 1.0 - quad.y));
    let across = 1.0 - smoothstep(EDGE_INNER * width_d, EDGE_OUTER * width_d, abs(diagonal));
    return max(max(along_u, along_v), across);
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) normal: vec3<f32>,
    @location(1) @interpolate(flat) color: vec3<f32>,
    // The corner's coordinate in its face's quad, 0 or 1 each, interpolated
    // across the face; only `fs_wireframe` reads it.
    @location(2) quad: vec2<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(flat) texture: u32,
};

// The unit vector along axis 0 (x), 1 (y) or 2 (z).
fn axis(index: u32) -> vec3<f32> {
    return vec3<f32>(f32(index == 0u), f32(index == 1u), f32(index == 2u));
}

// The linear values of the three sRGB channels of a record's second word, by
// the exact curve of IEC 61966-2-1, as `FaceLook::color` in `hive-mesh`: the
// two must agree, so that a mesh and a cube of one block look the same.
fn linear_color(word: u32) -> vec3<f32> {
    // Byte 0 first: red. Each byte over 255.
    let srgb = unpack4x8unorm(word).rgb;
    let low = srgb / 12.92;
    let high = pow((srgb + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(high, low, srgb <= vec3<f32>(0.04045));
}

@vertex
fn vs_main(
    // Per instance: the chunk's minimum corner, in world space.
    @location(0) origin: vec3<f32>,
    @builtin(vertex_index) index: u32,
) -> VertexOutput {
    // In an indexed draw `vertex_index` is the index read from the buffer plus
    // the draw's base vertex. The shared indices make quad `n` of the vertices
    // `4 n` to `4 n + 3`, whose corners are (-,-) (+,-) (+,+) (-,+), with the
    // triangles 0 1 2 and 0 2 3: the diagonal is u = v, as in `cube.wgsl`.
    // This holds while the draw's base vertex is a multiple of 4 (`mesh.rs`
    // draws with 0).
    let record = quads[index / 4u];
    let corner = index % 4u;
    let right = corner == 1u || corner == 2u;
    let top = corner == 2u || corner == 3u;

    let low = record.x;
    let cell = vec3<f32>(vec3<u32>(low, low >> 5u, low >> 10u) & vec3<u32>(31u));
    let face = (low >> 15u) & 7u;
    // Face 2i is +axis i and 2i + 1 is -axis i.
    let negative = (face % 2u) == 1u;
    let along = face / 2u;
    let normal = select(1.0, -1.0, negative) * axis(along);

    // The sizes are along the next two axes, cyclically, for either sign.
    var across = axis((along + 1u) % 3u);
    var up = axis((along + 2u) % 3u);
    let first = f32((low >> 18u) & 31u);
    let second = f32((low >> 23u) & 31u);
    let size = vec3<f32>(1.0) + first * across + second * up;

    // The face's `across` and `up` axes, by the rule of `CORNERS` in
    // `hive-mesh` (and of `cube.wgsl`): those two for a positive face, swapped
    // for a negative one.
    if negative {
        let swap = across;
        across = up;
        up = swap;
    }

    // The chunk-local corner, as `MeshQuad::corners` gives it: a positive face
    // lies on the far side of its blocks.
    let step = select(axis(along), vec3<f32>(0.0), negative)
        + f32(right) * across
        + f32(top) * up;
    let position = cell + step * size;

    // The corner is moved outwards after its own transform, in clip space, so
    // that a large world position does not round the movement away. `clip.w`
    // is the distance in front of the camera; a corner behind it is not moved.
    let clip = camera.view_projection * vec4<f32>(origin + position, 1.0);
    let outwards = select(-1.0, 1.0, right) * across + select(-1.0, 1.0, top) * up;
    let wide = outwards * max(clip.w, 0.0) * camera.pixel.x * WIDEN;

    var out: VertexOutput;
    out.position = clip + camera.view_projection * vec4<f32>(wide, 0.0);
    out.normal = normal;
    out.color = linear_color(record.y);
    // The chunk-local position, so a larger quad repeats its texture with no
    // new data. It moves with the corner, so texels stay in place.
    out.uv = face_uv(face, position + wide);
    // 4095, no texture, is past the layers of any array, so `base_color` takes
    // the color.
    out.texture = ((low >> 28u) << 8u) | (record.y >> 24u);
    out.quad = vec2<f32>(f32(right), f32(top));
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(shade(in.normal, base_color(in.texture, in.uv, in.color)), 1.0);
}

// The lit color, with the quad's edges in black over it.
@fragment
fn fs_wireframe(in: VertexOutput) -> @location(0) vec4<f32> {
    let coverage = edge_coverage(in.quad);
    let color = shade(in.normal, base_color(in.texture, in.uv, in.color));
    return vec4<f32>(mix(color, EDGE_COLOR, coverage), 1.0);
}

// The edges of a face that is hidden behind another, in grey, and nothing
// elsewhere: the pipeline blends the coverage as alpha over what is drawn. The
// coverage, and with it the derivatives, comes before the `discard`, which
// makes the control flow after it non-uniform.
@fragment
fn fs_xray(in: VertexOutput) -> @location(0) vec4<f32> {
    let coverage = edge_coverage(in.quad);
    if coverage < XRAY_MIN_COVERAGE {
        discard;
    }
    return vec4<f32>(XRAY_COLOR, coverage);
}
