//! The engine's shaders: where their sources are, and how a running renderer
//! swaps one for a new source (hot reload).
//!
//! Each shader is embedded in the binary with `include_str!`, so a build
//! needs no file at run time and the web has the same sources. A debug
//! build also lists the path of each file, for a watcher on a machine that has
//! the source tree ([`SHADER_FILES`]).
//!
//! The engine's shaders and their reload live here, not in `hive-assets`: each
//! `.wgsl` file depends on the Rust layouts (vertices, uniforms, bindings)
//! beside it, so the two change together.

use std::fmt;

use crate::device::Gpu;
use crate::frame::Painters;

/// The cube shader as it was built into the binary.
pub(crate) const CUBE_SOURCE: &str = include_str!("cube.wgsl");

/// The chunk mesh shader as it was built into the binary.
pub(crate) const MESH_SOURCE: &str = include_str!("mesh.wgsl");

/// The shader of the boxes and the chunk borders as it was built into the
/// binary.
pub(crate) const LINES_SOURCE: &str = include_str!("lines.wgsl");

/// The sky's shader as it was built into the binary.
pub(crate) const SKY_SOURCE: &str = include_str!("sky.wgsl");

/// The crosshair's shader as it was built into the binary.
pub(crate) const CROSSHAIR_SOURCE: &str = include_str!("crosshair.wgsl");

/// The egui painter's shader as it was built into the binary.
pub(crate) const UI_SOURCE: &str = include_str!("ui.wgsl");

/// One engine shader that [`Renderer::reload_shader`](crate::Renderer::reload_shader)
/// can replace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShaderFile {
    /// The name `reload_shader` takes.
    pub name: &'static str,
    /// Where the source file was when this crate was compiled: the absolute
    /// path in the source tree. It exists only on the machine that built it,
    /// so a caller that watches it must expect it to be missing. `None` in a
    /// build without `debug_assertions`, so that a binary given to others does
    /// not carry the directories of the machine that built it.
    pub path: Option<&'static str>,
}

/// The [`ShaderFile::path`] of a file of this crate, a literal from `/src/` on.
macro_rules! source_path {
    ($file:literal) => {
        if cfg!(debug_assertions) {
            Some(concat!(env!("CARGO_MANIFEST_DIR"), $file))
        } else {
            None
        }
    };
}

/// Every shader file of this crate, so a file watcher knows what to watch and
/// a test that this list is complete (every `.wgsl` of the crate is in it)
/// catches a shader added and forgotten.
pub const SHADER_FILES: &[ShaderFile] = &[
    ShaderFile {
        name: "cube",
        path: source_path!("/src/cube.wgsl"),
    },
    ShaderFile {
        name: "mesh",
        path: source_path!("/src/mesh.wgsl"),
    },
    ShaderFile {
        name: "lines",
        path: source_path!("/src/lines.wgsl"),
    },
    ShaderFile {
        name: "sky",
        path: source_path!("/src/sky.wgsl"),
    },
    ShaderFile {
        name: "crosshair",
        path: source_path!("/src/crosshair.wgsl"),
    },
    ShaderFile {
        name: "ui",
        path: source_path!("/src/ui.wgsl"),
    },
];

/// Why a shader was not reloaded. The shader that was running keeps running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShaderError {
    /// No shader has this name; the names are those of [`SHADER_FILES`].
    Unknown(String),
    /// The source did not become a working shader. The message is the
    /// compiler's: one `line:column: text` per error, lines counted from 1 in
    /// the source given.
    Invalid(String),
}

impl fmt::Display for ShaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(name) => write!(f, "no shader is named {name:?}"),
            Self::Invalid(message) => write!(f, "invalid shader: {message}"),
        }
    }
}

impl std::error::Error for ShaderError {}

/// Compiles `source` for `device`. Errors are not returned here: wgpu reports
/// them to the device's error scope (see [`checked`]).
pub(crate) fn create_module(
    device: &wgpu::Device,
    label: &str,
    source: &str,
) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

