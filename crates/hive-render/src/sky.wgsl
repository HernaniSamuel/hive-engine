// The sky's shader: one triangle over the whole target, drawn after the blocks
// and only where none is (`sky.rs` sets the depth test). For each pixel it
// takes the direction the camera looks through it and computes its color: the
// sky around the body bent as a point mass bends it, a gradient from the
// horizon to the zenith, the sun, the clouds, which pass in front of it, and
// the black hole, whose disc and ring are in front of them. `sky.rs` mirrors
// the uniform.

struct Sky {
    // xyz: the unit way the camera looks. w: the size of a pixel at distance 1.
    forward: vec4<f32>,
    // xyz: from the middle of the target to its right edge, at distance 1.
    right: vec4<f32>,
    // xyz: from the middle of the target to its top edge, at distance 1.
    up: vec4<f32>,
    // rgb: the clear color. w: how much of the sky covers it.
    clear: vec4<f32>,
    // rgb: the color of the horizon. w: how far the sky bends, in radii.
    horizon: vec4<f32>,
    // rgb: the color of the zenith. w: the grey of a cloud.
    zenith: vec4<f32>,
    // xyz: the unit direction towards the body. w: its radius, radians.
    body: vec4<f32>,
    // rgb: the body's color. w: 0 a sun, 1 a black hole.
    body_color: vec4<f32>,
    // xy: the camera's x and z over the size of a cell, less the drift, modulo
    // the noise's period (`sky.rs`). z: how far the layer is above the camera,
    // in cells. w: how much of the layer is cloud.
    clouds: vec4<f32>,
};

@group(0) @binding(0) var<uniform> sky: Sky;

const PI: f32 = 3.14159265;

// Under this angle from the body the pixel gives no plane to bend in, radians.
// Far under a pixel.
const NO_PLANE: f32 = 1e-4;

// The bend fades out before the point opposite the body: from 1 at
// FADE_FROM.x Einstein radii (at most FADE_FROM.y radians) to 0 at FADE_TO.x
// (at most FADE_TO.y radians). Tuned by eye on a CPU prototype, as are the
// constants below.
const FADE_FROM: vec2<f32> = vec2<f32>(4.0, 2.0);
const FADE_TO: vec2<f32> = vec2<f32>(8.0, 3.0);

// The sun's glow: its strength at the disc's edge, and the angle in which it
// falls by e, in radii.
const GLOW_STRENGTH: f32 = 0.5;
const GLOW_FALLOFF: f32 = 0.8;

// The black hole's ring: its strength, the angle of its middle and its half
// width, in radii.
const RING_STRENGTH: f32 = 1.3;
const RING_RADIUS: f32 = 1.15;
const RING_WIDTH: f32 = 0.12;

// The clouds are value noise: CLOUD_OCTAVES of it, each with cells half the
// size and half the weight of the one before. The first has cells of the size
// the scene gives.
const CLOUD_OCTAVES: u32 = 5u;

// The period of the noise, in cells of the first octave, the same as
// `NOISE_PERIOD` in `sky.rs`. A power of two: it masks the lattice.
const NOISE_PERIOD: u32 = 256u;

// An octave fades to its mean as a pixel's footprint grows between these, in
// its own cells: finer than that it would shimmer.
const FOOTPRINT_FADE: vec2<f32> = vec2<f32>(0.25, 1.0);

// There is cloud where the noise, 0..1, passes a threshold of THRESHOLD -
// THRESHOLD_PER_COVER * cover, over a width of CLOUD_EDGE.
const THRESHOLD: f32 = 0.75;
const THRESHOLD_PER_COVER: f32 = 0.62;
const CLOUD_EDGE: f32 = 0.12;

// The noise can pass the highest threshold and fail the lowest, so the ends of
// the cover are forced: under COVER_NONE_TO the clouds fade to none, over
// COVER_FULL_FROM the gaps close.
const COVER_NONE_TO: f32 = 0.1;
const COVER_FULL_FROM: f32 = 0.9;

