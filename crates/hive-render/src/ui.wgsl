// The egui painter's shader (ADR 0006).
//
// Adapted from `egui.wgsl` of egui-wgpu 0.38.1, by Emil Ernerfeldt and the egui
// contributors, MIT OR Apache-2.0 (https://github.com/emilk/egui). Dropped: the
// dithering and the software texture filtering, which a debug panel does not
// need and which make the output depend on a flag. Kept: the two fragment entry
// points, which differ only in the color space of the target.

struct Locals {
    // The target's size in egui points (pixels / pixels_per_point).
    screen_size: vec2<f32>,
    // Pads the uniform to 16 bytes, the size every backend binds without fuss.
    padding: vec2<f32>,
};
@group(0) @binding(0) var<uniform> r_locals: Locals;

struct VertexOutput {
    @location(0) tex_coord: vec2<f32>,
    @location(1) color: vec4<f32>, // gamma, premultiplied alpha, 0-1
    @builtin(position) position: vec4<f32>,
};

// 0-1 linear from 0-1 sRGB gamma.
fn linear_from_gamma_rgb(srgb: vec3<f32>) -> vec3<f32> {
    let cutoff = srgb < vec3<f32>(0.04045);
    let lower = srgb / vec3<f32>(12.92);
    let higher = pow((srgb + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4));
    return select(higher, lower, cutoff);
}

// The vertex color is egui's `Color32`, four bytes (r, g, b, a) in one u32.
fn unpack_color(color: u32) -> vec4<f32> {
    return vec4<f32>(
        f32(color & 255u),
        f32((color >> 8u) & 255u),
        f32((color >> 16u) & 255u),
        f32((color >> 24u) & 255u),
    ) / 255.0;
}

fn position_from_screen(screen_pos: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(
        2.0 * screen_pos.x / r_locals.screen_size.x - 1.0,
        1.0 - 2.0 * screen_pos.y / r_locals.screen_size.y,
        0.0,
        1.0,
    );
}

@vertex
fn vs_main(
    @location(0) a_pos: vec2<f32>,
    @location(1) a_tex_coord: vec2<f32>,
    @location(2) a_color: u32,
) -> VertexOutput {
    var out: VertexOutput;
    out.tex_coord = a_tex_coord;
    out.color = unpack_color(a_color);
    out.position = position_from_screen(a_pos);
    return out;
}

@group(1) @binding(0) var r_tex_color: texture_2d<f32>;
@group(1) @binding(1) var r_tex_sampler: sampler;

// For a target whose format is plain (not sRGB): egui's colors are designed for
// blending in gamma space, so they go out unchanged.
@fragment
fn fs_main_gamma_framebuffer(in: VertexOutput) -> @location(0) vec4<f32> {
    // egui's textures are plain `Rgba8Unorm`, not sRGB-aware.
    let tex_gamma = textureSample(r_tex_color, r_tex_sampler, in.tex_coord);
    return in.color * tex_gamma;
}

// For a target viewed as sRGB (the fallback when the surface cannot be viewed as
// plain): the hardware encodes what we return, so decode first. Blending then
// happens in linear space, and the panel looks a little different.
@fragment
fn fs_main_linear_framebuffer(in: VertexOutput) -> @location(0) vec4<f32> {
    let tex_gamma = textureSample(r_tex_color, r_tex_sampler, in.tex_coord);
    let out_color_gamma = in.color * tex_gamma;
    return vec4<f32>(linear_from_gamma_rgb(out_color_gamma.rgb), out_color_gamma.a);
}
