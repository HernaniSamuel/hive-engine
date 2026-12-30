//! Helpers the GPU tests of this crate share.

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use glam::{Quat, Vec3};
use hive_diagnostics::{Instant, Metric, Metrics};
use hive_mesh::{BlockTable, ChunkMesh, ChunkView, CullingMesher, Mesher, NaiveMesher};
use hive_world::{BlockProperties, BlockTextures, ChunkPos, RegistryBuilder, World, WorldPos};

use crate::{
    Offscreen, RenderError, RenderSettings, Scene, SceneCamera, Wireframe, view_projection,
};

/// Held while a test creates its device. Creating many wgpu instances at once
/// (one per test thread, 16 on a typical desktop) intermittently deadlocks in
/// the graphics stack on the machine this was found on (every test thread stuck
/// before its first frame), so creation is serialized; running the tests is not.
static DEVICE_CREATION: Mutex<()> = Mutex::new(());

/// [`Offscreen::new`], one device creation at a time (see
/// [`DEVICE_CREATION`]). For tests of the error cases.
pub(crate) fn try_offscreen(width: u32, height: u32) -> Result<Offscreen, RenderError> {
    let _one_at_a_time = DEVICE_CREATION
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut target = pollster::block_on(Offscreen::new(width, height))?;
    // Borders off, so that a picture does not depend on the build profile
    // (`RenderSettings::default` turns them on in a debug build); a test of
    // the borders turns them on.
    target.apply_settings(&RenderSettings {
        chunk_borders: false,
        ..RenderSettings::default()
    });
    Ok(target)
}

/// Draws `target`'s next frames with `wireframe`, the borders off (as
/// [`try_offscreen`] leaves them, so that a picture does not depend on the
/// build profile).
pub(crate) fn set_wireframe(target: &mut Offscreen, wireframe: Wireframe) {
    target.apply_settings(&RenderSettings {
        chunk_borders: false,
        wireframe,
        ..RenderSettings::default()
    });
}

/// The linear value of an sRGB channel in 0..=1 (IEC 61966-2-1); the same
/// curve as `hive::Color::from_srgb`, repeated here because this crate cannot
/// depend on `hive`.
pub(crate) fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// An offscreen target. With no adapter at all, default or fallback, the test
/// fails naming it, instead of passing without testing anything.
pub(crate) fn offscreen(width: u32, height: u32) -> Offscreen {
    try_offscreen(width, height).unwrap_or_else(|e| {
        panic!(
            "GPU tests need a graphics adapter, or a software one (WARP on \
             Windows, lavapipe on Linux): {e}"
        )
    })
}

/// The target's pixels, RGBA, rows top to bottom.
pub(crate) fn read(target: &Offscreen) -> Vec<u8> {
    pollster::block_on(target.read_rgba8()).expect("readback")
}

/// The bytes of `Color::from_srgb(0.2, 0.4, 0.6)`.
pub(crate) const CLEAR_BYTES: [u8; 4] = [51, 102, 153, 255];

/// The linear clear color whose sRGB bytes are [`CLEAR_BYTES`].
pub(crate) fn clear_color() -> [f32; 3] {
    [0.2, 0.4, 0.6].map(srgb_to_linear)
}

/// Every pixel of `rgba` is within `tolerance` of `expected`, per channel.
pub(crate) fn assert_all_pixels_near(rgba: &[u8], expected: [u8; 4], tolerance: u8) {
    for (i, pixel) in rgba.chunks_exact(4).enumerate() {
        for (channel, (&got, &want)) in pixel.iter().zip(&expected).enumerate() {
            assert!(
                got.abs_diff(want) <= tolerance,
                "pixel {i}, channel {channel}: got {got}, expected {want} +-{tolerance}"
            );
        }
    }
}

/// The sRGB byte of a linear channel in 0..=1 (the inverse of
/// [`srgb_to_linear`], rounded), what the sRGB view of the target stores.
pub(crate) fn linear_to_srgb_byte(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let encoded = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round() as u8
}

/// A camera at the origin looking along −Z, 70 degrees of vertical field of
/// view (what `hive::Camera::default` is).
pub(crate) fn origin_camera() -> SceneCamera {
    SceneCamera {
        position: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        fov_y: 70.0_f32.to_radians(),
    }
}

