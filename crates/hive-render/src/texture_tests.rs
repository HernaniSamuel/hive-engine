//! GPU tests of the block textures: which texel lands where on each face, that
//! cubes and meshes agree, when a face shows its color instead, and the
//! reference image.

use std::sync::atomic::{AtomicU64, Ordering};

use glam::{Mat3, Quat, Vec3};
use hive_assets::{TextureArray, TextureImage};
use hive_mesh::{ChunkMesh, FaceLook, NO_TEXTURE};

use crate::test_support::{
    assert_matches_golden, block_mesh, linear_to_srgb_byte, looking_at, offscreen, pixel_of,
    render_frame, set_wireframe, srgb_to_linear, textured_block_mesh,
};
use crate::{
    ChunkGeometry, CubeInstance, Offscreen, RenderSettings, Scene, SceneCamera, SceneChunk,
    SceneLight, Wireframe,
};

const WIDTH: u32 = 64;
const HEIGHT: u32 = 64;

/// Copies of the default light (`SceneLight`) and of its shares in the shaders
/// (see the constants of `cube.wgsl`).
const SUN: [f32; 3] = [0.3, 1.0, 0.5];
const AMBIENT: f32 = 0.25;
const DIFFUSE: f32 = 0.75;

/// The chunk the blocks are in and their cell in it, away from the world's
/// origin and on its negative side, where a mistake between world and
/// chunk-local positions shows. The face coordinates come from the positions
/// within the chunk (or the unit cell), not from this origin; they are negative
/// where the table has a minus sign, and there the sampler has to repeat.
const ORIGIN: [i64; 3] = [-32, -32, -32];
const CELL: [i64; 3] = [1, 2, 3];

/// The layers of a block whose face `i` shows layer `i`.
const ONE_EACH: [usize; 6] = [0, 1, 2, 3, 4, 5];

/// The normal, the direction of `u` (right in the picture) and of `v` (down)
/// of each face, in the order +X, −X, +Y, −Y, +Z, −Z: the table of
/// ARCHITECTURE.md, written here apart from the shaders' own.
const FACES: [[Vec3; 3]; 6] = [
    [Vec3::X, Vec3::NEG_Z, Vec3::NEG_Y],
    [Vec3::NEG_X, Vec3::Z, Vec3::NEG_Y],
    [Vec3::Y, Vec3::X, Vec3::Z],
    [Vec3::NEG_Y, Vec3::X, Vec3::NEG_Z],
    [Vec3::Z, Vec3::X, Vec3::NEG_Y],
    [Vec3::NEG_Z, Vec3::NEG_X, Vec3::NEG_Y],
];

/// The corner texels of a test texture: top left, top right, bottom left and
/// bottom right.
const CORNERS: [[u8; 3]; 4] = [[220, 0, 0], [0, 200, 0], [0, 0, 220], [240, 240, 240]];

/// The middle of the texture of each face, which tells the faces apart.
const MIDDLES: [[u8; 3]; 6] = [
    [200, 200, 0],
    [0, 200, 200],
    [200, 0, 200],
    [230, 130, 0],
    [128, 128, 128],
    [60, 60, 60],
];

/// The block's color where no texture shows: none of the texels above.
const COLOR: [f32; 3] = [0.9, 0.5, 0.7];

/// A square picture whose texel at `(x, y)` is `texel(x, y)`.
fn image(side: u32, texel: impl Fn(u32, u32) -> [u8; 3]) -> TextureImage {
    let rgba = (0..side * side)
        .flat_map(|i| {
            let [r, g, b] = texel(i % side, i / side);
            [r, g, b, 255]
        })
        .collect();
    TextureImage::from_rgba8(side, rgba).expect("a square power of two, opaque")
}

/// The 4x4 texture of `face`: a color in each corner and the face's own in the
/// middle four texels.
fn corner_image(face: usize) -> TextureImage {
    image(4, |x, y| match (x, y) {
        (0, 0) => CORNERS[0],
        (3, 0) => CORNERS[1],
        (0, 3) => CORNERS[2],
        (3, 3) => CORNERS[3],
        _ => MIDDLES[face],
    })
}