/// Runs `build`, which makes a shader module and something from it (a
/// pipeline), inside a validation error scope, and returns both if the scope
/// caught no error, or [`ShaderError::Invalid`] if it caught one.
///
/// The message is the compiler's, `line:column: text` for each error, read
/// from the module's compilation info: the error wgpu puts in the scope for a
/// bad module says only that the module failed. An error with no place in the
/// source (a pipeline that needs an entry point the module lacks) has no such
/// message, and the scope's own text is used instead.
///
/// wgpu's error scopes belong to one thread, so the push and the pop happen on
/// the thread that awaits this; the compiler keeps the future there (the
/// guard is not `Send`).
pub(crate) async fn checked<T>(
    device: &wgpu::Device,
    build: impl FnOnce() -> (wgpu::ShaderModule, T),
) -> Result<(wgpu::ShaderModule, T), ShaderError> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let (module, made) = build();
    let Some(error) = scope.pop().await else {
        return Ok((module, made));
    };
    let located: Vec<String> = module
        .get_compilation_info()
        .await
        .messages
        .iter()
        .filter(|message| message.message_type == wgpu::CompilationMessageType::Error)
        .map(|message| match message.location {
            Some(at) => format!(
                "{}:{}: {}",
                at.line_number, at.line_position, message.message
            ),
            None => message.message.clone(),
        })
        .collect();
    Err(ShaderError::Invalid(if located.is_empty() {
        error.to_string()
    } else {
        located.join("\n")
    }))
}