/// The camera of `hive::Camera::look_at` (this crate cannot depend on
/// `hive`): at `position`, looking at `target`, no roll, the camera's X
/// horizontal. `target` must differ from `position` and not lie straight above
/// or below it.
pub(crate) fn looking_at(position: Vec3, target: Vec3) -> SceneCamera {
    let forward = (target - position).normalize();
    let right = forward.cross(Vec3::Y).normalize();
    let up = right.cross(forward);
    SceneCamera {
        position,
        rotation: Quat::from_mat3(&glam::Mat3::from_cols(right, up, -forward)),
        ..origin_camera()
    }
}

/// The pixel of a `size` target where `camera` shows `point` (rounded down), for
/// a point in front of the camera and in view.
pub(crate) fn pixel_of(camera: &SceneCamera, size: (u32, u32), point: [f32; 3]) -> (u32, u32) {
    let matrix = view_projection(camera, size.0 as f32 / size.1 as f32);
    let clip = matrix * Vec3::from(point).extend(1.0);
    let ndc = clip.truncate() / clip.w;
    let x = (ndc.x * 0.5 + 0.5) * size.0 as f32;
    let y = (0.5 - ndc.y * 0.5) * size.1 as f32;
    (x as u32, y as u32)
}

/// Renders `scene` on `target` as one frame and returns its pixels and the
/// metrics, with the frame closed so that the gauges can be read.
pub(crate) fn render_frame(target: &mut Offscreen, scene: &Scene<'_>) -> (Vec<u8>, Metrics) {
    let mut metrics = Metrics::new();
    target.render(scene, None, &mut metrics).expect("render");
    metrics.end_frame(Instant::now());
    (read(target), metrics)
}

/// The value a gauge had in the frame [`render_frame`] closed.
pub(crate) fn gauge(metrics: &Metrics, metric: Metric) -> u64 {
    metrics
        .gauges()
        .find(|&(found, _)| found == metric)
        .unwrap_or_else(|| panic!("{metric:?} is set every frame"))
        .1
        .last
}

/// The mesh of the chunk at `ChunkPos` (0, 0, 0) of a world with one stone
/// block of linear `color` at each of `cells` (chunk-local, each in `0..32`),
/// made by the face-culling mesher: six quads for a block that touches no
/// other, so the cells are meant to be apart.
pub(crate) fn block_mesh(cells: &[[i64; 3]], color: [f32; 3]) -> ChunkMesh {
    mesh_of_blocks(&CullingMesher, cells, color, None)
}

/// [`block_mesh`] made by the naive mesher: six quads for every block, the
/// faces between touching blocks included.
pub(crate) fn naive_block_mesh(cells: &[[i64; 3]], color: [f32; 3]) -> ChunkMesh {
    mesh_of_blocks(&NaiveMesher, cells, color, None)
}

/// The mesh of [`block_mesh`] with textured blocks: face `i` (in the order
/// +X, −X, +Y, −Y, +Z, −Z) shows layer `layers[i]`, and `color` where the
/// renderer has no such layer.
pub(crate) fn textured_block_mesh(
    cells: &[[i64; 3]],
    color: [f32; 3],
    layers: [usize; 6],
) -> ChunkMesh {
    mesh_of_blocks(&CullingMesher, cells, color, Some(layers))
}