// How much of what is behind a cloud hides.
const CLOUD_OPACITY: f32 = 0.95;

// Clouds fade with the distance, by exp(-1 / (CLOUD_REACH * |d.y|)).
const CLOUD_REACH: f32 = 15.0;

// Within this of the layer's height, in cells, the clouds fade: the plane is
// seen edge-on.
const EDGE_ON: f32 = 0.25;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    // Where in the target, -1..1, +y up.
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> Vertex {
    // (-1, -1), (3, -1), (-1, 3): one triangle that covers the whole target.
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: Vertex;
    out.ndc = corner * 2.0 - 1.0;
    // Depth 0 is infinity (reverse-Z).
    out.position = vec4<f32>(out.ndc, 0.0, 1.0);
    return out;
}

// The angle between two unit vectors. Not `acos` of the dot product, which
// loses all precision near 0, where the middle of the body is.
fn angle_between(a: vec3<f32>, b: vec3<f32>) -> f32 {
    return atan2(length(cross(a, b)), dot(a, b));
}

struct Bent {
    // The direction the light came from.
    source: vec3<f32>,
    // How many times larger than without the bend a pixel is there, 1 or more.
    stretch: f32,
};

// Where the light that arrives from `d` came from, `t` radians from the body:
// the lens equation of a point mass, at `t - e^2 / t` from the body in the
// same plane. A ray under `pixel` radians from the body, the angle of its
// pixel, is bent as one that far from it: nearer, the middle pixel alone would
// show another part of the sky than its neighbours.
fn bent(d: vec3<f32>, t: f32, pixel: f32) -> Bent {
    let e = sky.horizon.w * sky.body.w;
    if e <= 0.0 {
        return Bent(d, 1.0);
    }
    let from_body = max(t, pixel);
    let start = min(FADE_FROM.x * e, FADE_FROM.y);
    let end = min(FADE_TO.x * e, FADE_TO.y);
    let fade = 1.0 - smoothstep(start, end, from_body);
    // Also the end of the way near the point opposite the body, where there is
    // no plane either: `end` is under PI.
    if fade <= 0.0 {
        return Bent(d, 1.0);
    }
    let body = sky.body.xyz;
    // Across the body's direction, towards the pixel. At the very middle there
    // is no such way, and any one does: one that is not along the body's.
    var towards = d;
    if t < NO_PLANE {
        towards = select(
            vec3<f32>(1.0, 0.0, 0.0),
            vec3<f32>(0.0, 0.0, 1.0),
            abs(body.x) > 0.5,
        );
    }
    let across = normalize(towards - body * dot(towards, body));
    let angle = from_body - min(e * e / from_body, PI) * fade;
    let source = body * cos(angle) + across * sin(angle);
    return Bent(source, 1.0 + e * e / (from_body * from_body));
}

// A number in 0..1 for a point of the lattice of an octave, in `u32`
// arithmetic so that every GPU agrees (the PCG hash). The lattice repeats
// every NOISE_PERIOD cells of the first octave.
fn lattice(at: vec2<i32>, octave: u32) -> f32 {
    let p = vec2<u32>(at) & vec2<u32>((NOISE_PERIOD << octave) - 1u);
    // 12 bits for each axis, which the last octave fills.
    let key = p.x | (p.y << 12u) | (octave << 24u);
    let state = key * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    let hashed = (word >> 22u) ^ word;
    return f32(hashed >> 8u) / 16777216.0;
}

// The lattice's numbers around `p`, interpolated.
fn value_noise(p: vec2<f32>, octave: u32) -> f32 {
    let floored = floor(p);
    let f = p - floored;
    let u = f * f * (3.0 - 2.0 * f);
    let i = vec2<i32>(floored);
    let near = mix(lattice(i, octave), lattice(i + vec2<i32>(1, 0), octave), u.x);
    let far = mix(
        lattice(i + vec2<i32>(0, 1), octave),
        lattice(i + vec2<i32>(1, 1), octave),
        u.x,
    );
    return mix(near, far, u.y);
}