/// Replaces the shader called `name` with `source`, if `source` works.
///
/// For `cube` and `mesh`, builds the module and its three pipelines (the fill,
/// the one with edges and the x-ray one) inside one error scope and swaps them
/// together; for `lines`, the module and its two pipelines (the chunk borders'
/// and the boxes'), swapped together; for `sky` and `crosshair`, the module and
/// the pipeline with it; for `ui`, the
/// module and the pipeline for `ui_format`, the format its pass draws in. `ui`
/// is checked for that format only: a source that lacks the entry point another
/// format would need still passes. That cannot happen while `ui_format` is
/// fixed for the renderer's life.
///
/// Nothing is swapped in unless everything is made without a validation error,
/// so a bad source leaves the old shader drawing.
pub(crate) async fn reload(
    gpu: &Gpu,
    painters: &mut Painters<'_>,
    ui_format: wgpu::TextureFormat,
    name: &str,
    source: &str,
) -> Result<(), ShaderError> {
    let Painters {
        cubes,
        meshes,
        lines,
        sky,
        crosshair,
        ui,
        ..
    } = painters;
    match name {
        "cube" => {
            let (_, pipelines) =
                checked(&gpu.device, || cubes.build_pipelines(&gpu.device, source)).await?;
            cubes.set_pipelines(pipelines);
        }
        "mesh" => {
            let (_, pipelines) =
                checked(&gpu.device, || meshes.build_pipelines(&gpu.device, source)).await?;
            meshes.set_pipelines(pipelines);
        }
        "lines" => {
            let (_, pipelines) =
                checked(&gpu.device, || lines.build_pipelines(&gpu.device, source)).await?;
            lines.set_pipelines(pipelines);
        }
        "sky" => {
            let (_, pipeline) =
                checked(&gpu.device, || sky.build_pipeline(&gpu.device, source)).await?;
            sky.set_pipeline(pipeline);
        }
        "crosshair" => {
            let (_, pipeline) = checked(&gpu.device, || {
                crosshair.build_pipeline(&gpu.device, source)
            })
            .await?;
            crosshair.set_pipeline(pipeline);
        }
        "ui" => {
            let built = checked(&gpu.device, || ui.build(&gpu.device, source, ui_format)).await?;
            ui.replace(ui_format, built);
        }
        _ => return Err(ShaderError::Unknown(name.to_owned())),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use egui::epaint::ClippedPrimitive;
    use egui::{Color32, Pos2, Rect};
    use hive_diagnostics::Metrics;

    use super::*;
    use crate::test_support::{
        CLEAR_BYTES, assert_all_pixels_near, block_mesh, clear_color, clear_scene, offscreen,
        origin_camera, read, set_wireframe,
    };
    use crate::{ChunkGeometry, CubeInstance, Offscreen, Scene, SceneChunk, UiFrame, Wireframe};

    const WIDTH: u32 = 64;
    const HEIGHT: u32 = 64;

    const RED: [u8; 4] = [255, 0, 0, 255];

    /// `source` with `from` replaced by `to`; fails if `from` is not there, so
    /// a shader edit cannot silently turn these tests into no-ops.
    fn edited(source: &str, from: &str, to: &str) -> String {
        assert!(source.contains(from), "{from:?} is not in the shader");
        source.replace(from, to)
    }

    /// The cube shader with a fragment stage that outputs constant red.
    fn red_cube_source() -> String {
        edited(
            CUBE_SOURCE,
            "return vec4<f32>(shade(in.normal, base_color(in.texture, in.uv, in.color)), 1.0);",
            "return vec4<f32>(1.0, 0.0, 0.0, 1.0);",
        )
    }

    /// The mesh shader with a fragment stage that outputs constant red.
    fn red_mesh_source() -> String {
        edited(
            MESH_SOURCE,
            "return vec4<f32>(shade(in.normal, base_color(in.texture, in.uv, in.color)), 1.0);",
            "return vec4<f32>(1.0, 0.0, 0.0, 1.0);",
        )
    }

    /// The egui shader with a gamma-target fragment stage that outputs red.
    fn red_ui_source() -> String {
        edited(
            UI_SOURCE,
            "return in.color * tex_gamma;",
            "return vec4<f32>(1.0, 0.0, 0.0, 1.0);",
        )
    }

    fn block_reload(target: &mut Offscreen, name: &str, source: &str) -> Result<(), ShaderError> {
        pollster::block_on(target.reload_shader(name, source))
    }

    fn cube_scene(cubes: &[CubeInstance]) -> Scene<'_> {
        Scene {
            clear: clear_color(),
            light: crate::SceneLight::default(),
            sky: None,
            camera: origin_camera(),
            cubes,
            chunks: &[],
            boxes: &[],
            crosshair: None,
        }
    }

    fn centre(rgba: &[u8]) -> [u8; 4] {
        let i = (((HEIGHT / 2) * WIDTH + WIDTH / 2) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    /// One cube straight ahead of the camera, so it covers the centre pixel.
    fn a_cube() -> [CubeInstance; 1] {
        [CubeInstance {
            center: [0.0, 0.0, -3.0],
            size: 1.0,
            color: [0.5; 3],
            textures: [hive_mesh::NO_TEXTURE; 6],
        }]
    }

    fn draw_cube(target: &mut Offscreen) -> Vec<u8> {
        let cubes = a_cube();
        target
            .render(&cube_scene(&cubes), None, &mut Metrics::new())
            .expect("render");
        read(target)
    }

    /// A 2 by 2 wall of blocks straight ahead of the camera, as a chunk mesh,
    /// so it covers the centre pixel.
    fn draw_mesh(target: &mut Offscreen) -> Vec<u8> {
        let mesh = block_mesh(&[[0, 0, 0], [1, 0, 0], [0, 1, 0], [1, 1, 0]], [0.5; 3]);
        let chunks = [SceneChunk {
            origin: [-1, -1, -5],
            size: 32,
            version: 1,
            geometry: ChunkGeometry::Mesh(&mesh),
        }];
        target
            .render(
                &Scene {
                    clear: clear_color(),
                    light: crate::SceneLight::default(),
                    sky: None,
                    camera: origin_camera(),
                    cubes: &[],
                    chunks: &chunks,
                    boxes: &[],
                    crosshair: None,
                },
                None,
                &mut Metrics::new(),
            )
            .expect("render");
        read(target)
    }

    /// An egui frame that paints a rectangle over the whole target, and the
    /// textures it needs the first time.
    fn full_rect_frame() -> (Vec<ClippedPrimitive>, egui::TexturesDelta, f32) {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_max(
                Pos2::ZERO,
                Pos2::new(WIDTH as f32, HEIGHT as f32),
            )),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ui.painter().rect_filled(
                Rect::from_min_max(Pos2::ZERO, Pos2::new(WIDTH as f32, HEIGHT as f32)),
                egui::CornerRadius::ZERO,
                Color32::from_rgb(10, 200, 30),
            );
        });
        let primitives =
            ctx.tessellate(std::mem::take(&mut output.shapes), output.pixels_per_point);
        (
            primitives,
            std::mem::take(&mut output.textures_delta),
            output.pixels_per_point,
        )
    }

    fn draw_ui(
        target: &mut Offscreen,
        primitives: &[ClippedPrimitive],
        mut textures: egui::TexturesDelta,
        pixels_per_point: f32,
    ) -> Vec<u8> {
        target
            .render(
                &clear_scene(clear_color()),
                Some(UiFrame {
                    primitives,
                    textures: &textures,
                    pixels_per_point,
                    unchanged: false,
                }),
                &mut Metrics::new(),
            )
            .expect("render");
        // The renderer applied them; egui panics if they are dropped unread.
        textures.clear();
        read(target)
    }

    #[test]
    fn the_listed_files_are_the_embedded_sources() {
        for (name, embedded) in [
            ("cube", CUBE_SOURCE),
            ("mesh", MESH_SOURCE),
            ("lines", LINES_SOURCE),
            ("sky", SKY_SOURCE),
            ("crosshair", CROSSHAIR_SOURCE),
            ("ui", UI_SOURCE),
        ] {
            let file = SHADER_FILES
                .iter()
                .find(|file| file.name == name)
                .expect("listed");
            assert_eq!(file.path.is_some(), cfg!(debug_assertions), "{name}");
            if let Some(path) = file.path {
                assert_eq!(fs::read_to_string(path).expect("readable"), embedded);
            }
        }
    }

    #[test]
    fn a_valid_cube_source_changes_the_picture() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let before = draw_cube(&mut target);
        assert_ne!(centre(&before), RED);

        block_reload(&mut target, "cube", &red_cube_source()).expect("valid source");
        let after = draw_cube(&mut target);
        assert_eq!(centre(&after), RED);
        // Only the cube changed: the background is still the clear color.
        assert_eq!(&after[..4], &CLEAR_BYTES);
    }

    #[test]
    fn reloading_the_embedded_cube_source_changes_nothing() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let before = draw_cube(&mut target);
        block_reload(&mut target, "cube", CUBE_SOURCE).expect("the shipped source");
        assert_eq!(draw_cube(&mut target), before);
    }

    #[test]
    fn a_cube_source_with_a_type_error_is_refused_and_the_old_one_draws() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let before = draw_cube(&mut target);

        let broken = edited(
            CUBE_SOURCE,
            "return vec4<f32>(shade(in.normal, base_color(in.texture, in.uv, in.color)), 1.0);",
            "return 1.0;",
        );
        let error = block_reload(&mut target, "cube", &broken).expect_err("type error");
        let ShaderError::Invalid(message) = &error else {
            panic!("expected Invalid, got {error:?}");
        };
        // The message says where: the compiler's own text.
        let line = 1 + broken
            .lines()
            .position(|l| l.contains("return 1.0;"))
            .unwrap();
        assert!(message.starts_with(&format!("{line}:")), "{message}");

        assert_eq!(draw_cube(&mut target), before);
    }

    #[test]
    fn a_cube_source_that_is_valid_wgsl_but_not_a_cube_shader_is_refused() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let before = draw_cube(&mut target);

        // A module with no `fs_main`: the module is fine, the pipeline is not.
        let no_fragment = edited(CUBE_SOURCE, "fn fs_main", "fn fragment_main");
        let error = block_reload(&mut target, "cube", &no_fragment).expect_err("no fs_main");
        assert!(matches!(error, ShaderError::Invalid(_)), "{error:?}");

        assert_eq!(draw_cube(&mut target), before);
    }

    /// Draws the two shaders' scene: the cube or the mesh wall.
    type DrawFn = fn(&mut Offscreen) -> Vec<u8>;

    #[test]
    fn a_source_missing_fs_wireframe_is_refused_and_both_pipelines_keep_drawing() {
        let shaders: [(&str, &str, DrawFn); 2] = [
            ("cube", CUBE_SOURCE, draw_cube),
            ("mesh", MESH_SOURCE, draw_mesh),
        ];
        for (name, source, draw) in shaders {
            let mut target = offscreen(WIDTH, HEIGHT);
            let off = draw(&mut target);
            set_wireframe(&mut target, Wireframe::On);
            let on = draw(&mut target);
            assert_ne!(on, off, "{name}: the wireframe draws edges");

            // The module is fine and `fs_main` is there; the edged pipeline is
            // the one that cannot be made, and with it the whole reload.
            let broken = edited(source, "fn fs_wireframe", "fn fragment_wireframe");
            let error = block_reload(&mut target, name, &broken).expect_err("no fs_wireframe");
            assert!(
                matches!(error, ShaderError::Invalid(_)),
                "{name}: {error:?}"
            );

            assert_eq!(draw(&mut target), on, "{name}: the edged pipeline changed");
            set_wireframe(&mut target, Wireframe::Off);
            assert_eq!(draw(&mut target), off, "{name}: the fill pipeline changed");
        }
    }

    #[test]
    fn a_source_missing_fs_xray_is_refused_and_the_three_pipelines_keep_drawing() {
        let shaders: [(&str, &str, DrawFn); 2] = [
            ("cube", CUBE_SOURCE, draw_cube),
            ("mesh", MESH_SOURCE, draw_mesh),
        ];
        for (name, source, draw) in shaders {
            let mut target = offscreen(WIDTH, HEIGHT);
            let off = draw(&mut target);
            set_wireframe(&mut target, Wireframe::On);
            let on = draw(&mut target);
            set_wireframe(&mut target, Wireframe::XRay);
            let xray = draw(&mut target);
            assert_ne!(xray, on, "{name}: x-ray draws grey edges");

            // `fs_main` and `fs_wireframe` are there; the x-ray pipeline is
            // the one that cannot be made, and with it the whole reload.
            let broken = edited(source, "fn fs_xray", "fn fragment_xray");
            let error = block_reload(&mut target, name, &broken).expect_err("no fs_xray");
            assert!(
                matches!(error, ShaderError::Invalid(_)),
                "{name}: {error:?}"
            );

            assert_eq!(
                draw(&mut target),
                xray,
                "{name}: the x-ray pipeline changed"
            );
            set_wireframe(&mut target, Wireframe::On);
            assert_eq!(draw(&mut target), on, "{name}: the edged pipeline changed");
            set_wireframe(&mut target, Wireframe::Off);
            assert_eq!(draw(&mut target), off, "{name}: the fill pipeline changed");
        }
    }

    #[test]
    fn a_valid_source_swaps_the_x_ray_pipeline_too() {
        let shaders: [(&str, &str, DrawFn); 2] = [
            ("cube", CUBE_SOURCE, draw_cube),
            ("mesh", MESH_SOURCE, draw_mesh),
        ];
        for (name, source, draw) in shaders {
            let mut target = offscreen(WIDTH, HEIGHT);
            set_wireframe(&mut target, Wireframe::XRay);
            let before = draw(&mut target);

            let changed = edited(
                source,
                "const XRAY_COLOR: vec3<f32> = vec3<f32>(0.35, 0.35, 0.35);",
                "const XRAY_COLOR: vec3<f32> = vec3<f32>(1.0, 1.0, 1.0);",
            );
            block_reload(&mut target, name, &changed).expect("valid source");
            let after = draw(&mut target);
            assert_ne!(after, before, "{name}: the x-ray edges did not change");
            // Only the grey edges changed: with the x-ray color white they
            // are lighter, and nothing else is.
            assert!(
                before.iter().zip(&after).all(|(b, a)| a >= b),
                "{name}: a channel is darker"
            );
        }
    }

    #[test]
    fn a_valid_source_swaps_the_edged_pipeline_too() {
        let shaders: [(&str, &str, DrawFn); 2] = [
            ("cube", CUBE_SOURCE, draw_cube),
            ("mesh", MESH_SOURCE, draw_mesh),
        ];
        for (name, source, draw) in shaders {
            let mut target = offscreen(WIDTH, HEIGHT);
            set_wireframe(&mut target, Wireframe::On);
            let before = draw(&mut target);

            let red = edited(
                source,
                "const EDGE_COLOR: vec3<f32> = vec3<f32>(0.0, 0.0, 0.0);",
                "const EDGE_COLOR: vec3<f32> = vec3<f32>(1.0, 0.0, 0.0);",
            );
            block_reload(&mut target, name, &red).expect("valid source");
            let after = draw(&mut target);
            let red_pixels = |rgba: &[u8]| {
                rgba.chunks_exact(4)
                    .filter(|p| p[0] > 200 && p[1] < 40 && p[2] < 40)
                    .count()
            };
            assert_eq!(red_pixels(&before), 0, "{name}");
            assert!(red_pixels(&after) > 20, "{name}: the edges are not red");
        }
    }

    #[test]
    fn a_valid_mesh_source_changes_the_picture_and_the_embedded_one_does_not() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let before = draw_mesh(&mut target);
        assert_ne!(centre(&before), RED);
        assert_ne!(centre(&before), CLEAR_BYTES);

        block_reload(&mut target, "mesh", MESH_SOURCE).expect("the shipped source");
        assert_eq!(draw_mesh(&mut target), before);

        block_reload(&mut target, "mesh", &red_mesh_source()).expect("valid source");
        let after = draw_mesh(&mut target);
        assert_eq!(centre(&after), RED);
        // The cube pipeline and the clear color are not touched.
        assert_eq!(&after[..4], &CLEAR_BYTES);
    }

    #[test]
    fn a_bad_mesh_source_is_refused_and_the_old_one_keeps_drawing() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let before = draw_mesh(&mut target);

        let broken = edited(
            MESH_SOURCE,
            "return vec4<f32>(shade(in.normal, base_color(in.texture, in.uv, in.color)), 1.0);",
            "return 1.0;",
        );
        let error = block_reload(&mut target, "mesh", &broken).expect_err("type error");
        let ShaderError::Invalid(message) = &error else {
            panic!("expected Invalid, got {error:?}");
        };
        let line = 1 + broken
            .lines()
            .position(|l| l.contains("return 1.0;"))
            .unwrap();
        assert!(message.starts_with(&format!("{line}:")), "{message}");

        // A module with no `vs_main`: the module is fine, the pipeline is not.
        let no_vertex = edited(MESH_SOURCE, "fn vs_main", "fn vertex_main");
        let error = block_reload(&mut target, "mesh", &no_vertex).expect_err("no vs_main");
        assert!(matches!(error, ShaderError::Invalid(_)), "{error:?}");

        assert_eq!(draw_mesh(&mut target), before);
    }

    #[test]
    fn a_lines_source_with_a_type_error_is_refused_and_a_bad_pipeline_too() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let broken = edited(
            LINES_SOURCE,
            "return vec4<f32>(BORDER_COLOR, 1.0);",
            "return 1.0;",
        );
        let error = block_reload(&mut target, "lines", &broken).expect_err("type error");
        assert!(matches!(error, ShaderError::Invalid(_)), "{error:?}");
        // A module with no `vs_main`: the module is fine, the pipeline is not.
        let no_vertex = edited(LINES_SOURCE, "fn vs_main", "fn vertex_main");
        let error = block_reload(&mut target, "lines", &no_vertex).expect_err("no vs_main");
        assert!(matches!(error, ShaderError::Invalid(_)), "{error:?}");
        block_reload(&mut target, "lines", LINES_SOURCE).expect("the shipped source");
    }

    #[test]
    fn a_valid_ui_source_changes_how_a_cached_pipeline_draws() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let (primitives, textures, ppp) = full_rect_frame();
        // The first frame builds and caches the pipeline for the format.
        let green = draw_ui(&mut target, &primitives, textures, ppp);
        assert_all_pixels_near(&green, [10, 200, 30, 255], 2);

        block_reload(&mut target, "ui", &red_ui_source()).expect("valid source");
        // The textures were set by the first frame and live in the painter;
        // egui sends them once.
        let red = draw_ui(
            &mut target,
            &primitives,
            egui::TexturesDelta::default(),
            ppp,
        );
        assert_all_pixels_near(&red, RED, 1);
    }

    #[test]
    fn a_ui_source_with_a_type_error_is_refused_and_the_old_one_draws() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let (primitives, textures, ppp) = full_rect_frame();
        draw_ui(&mut target, &primitives, textures, ppp);

        let broken = edited(UI_SOURCE, "return in.color * tex_gamma;", "return 1.0;");
        let error = block_reload(&mut target, "ui", &broken).expect_err("type error");
        assert!(matches!(error, ShaderError::Invalid(_)), "{error:?}");

        let still = draw_ui(
            &mut target,
            &primitives,
            egui::TexturesDelta::default(),
            ppp,
        );
        assert_all_pixels_near(&still, [10, 200, 30, 255], 2);
    }

    #[test]
    fn an_unknown_name_is_an_error() {
        let mut target = offscreen(WIDTH, HEIGHT);
        let error = block_reload(&mut target, "fog", CUBE_SOURCE).expect_err("no such shader");
        assert_eq!(error, ShaderError::Unknown("fog".to_owned()));
        assert!(error.to_string().contains("fog"));
    }

    #[test]
    fn an_error_scope_does_not_leak_out_of_a_failed_reload() {
        // After a refused source the device must still be usable and report no
        // stale error: a good reload right after succeeds.
        let mut target = offscreen(WIDTH, HEIGHT);
        let broken = edited(CUBE_SOURCE, "fn fs_main", "fn fragment_main");
        block_reload(&mut target, "cube", &broken).expect_err("refused");
        block_reload(&mut target, "cube", &red_cube_source()).expect("then accepted");
        assert_eq!(centre(&draw_cube(&mut target)), RED);
    }

    #[test]
    fn display_names_the_cause() {
        assert!(
            ShaderError::Unknown("x".into())
                .to_string()
                .contains("\"x\"")
        );
        assert!(
            ShaderError::Invalid("bad".into())
                .to_string()
                .contains("bad")
        );
    }
}