/// One layer a face, so that layer `i` is the picture of face `i`.
fn corner_array() -> TextureArray {
    let images: Vec<_> = (0..6).map(corner_image).collect();
    TextureArray::new(&images).expect("one size")
}

/// An array of one layer of a single color.
fn plain_array(color: [u8; 3]) -> TextureArray {
    TextureArray::new(&[image(2, |_, _| color)]).expect("one size")
}

/// The middle of the block, in world space.
fn middle() -> Vec3 {
    Vec3::new(
        (ORIGIN[0] + CELL[0]) as f32 + 0.5,
        (ORIGIN[1] + CELL[1]) as f32 + 0.5,
        (ORIGIN[2] + CELL[2]) as f32 + 0.5,
    )
}

/// The byte a texel of `color` has on screen on a face with `normal`.
fn lit(color: [u8; 3], normal: Vec3) -> [u8; 4] {
    let light = AMBIENT + DIFFUSE * normal.dot(Vec3::from(SUN).normalize()).max(0.0);
    let [r, g, b] =
        color.map(|c| linear_to_srgb_byte(srgb_to_linear(f32::from(c) / 255.0) * light));
    [r, g, b, 255]
}

/// The byte the block's [`COLOR`] has on a face with `normal` under a light
/// towards the unit direction `towards` at `strength`.
fn lit_by(normal: Vec3, towards: Vec3, strength: f32) -> [u8; 4] {
    let light = AMBIENT + DIFFUSE * strength * normal.dot(towards).max(0.0);
    // As the cube and the mesh hold it (ADR 0042).
    let [r, g, b] = FaceLook::new(COLOR, NO_TEXTURE)
        .color()
        .map(|c| linear_to_srgb_byte(c * light));
    [r, g, b, 255]
}

/// Draws each face of the block as a cube and as a mesh under `light`, and
/// checks its middle pixel against `want` of the face's normal.
fn assert_faces_lit(light: SceneLight, want: impl Fn(Vec3) -> [u8; 4]) {
    let mut target = offscreen(WIDTH, HEIGHT);
    let blocks = [
        ("cube", Block::cube([NO_TEXTURE; 6])),
        ("mesh", Block::from_mesh(block_mesh(&[CELL], COLOR))),
    ];
    for face in FACES {
        let pictures = blocks.each_ref().map(|(name, block)| {
            let rgba = block.draw_lit(&mut target, facing(face), light);
            let got = pixel_at(&rgba, WIDTH, (WIDTH / 2, HEIGHT / 2));
            assert_near(got, want(face[0]), 2, &format!("{name}, {}", face[0]));
            got
        });
        assert_near(pictures[0], pictures[1], 1, &format!("face {}", face[0]));
    }
}

#[test]
fn a_cube_and_a_mesh_are_lit_from_the_direction_of_the_scene() {
    // Two opposite directions, so that every face is lit by one of them; not
    // unit length, and no two components alike, so that no two faces can be
    // taken for one another.
    let towards = Vec3::new(2.0, -1.0, -3.0);
    for direction in [towards, -towards] {
        let light = SceneLight {
            direction: direction.to_array(),
            strength: 0.8,
        };
        assert_faces_lit(light, |normal| lit_by(normal, direction.normalize(), 0.8));
    }
}

#[test]
fn a_light_of_no_strength_leaves_the_ambient_light_on_every_face() {
    let light = SceneLight {
        strength: 0.0,
        ..SceneLight::default()
    };
    assert_faces_lit(light, |normal| lit_by(normal, Vec3::Y, 0.0));
}