// The noise at `p`, in cells, 0..1 with a mean of 0.5, for a pixel that covers
// `footprint` cells.
fn cloud_noise(p: vec2<f32>, footprint: f32) -> f32 {
    var sum = 0.0;
    var total = 0.0;
    var weight = 1.0;
    var scale = 1.0;
    for (var octave = 0u; octave < CLOUD_OCTAVES; octave++) {
        let fade = smoothstep(FOOTPRINT_FADE.x, FOOTPRINT_FADE.y, footprint * scale);
        // A faded octave is not computed, and far away, where `p` is too large
        // for the lattice, all of them are.
        var value = 0.5;
        if fade < 1.0 {
            value = mix(value_noise(p * scale, octave), 0.5, fade);
        }
        sum += weight * value;
        total += weight;
        weight *= 0.5;
        scale *= 2.0;
    }
    return sum / total;
}

// How much of what is in the direction `d` the clouds hide, for a pixel that
// spans `pixel` radians, stretched `stretch` times by the bend.
fn cloud_amount(d: vec3<f32>, pixel: f32, stretch: f32) -> f32 {
    let height = sky.clouds.z;
    let cover = sky.clouds.w;
    // No cloud, or a ray that goes away from the layer or along it.
    if cover <= 0.0 || height * d.y <= 0.0 {
        return 0.0;
    }
    // The ray meets the plane after `reach` cells, and the pixel there is
    // longer along the view the flatter it meets it.
    let reach = height / d.y;
    let footprint = pixel * reach / abs(d.y) * stretch;
    let noise = cloud_noise(sky.clouds.xy + d.xz * reach, footprint);
    let threshold = THRESHOLD - THRESHOLD_PER_COVER * cover;
    var density = smoothstep(threshold, threshold + CLOUD_EDGE, noise);
    density = mix(density, 1.0, smoothstep(COVER_FULL_FROM, 1.0, cover));
    density *= smoothstep(0.0, COVER_NONE_TO, cover);
    let distance = exp(-1.0 / (CLOUD_REACH * abs(d.y)));
    let edge_on = smoothstep(0.0, EDGE_ON, abs(height));
    return CLOUD_OPACITY * density * distance * edge_on;
}

@fragment
fn fs_main(in: Vertex) -> @location(0) vec4<f32> {
    let d = normalize(
        sky.forward.xyz + in.ndc.x * sky.right.xyz + in.ndc.y * sky.up.xyz,
    );
    let radius = sky.body.w;
    let hole = sky.body_color.w;
    // The angle from the body to where the pixel looks, unbent: the disc and
    // the ring are where the body is seen.
    let t = angle_between(d, sky.body.xyz);
    // The angle a pixel spans there: smaller away from the middle.
    let pixel = sky.forward.w * dot(d, sky.forward.xyz);
    let bend = bent(d, t, pixel);

    let below = 1.0 - max(bend.source.y, 0.0);
    var color = mix(sky.horizon.rgb, sky.zenith.rgb, 1.0 - below * below * below);

    // With no radius there is no body, and no division by it.
    var disc = 0.0;
    if radius > 0.0 {
        disc = clamp((radius - t) / pixel + 0.5, 0.0, 1.0);
        let sun = 1.0 - hole;
        color = mix(color, sky.body_color.rgb, disc * sun);
        let glow = GLOW_STRENGTH * exp(-max(t - radius, 0.0) / (GLOW_FALLOFF * radius));
        color += sky.body_color.rgb * (glow * (1.0 - disc) * sun);
    }

    let cloud = cloud_amount(bend.source, pixel, bend.stretch);
    color = mix(color, vec3<f32>(sky.zenith.w), cloud);

    if radius > 0.0 {
        color = mix(color, vec3<f32>(0.0), disc * hole);
        let off = (t - RING_RADIUS * radius) / (RING_WIDTH * radius);
        color += sky.body_color.rgb * (RING_STRENGTH * exp(-off * off) * hole);
    }

    return vec4<f32>(mix(sky.clear.rgb, color, sky.clear.w), 1.0);
}