/// The mesh `mesher` makes of the blocks of [`block_mesh`], textured as
/// [`textured_block_mesh`] says when `layers` is given.
fn mesh_of_blocks(
    mesher: &dyn Mesher,
    cells: &[[i64; 3]],
    color: [f32; 3],
    layers: Option<[usize; 6]>,
) -> ChunkMesh {
    let mut builder = RegistryBuilder::new();
    // A texture's layer is its place in the order of declaration, so declaring
    // up to the highest one asked for gives every layer its id.
    let textures = layers.map(|layers| {
        let ids: Vec<_> = (0..=layers.into_iter().max().unwrap_or(0))
            .map(|i| {
                builder
                    .register_texture(&format!("test:t{i}"))
                    .expect("a fresh registry takes a valid name")
            })
            .collect();
        let [pos_x, neg_x, pos_y, neg_y, pos_z, neg_z] = layers.map(|layer| ids[layer]);
        BlockTextures {
            pos_x,
            neg_x,
            pos_y,
            neg_y,
            pos_z,
            neg_z,
        }
    });
    let stone = builder
        .register(
            "test:stone",
            BlockProperties {
                color,
                opaque: true,
                textures,
            },
        )
        .expect("a fresh registry takes a valid name");
    let mut world = World::new(builder.build());
    for &[x, y, z] in cells {
        world
            .set_block(WorldPos::new(x, y, z), stone)
            .expect("the cell is inside the world");
    }
    let table = BlockTable::new(world.registry());
    let pos = ChunkPos::new(0, 0, 0).expect("the origin chunk exists");
    let view = ChunkView::new(&world, &table, pos).expect("the blocks made the chunk");
    let mut mesh = ChunkMesh::new();
    mesher.mesh(&view, &mut mesh);
    mesh
}

/// A scene of nothing but the clear color, seen from [`origin_camera`].
pub(crate) fn clear_scene(clear: [f32; 3]) -> Scene<'static> {
    Scene {
        clear,
        light: crate::SceneLight::default(),
        sky: None,
        camera: origin_camera(),
        cubes: &[],
        chunks: &[],
        boxes: &[],
        crosshair: None,
    }
}

/// A reference image over this many bytes is refused (ADR 0011: the scene is
/// too large or too detailed for one visual feature).
const GOLDEN_MAX_BYTES: u64 = 50 * 1024;

/// A pixel differs from the reference when one of its channels differs by more
/// than this. Chosen to absorb the rounding of the shading and the blend on
/// different adapters (a count here and there), not a different light or
/// shape.
const GOLDEN_CHANNEL_TOLERANCE: u8 = 3;

/// The picture fails when more than `pixels / GOLDEN_DIFFERING_DIVISOR` pixels
/// differ: 0.5%, 288 of the 57 600 pixels of a 320x180 image.
const GOLDEN_DIFFERING_DIVISOR: usize = 200;

/// Where the reference images live: `tests/golden/` at the workspace root.
fn golden_dir() -> PathBuf {
    // The manifest is `<root>/crates/hive-render`; going up by components
    // keeps the path free of `..` in the messages.
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest
        .ancestors()
        .nth(2)
        .unwrap_or(manifest)
        // Two joins, not "tests/golden", so that the path in a failure's
        // message has one kind of separator on Windows.
        .join("tests")
        .join("golden")
}

/// Checks that `rgba` (`width` x `height`, rows top to bottom, as [`read`]
/// returns it) matches the reference image `tests/golden/<name>.png` (ADR
/// 0011, CLAUDE.md "Reference images").
///
/// When it does not, because the picture differs beyond the tolerance, has
/// another size, or there is no reference, the picture is written to
/// `<name>.new.png` beside it (ignored by Git) and the test fails. Only the
/// owner accepts a picture, by looking at it and moving it over the reference.
///
/// # Panics
///
/// Whenever the picture does not match, as above, and when `rgba` is not
/// `width * height * 4` bytes.
pub(crate) fn assert_matches_golden(name: &str, width: u32, height: u32, rgba: &[u8]) {
    if let Err(message) = compare_with_golden(&golden_dir(), name, width, height, rgba) {
        panic!("{message}");
    }
}