#[test]
fn a_light_that_is_not_finite_draws_as_the_default_one() {
    let mut target = offscreen(WIDTH, HEIGHT);
    let camera = looking_at(middle() + Vec3::splat(1.2), middle());
    let broken = [
        SceneLight {
            direction: [f32::NAN, 0.0, 0.0],
            strength: 0.0,
        },
        SceneLight {
            direction: [0.0, -1.0, 0.0],
            strength: f32::INFINITY,
        },
    ];
    for (name, block) in Block::both() {
        let want = block.draw(&mut target, camera);
        for light in broken {
            assert_eq!(block.draw_lit(&mut target, camera, light), want, "{name}");
        }
    }
}

/// A camera 2 m from the block's middle that looks straight at the face, with
/// the texture's `u` to the right of the screen and `v` down it.
fn facing([normal, u, v]: [Vec3; 3]) -> SceneCamera {
    // Right, up and back (the camera looks along −Z) are a rotation only if
    // the table's `u` and `v` are not mirrored.
    let basis = Mat3::from_cols(u, -v, normal);
    assert!((basis.determinant() - 1.0).abs() < 1e-6, "{basis}");
    SceneCamera {
        position: middle() + 2.0 * normal,
        rotation: Quat::from_mat3(&basis),
        fov_y: 70.0_f32.to_radians(),
    }
}

/// A block, as the cube pipeline or the mesh pipeline draws it.
enum Block {
    Cube(CubeInstance),
    Mesh {
        mesh: ChunkMesh,
        /// Its own, since the renderer keeps the mesh it has for an origin
        /// until the version changes.
        version: u64,
    },
}

impl Block {
    /// The cube whose face `i` shows layer `layers[i]`, in [`COLOR`] rounded
    /// as a mesh holds it (ADR 0042), as the engine's cubes are.
    fn cube(layers: [u32; 6]) -> Self {
        Self::Cube(CubeInstance {
            center: middle().to_array(),
            size: 1.0,
            color: FaceLook::new(COLOR, NO_TEXTURE).color(),
            textures: layers,
        })
    }

    /// The same block as a mesh.
    fn mesh(layers: [usize; 6]) -> Self {
        Self::from_mesh(textured_block_mesh(&[CELL], COLOR, layers))
    }

