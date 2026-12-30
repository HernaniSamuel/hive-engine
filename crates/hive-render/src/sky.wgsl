// The sky's shader: one triangle over the whole target, drawn after the blocks
// and only where none is (`sky.rs` sets the depth test). For each pixel it
// takes the direction the camera looks through it and computes its color: the
// sky around the body bent as a point mass bends it, a gradient from the
// horizon to the zenith, and the sun or the black hole. `sky.rs` mirrors the
// uniform.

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
    // rgb: the color of the zenith.
    zenith: vec4<f32>,
    // xyz: the unit direction towards the body. w: its radius, radians.
    body: vec4<f32>,
    // rgb: the body's color. w: 0 a sun, 1 a black hole.
    body_color: vec4<f32>,
};

@group(0) @binding(0) var<uniform> sky: Sky;

const PI: f32 = 3.14159265;

// Under this angle from the body there is no plane to bend in, radians. Far
// under a pixel.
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

// The direction the light that arrives from `d` came from, `t` radians from
// the body: the lens equation of a point mass, at `t - e^2 / t` from the body
// in the same plane.
fn bent(d: vec3<f32>, t: f32) -> vec3<f32> {
    let e = sky.horizon.w * sky.body.w;
    if e <= 0.0 || t < NO_PLANE {
        return d;
    }
    let start = min(FADE_FROM.x * e, FADE_FROM.y);
    let end = min(FADE_TO.x * e, FADE_TO.y);
    let fade = 1.0 - smoothstep(start, end, t);
    // Also the end of the way near the point opposite the body, where there is
    // no plane either: `end` is under PI.
    if fade <= 0.0 {
        return d;
    }
    let body = sky.body.xyz;
    let across = normalize(d - body * dot(d, body));
    let angle = t - min(e * e / t, PI) * fade;
    return body * cos(angle) + across * sin(angle);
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
    let source = bent(d, t);

    let below = 1.0 - max(source.y, 0.0);
    var color = mix(sky.horizon.rgb, sky.zenith.rgb, 1.0 - below * below * below);

    // With no radius there is no body, and no division by it.
    var disc = 0.0;
    if radius > 0.0 {
        // The angle a pixel spans there: smaller away from the middle.
        let pixel = sky.forward.w * dot(d, sky.forward.xyz);
        disc = clamp((radius - t) / pixel + 0.5, 0.0, 1.0);
        let sun = 1.0 - hole;
        color = mix(color, sky.body_color.rgb, disc * sun);
        let glow = GLOW_STRENGTH * exp(-max(t - radius, 0.0) / (GLOW_FALLOFF * radius));
        color += sky.body_color.rgb * (glow * (1.0 - disc) * sun);

        color = mix(color, vec3<f32>(0.0), disc * hole);
        let off = (t - RING_RADIUS * radius) / (RING_WIDTH * radius);
        color += sky.body_color.rgb * (RING_STRENGTH * exp(-off * off) * hole);
    }

    return vec4<f32>(mix(sky.clear.rgb, color, sky.clear.w), 1.0);
}