/// [`assert_matches_golden`] over the images in `dir`, with the failure as a
/// message instead of a panic so that its own tests can read it.
fn compare_with_golden(
    dir: &Path,
    name: &str,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(), String> {
    assert_eq!(
        rgba.len(),
        width as usize * height as usize * 4,
        "{name}: the buffer is not {width}x{height} RGBA"
    );
    let reference = dir.join(format!("{name}.png"));
    let new = dir.join(format!("{name}.new.png"));
    let reject = |why: String| -> Result<(), String> {
        // The directory exists only once the first reference is accepted.
        let written = fs::create_dir_all(dir).and_then(|()| write_png(&new, width, height, rgba));
        let saved = match written {
            Ok(()) => format!("the picture is in {}", new.display()),
            Err(e) => format!("the picture could not be saved to {}: {e}", new.display()),
        };
        Err(format!(
            "{name}: {why}; {saved}. Look at it and, if it is right, move it over {}",
            reference.display()
        ))
    };

    let size = match fs::metadata(&reference) {
        Ok(metadata) => metadata.len(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return reject("there is no reference image".to_owned());
        }
        Err(e) => return Err(format!("{name}: cannot read {}: {e}", reference.display())),
    };
    if size > GOLDEN_MAX_BYTES {
        return Err(format!(
            "{name}: {} is {size} bytes, over the {GOLDEN_MAX_BYTES} of ADR 0011",
            reference.display()
        ));
    }
    let (want_width, want_height, want) = read_png(&reference)
        .map_err(|e| format!("{name}: cannot read {}: {e}", reference.display()))?;
    if (want_width, want_height) != (width, height) {
        return reject(format!(
            "the reference is {want_width}x{want_height}, the picture {width}x{height}"
        ));
    }

    let differing = rgba
        .chunks_exact(4)
        .zip(want.chunks_exact(4))
        .filter(|(got, want)| {
            got.iter()
                .zip(*want)
                .any(|(g, w)| g.abs_diff(*w) > GOLDEN_CHANNEL_TOLERANCE)
        })
        .count();
    let allowed = rgba.len() / 4 / GOLDEN_DIFFERING_DIVISOR;
    if differing > allowed {
        return reject(format!(
            "{differing} pixels differ by more than {GOLDEN_CHANNEL_TOLERANCE} in a channel, \
             {allowed} are allowed"
        ));
    }
    // A picture that matches again makes an earlier rejected one stale.
    match fs::remove_file(&new) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(format!(
            "{name}: cannot remove the stale {}: {e}",
            new.display()
        )),
        _ => Ok(()),
    }
}

/// Writes `rgba` as an 8-bit RGBA PNG.
fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> io::Result<()> {
    let mut encoder = png::Encoder::new(BufWriter::new(File::create(path)?), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    writer.finish()?;
    Ok(())
}

/// The size and the 8-bit RGBA pixels of a PNG; any other format is an error,
/// since [`write_png`] is what makes the images that are compared.
fn read_png(path: &Path) -> io::Result<(u32, u32, Vec<u8>)> {
    let mut reader = png::Decoder::new(BufReader::new(File::open(path)?)).read_info()?;
    let mut pixels = vec![0; reader.output_buffer_size().unwrap_or(0)];
    let info = reader.next_frame(&mut pixels)?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err(io::Error::other(format!(
            "expected 8-bit RGBA, found {:?} {:?}",
            info.color_type, info.bit_depth
        )));
    }
    pixels.truncate(info.buffer_size());
    Ok((info.width, info.height, pixels))
}

#[cfg(test)]
mod tests {
    use hive_diagnostics::Metrics;

    use super::*;
    use crate::CubeInstance;

    /// A directory of its own under the system's temporary one, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(test: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("hive-golden-{}-{test}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create the temporary directory");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const W: u32 = 320;
    const H: u32 = 180;

    /// A 320x180 picture with some variation, so that a shift would show.
    fn picture() -> Vec<u8> {
        (0..W * H)
            .flat_map(|i| [(i % 251) as u8, (i % 13) as u8 * 10, 100, 255])
            .collect()
    }

    /// `rgba` with the first `count` pixels' red raised by `by`.
    fn with_pixels_off(rgba: &[u8], count: usize, by: u8) -> Vec<u8> {
        let mut out = rgba.to_vec();
        for pixel in out.chunks_exact_mut(4).take(count) {
            pixel[0] = if pixel[0] > 127 {
                pixel[0] - by
            } else {
                pixel[0] + by
            };
        }
        out
    }

    /// A directory holding `picture()` as `golden.png`.
    fn dir_with_reference(test: &str) -> TempDir {
        let dir = TempDir::new(test);
        write_png(&dir.0.join("golden.png"), W, H, &picture()).expect("write the reference");
        dir
    }

    fn compare(dir: &TempDir, rgba: &[u8]) -> Result<(), String> {
        compare_with_golden(&dir.0, "golden", W, H, rgba)
    }

    #[test]
    fn an_identical_image_passes() {
        let dir = dir_with_reference("identical");
        compare(&dir, &picture()).expect("identical");
        assert!(!dir.0.join("golden.new.png").exists());
    }

