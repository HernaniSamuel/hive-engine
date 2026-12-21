// The line pipeline's shader: the chunk borders, 1 px lines in one flat color.
//
// The vertex buffer holds world-space positions (`[f32; 3]`, two a line, from
// `box_edges` in `lines.rs`) and the camera uniform is the cube pipeline's. The
// color is here, not in Rust, so that hot reload can tune it; the GPU tests of
// `lines.rs` mirror it as a copy, so a change made for good goes there too (and
// into the reference image).

struct Camera {
    // World space to clip space: reverse-Z, infinite far plane.
    view_projection: mat4x4<f32>,
};
@group(0) @binding(0) var<uniform> camera: Camera;

// Linear RGB, so the sRGB view of the target does the encoding; a warm yellow,
// which no block color of the sandbox is.
const BORDER_COLOR: vec3<f32> = vec3<f32>(1.0, 0.85, 0.1);

@vertex
fn vs_main(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return camera.view_projection * vec4<f32>(position, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return vec4<f32>(BORDER_COLOR, 1.0);
}
