// The crosshair's shader: rectangles in clip space, computed on the CPU in
// whole pixels (`crosshair.rs`), so there is no camera and no uniform.
//
// The vertex buffer holds the dark rectangles first and the colored ones after
// them, 12 vertices each, so the later ones cover the former and only a rim of
// the dark shows. The dark color is here, not in Rust, so that hot reload can
// tune it; the GPU tests of `crosshair.rs` mirror it as a copy.

// Linear RGB, nearly black: dark against a bright sky, whatever the crosshair's
// own color.
const EDGE_COLOR: vec3<f32> = vec3<f32>(0.01, 0.01, 0.01);

// The two dark rectangles, two triangles each.
const EDGE_VERTICES: u32 = 12u;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec3<f32>,
};

@vertex
fn vs_main(
    @builtin(vertex_index) index: u32,
    @location(0) position: vec2<f32>,
    @location(1) color: vec3<f32>,
) -> Vertex {
    var out: Vertex;
    // Depth 0 is infinity (reverse-Z); this draw tests and writes no depth.
    out.position = vec4<f32>(position, 0.0, 1.0);
    if index < EDGE_VERTICES {
        out.color = EDGE_COLOR;
    } else {
        out.color = color;
    }
    return out;
}

@fragment
fn fs_main(in: Vertex) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color, 1.0);
}