    #[test]
    fn a_difference_of_three_in_every_channel_of_every_pixel_passes() {
        let dir = dir_with_reference("within_tolerance");
        let shifted: Vec<u8> = picture()
            .iter()
            .map(|&c| if c > 127 { c - 3 } else { c + 3 })
            .collect();
        compare(&dir, &shifted).expect("within the per-channel tolerance");
    }

    #[test]
    fn two_hundred_and_eighty_eight_pixels_off_by_four_pass() {
        let dir = dir_with_reference("allowed");
        compare(&dir, &with_pixels_off(&picture(), 288, 4)).expect("0.5% of the pixels");
    }

    #[test]
    fn two_hundred_and_eighty_nine_pixels_off_by_four_fail_and_leave_the_picture() {
        let dir = dir_with_reference("too_many");
        let picture = with_pixels_off(&picture(), 289, 4);
        let message = compare(&dir, &picture).expect_err("0.5% plus one pixel");
        assert!(message.contains("289 pixels differ"), "{message}");
        let (width, height, saved) = read_png(&dir.0.join("golden.new.png")).expect("the picture");
        assert_eq!((width, height), (W, H));
        assert_eq!(saved, picture);
    }

    #[test]
    fn a_size_mismatch_fails() {
        let dir = dir_with_reference("size");
        let message = compare_with_golden(
            &dir.0,
            "golden",
            W / 2,
            H,
            &picture()[..picture().len() / 2],
        )
        .expect_err("another size");
        assert!(message.contains("the reference is 320x180"), "{message}");
        assert!(dir.0.join("golden.new.png").is_file());
    }

    #[test]
    fn a_missing_reference_writes_the_new_picture_and_fails() {
        let dir = TempDir::new("missing");
        let message = compare(&dir, &picture()).expect_err("no reference");
        assert!(message.contains("no reference image"), "{message}");
        assert!(
            !dir.0.join("golden.png").exists(),
            "the reference is the owner's"
        );
        let (_, _, saved) = read_png(&dir.0.join("golden.new.png")).expect("the picture");
        assert_eq!(saved, picture());
    }

    #[test]
    fn a_match_removes_the_stale_new_picture() {
        let dir = dir_with_reference("stale");
        compare(&dir, &with_pixels_off(&picture(), 1000, 20)).expect_err("different");
        assert!(dir.0.join("golden.new.png").is_file());
        compare(&dir, &picture()).expect("identical");
        assert!(!dir.0.join("golden.new.png").exists());
    }

    #[test]
    fn a_reference_that_is_not_a_png_is_an_error_not_a_pass() {
        let dir = TempDir::new("garbage");
        fs::write(dir.0.join("golden.png"), b"not a png").expect("write");
        let message = compare(&dir, &picture()).expect_err("garbage");
        assert!(message.contains("cannot read"), "{message}");
    }

    /// The lit cube against `tests/golden/lit_cube.png`: the cube of size 1 at
    /// the origin, sRGB grey 0.8, seen from (1.8, 1.4, 2.4) so that its top
    /// and two sides show three shades, over the sRGB clear (0.1, 0.1, 0.12).
    /// The picture is the light of `cube.wgsl`, the view and the depth test
    /// together; changing any of them for good means a new reference.
    #[test]
    fn lit_cube() {
        let mut target = offscreen(W, H);
        let grey = srgb_to_linear(0.8);
        target
            .render(
                &Scene {
                    clear: [0.1, 0.1, 0.12].map(srgb_to_linear),
                    light: crate::SceneLight::default(),
                    sky: None,
                    camera: looking_at(Vec3::new(1.8, 1.4, 2.4), Vec3::ZERO),
                    cubes: &[CubeInstance {
                        center: [0.0; 3],
                        size: 1.0,
                        color: [grey; 3],
                        textures: [hive_mesh::NO_TEXTURE; 6],
                    }],
                    chunks: &[],
                    boxes: &[],
                    crosshair: None,
                },
                None,
                &mut Metrics::new(),
            )
            .expect("render");
        assert_matches_golden("lit_cube", W, H, &read(&target));
    }
}