    fn from_mesh(mesh: ChunkMesh) -> Self {
        static VERSIONS: AtomicU64 = AtomicU64::new(1);
        Self::Mesh {
            mesh,
            version: VERSIONS.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// The block of each pipeline with a layer a face.
    fn both() -> [(&'static str, Self); 2] {
        [
            ("cube", Self::cube([0, 1, 2, 3, 4, 5])),
            ("mesh", Self::mesh(ONE_EACH)),
        ]
    }

    /// The pixels `target` shows of this block seen by `camera`, under the
    /// default light.
    fn draw(&self, target: &mut Offscreen, camera: SceneCamera) -> Vec<u8> {
        self.draw_lit(target, camera, SceneLight::default())
    }

    /// [`draw`](Self::draw) under `light`.
    fn draw_lit(&self, target: &mut Offscreen, camera: SceneCamera, light: SceneLight) -> Vec<u8> {
        let cubes;
        let chunks;
        let (cubes, chunks): (&[CubeInstance], &[SceneChunk<'_>]) = match self {
            Self::Cube(cube) => {
                cubes = [*cube];
                (&cubes, &[])
            }
            Self::Mesh { mesh, version } => {
                chunks = [SceneChunk {
                    origin: ORIGIN,
                    size: 32,
                    version: *version,
                    geometry: ChunkGeometry::Mesh(mesh),
                }];
                (&[], &chunks)
            }
        };
        render_frame(
            target,
            &Scene {
                clear: [0.1, 0.1, 0.12].map(srgb_to_linear),
                light,
                sky: None,
                camera,
                cubes,
                chunks,
                boxes: &[],
                crosshair: None,
            },
        )
        .0
    }

    /// The two pictures from opposite corners, which show the six faces.
    fn corner_views(&self, target: &mut Offscreen) -> [Vec<u8>; 2] {
        [1.0, -1.0].map(|side| {
            let camera = looking_at(middle() + Vec3::splat(1.2 * side), middle());
            self.draw(target, camera)
        })
    }
}

fn pixel_at(rgba: &[u8], width: u32, (x, y): (u32, u32)) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

fn assert_near(got: [u8; 4], want: [u8; 4], tolerance: u8, what: &str) {
    assert!(
        got.iter()
            .zip(want)
            .all(|(g, w)| g.abs_diff(w) <= tolerance),
        "{what}: got {got:?}, expected {want:?} +-{tolerance}"
    );
}

/// The largest difference in a channel between two pictures.
fn worst_difference(a: &[u8], b: &[u8]) -> u8 {
    a.iter()
        .zip(b)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0)
}

fn set_textures(target: &mut Offscreen, textures: bool) {
    target.apply_settings(&RenderSettings {
        chunk_borders: false,
        textures,
        ..RenderSettings::default()
    });
}

#[test]
fn the_corner_texels_of_each_face_land_where_the_table_says() {
    let mut target = offscreen(WIDTH, HEIGHT);
    target.set_block_textures(&corner_array());
    for (name, block) in Block::both() {
        for (face, axes) in FACES.into_iter().enumerate() {
            let [normal, u, v] = axes;
            let camera = facing(axes);
            let rgba = block.draw(&mut target, camera);
            // The pixel of the point (s, t) of the face, in texture
            // coordinates.
            let at = |s: f32, t: f32| {
                let point = middle() + 0.5 * normal + (s - 0.5) * u + (t - 0.5) * v;
                pixel_at(
                    &rgba,
                    WIDTH,
                    pixel_of(&camera, (WIDTH, HEIGHT), point.to_array()),
                )
            };
            // The centers of the corner texels of a 4x4 picture, and one of
            // the middle ones.
            let texels = [
                ((0.125, 0.125), CORNERS[0]),
                ((0.875, 0.125), CORNERS[1]),
                ((0.125, 0.875), CORNERS[2]),
                ((0.875, 0.875), CORNERS[3]),
                ((0.375, 0.375), MIDDLES[face]),
            ];
            for ((s, t), color) in texels {
                let what = format!("{name}, face {face}, texel at ({s}, {t})");
                assert_near(at(s, t), lit(color, normal), 2, &what);
            }
        }
    }
}

#[test]
fn with_the_wireframe_on_a_face_keeps_its_texture_between_the_edges() {
    let mut target = offscreen(WIDTH, HEIGHT);
    target.set_block_textures(&corner_array());
    let axes = FACES[4];
    let [normal, u, v] = axes;
    let camera = facing(axes);
    // A point of the middle color that is off the face's sides and both of its
    // diagonals, so no edge covers it whichever way the quad is split.
    let (s, t) = (0.375, 0.125);
    let point = middle() + 0.5 * normal + (s - 0.5) * u + (t - 0.5) * v;
    let at = pixel_of(&camera, (WIDTH, HEIGHT), point.to_array());
    for (name, block) in Block::both() {
        set_wireframe(&mut target, Wireframe::Off);
        let plain = block.draw(&mut target, camera);
        set_wireframe(&mut target, Wireframe::On);
        let edged = block.draw(&mut target, camera);
        assert_ne!(edged, plain, "{name}: the edges are drawn");
        assert_near(
            pixel_at(&edged, WIDTH, at),
            lit(MIDDLES[4], normal),
            2,
            name,
        );
    }
}

#[test]
fn a_textured_cube_and_a_one_block_mesh_draw_the_same_pixels() {
    let mut target = offscreen(WIDTH, HEIGHT);
    target.set_block_textures(&corner_array());
    let [(_, cube), (_, mesh)] = Block::both();
    let cubes = cube.corner_views(&mut target);
    let meshes = mesh.corner_views(&mut target);
    for (cube, mesh) in cubes.iter().zip(&meshes) {
        let worst = worst_difference(cube, mesh);
        assert!(worst <= 1, "the pictures differ by {worst}");
    }
    // And the textures are what is drawn, not the color.
    set_textures(&mut target, false);
    assert_ne!(cube.corner_views(&mut target), cubes);
}

#[test]
fn a_face_with_no_layer_in_use_shows_the_pixels_of_the_untextured_block() {
    let untextured = [
        ("cube", Block::cube([NO_TEXTURE; 6])),
        ("mesh", Block::from_mesh(block_mesh(&[CELL], COLOR))),
    ];
    for ((name, plain), (_, textured)) in untextured.into_iter().zip(Block::both()) {
        let mut target = offscreen(WIDTH, HEIGHT);
        let expected = plain.corner_views(&mut target);

        // An array never set.
        assert_eq!(
            textured.corner_views(&mut target),
            expected,
            "{name}: unset"
        );

        // The setting off, over an array that is set.
        target.set_block_textures(&corner_array());
        assert_ne!(textured.corner_views(&mut target), expected, "{name}");
        // An untextured block is the same with textures at hand.
        assert_eq!(plain.corner_views(&mut target), expected, "{name}: plain");
        set_textures(&mut target, false);
        assert_eq!(textured.corner_views(&mut target), expected, "{name}: off");
        set_textures(&mut target, true);
        assert_ne!(textured.corner_views(&mut target), expected, "{name}: on");

        // An empty array after a full one.
        target.set_block_textures(&TextureArray::new(&[]).expect("empty is valid"));
        assert_eq!(
            textured.corner_views(&mut target),
            expected,
            "{name}: empty"
        );
    }
}

#[test]
fn a_mesh_reads_the_high_bits_of_a_layer() {
    // Layer 255 is green among red ones. No texture is stored as 4095, whose
    // low 8 bits are those of 255: a shader that dropped the high bits would
    // texture an untextured face.
    let images: Vec<TextureImage> = (0..256)
        .map(|layer| {
            let color = if layer == 255 {
                [0, 255, 0]
            } else {
                [255, 0, 0]
            };
            image(1, |_, _| color)
        })
        .collect();
    let mut target = offscreen(WIDTH, HEIGHT);
    target.set_block_textures(&TextureArray::new(&images).expect("one size"));

    let textured = Block::cube([255; 6]).corner_views(&mut target);
    let untextured = Block::cube([NO_TEXTURE; 6]).corner_views(&mut target);
    assert_ne!(textured, untextured);
    assert_eq!(
        Block::mesh([255; 6]).corner_views(&mut target),
        textured,
        "layer 255"
    );
    let plain = Block::from_mesh(block_mesh(&[CELL], COLOR));
    assert_eq!(plain.corner_views(&mut target), untextured, "no texture");
}

#[test]
fn a_layer_past_the_last_shows_the_color() {
    let mut target = offscreen(WIDTH, HEIGHT);
    target.set_block_textures(&plain_array([0, 255, 0]));
    let expected = Block::cube([NO_TEXTURE; 6]).corner_views(&mut target);
    // One layer, so 1 is the first past it.
    for (name, block) in [
        ("cube", Block::cube([1, 2, 3, 4, 5, 6])),
        ("mesh", Block::mesh([1, 2, 3, 4, 5, 6])),
    ] {
        assert_eq!(block.corner_views(&mut target), expected, "{name}");
    }
    assert_ne!(
        Block::cube([0; 6]).corner_views(&mut target),
        expected,
        "layer 0 is there"
    );
}

#[test]
fn a_far_checkerboard_is_mid_grey() {
    // 64 black and white texels a side on a face about 3 pixels wide: about
    // 20 texels a pixel, mip level 4. A missing level would read black (wgpu
    // zeroes a texture), and no mip levels at all black or white; the mean in
    // linear light is half.
    let board = image(64, |x, y| if (x + y) % 2 == 0 { [0; 3] } else { [255; 3] });
    let mut target = offscreen(WIDTH, HEIGHT);
    target.set_block_textures(&TextureArray::new(&[board]).expect("one size"));
    let camera = SceneCamera {
        position: middle() + 15.0 * Vec3::Z,
        rotation: Quat::IDENTITY,
        fov_y: 70.0_f32.to_radians(),
    };
    let light = AMBIENT + DIFFUSE * Vec3::from(SUN).normalize().z;
    let grey = linear_to_srgb_byte(0.5 * light);
    for (name, block) in [("cube", Block::cube([0; 6])), ("mesh", Block::mesh([0; 6]))] {
        let rgba = block.draw(&mut target, camera);
        let (x, y) = pixel_of(
            &camera,
            (WIDTH, HEIGHT),
            (middle() + 0.5 * Vec3::Z).to_array(),
        );
        for at in [(x - 1, y - 1), (x, y - 1), (x - 1, y), (x, y)] {
            assert_near(pixel_at(&rgba, WIDTH, at), [grey, grey, grey, 255], 3, name);
        }
    }
}

#[test]
fn set_block_textures_shows_the_last_array_and_keeps_the_setting() {
    const RED: [u8; 3] = [255, 0, 0];
    const GREEN: [u8; 3] = [0, 255, 0];
    let mut target = offscreen(WIDTH, HEIGHT);
    let block = Block::cube([0; 6]);
    let front = FACES[4];
    let camera = facing(front);
    let centre = |target: &mut Offscreen| {
        pixel_at(&block.draw(target, camera), WIDTH, (WIDTH / 2, HEIGHT / 2))
    };
    let plain = centre(&mut target);

    target.set_block_textures(&plain_array(RED));
    assert_near(centre(&mut target), lit(RED, front[0]), 1, "first");
    target.set_block_textures(&plain_array(GREEN));
    assert_near(centre(&mut target), lit(GREEN, front[0]), 1, "second");

    // Set with the setting off: it stays off, and on shows the new array.
    set_textures(&mut target, false);
    target.set_block_textures(&plain_array(RED));
    assert_eq!(centre(&mut target), plain);
    set_textures(&mut target, true);
    assert_near(centre(&mut target), lit(RED, front[0]), 1, "on again");
}

/// The mark of the reference image's textures, an "F": it reads differently
/// turned or mirrored.
const MARK: [&str; 8] = [
    "........", ".#####..", ".#......", ".####...", ".#......", ".#......", ".#......", "........",
];

/// The reference image of the textures: `tests/golden/textured_blocks.png`.
///
/// One block twice, side by side at 160x180: on the left seen from its (+X,
/// +Y, +Z) corner, on the right from its (−X, −Y, −Z) corner, so the six faces
/// show, three a half. Each face has its own color with a white "F" on it,
/// which shows which way up the picture is and whether it is mirrored; the
/// right half gets only the ambient light. The textures are magnified, so no
/// mip level plays a part. A change of the orientation table, the sampler or
/// the light means a new reference, which the owner accepts.
#[test]
fn textured_blocks() {
    const HALF: u32 = 160;
    const GOLDEN_HEIGHT: u32 = 180;
    // +X red, −X green, +Y blue, −Y orange, +Z purple, −Z teal.
    let colors: [[u8; 3]; 6] = [
        [200, 0, 0],
        [0, 140, 0],
        [0, 0, 220],
        [200, 100, 0],
        [160, 0, 160],
        [0, 130, 130],
    ];
    let images = colors.map(|color| {
        image(8, |x, y| {
            if MARK[y as usize].as_bytes()[x as usize] == b'#' {
                [255; 3]
            } else {
                color
            }
        })
    });
    let mut target = offscreen(HALF, GOLDEN_HEIGHT);
    target.set_block_textures(&TextureArray::new(&images).expect("one size"));
    let block = Block::mesh(ONE_EACH);
    let [left, right] = [1.0, -1.0].map(|side| {
        block.draw(
            &mut target,
            looking_at(middle() + Vec3::splat(side), middle()),
        )
    });
    let row = HALF as usize * 4;
    let rgba: Vec<u8> = left
        .chunks_exact(row)
        .zip(right.chunks_exact(row))
        .flat_map(|(left, right)| left.iter().chain(right).copied())
        .collect();
    assert_matches_golden("textured_blocks", 2 * HALF, GOLDEN_HEIGHT, &rgba);
}
