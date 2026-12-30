//! GPU tests of the sky (`sky.rs`, `sky.wgsl`): what it covers, the gradient,
//! the sun and the black hole, the bend, the clouds, bad values and the reload,
//! the reference image and the measure of the worst case.

use glam::{Quat, Vec3};
use hive_diagnostics::{Instant, Metrics};

use crate::metrics::GPU_SCENE;
use crate::shaders::SKY_SOURCE;
use crate::test_support::{
    assert_matches_golden, block_mesh, clear_color, linear_to_srgb_byte, looking_at, offscreen,
    origin_camera, pixel_of, read, srgb_to_linear,
};
use crate::{
    ChunkGeometry, CubeInstance, FOV_Y_FALLBACK, Offscreen, RenderSettings, Scene, SceneBody,
    SceneBox, SceneCamera, SceneChunk, SceneClouds, SceneSky, ShaderError,
};

/// Odd, so that one pixel is exactly where the camera looks.
const SIZE: u32 = 129;

const HORIZON: [f32; 3] = [0.5, 0.6, 0.7];
const ZENITH: [f32; 3] = [0.1, 0.2, 0.5];
const BODY_COLOR: [f32; 3] = [0.9, 0.3, 0.05];

/// A sky of the whole picture with a gradient and no body.
fn sky() -> SceneSky {
    SceneSky {
        amount: 1.0,
        horizon: HORIZON,
        zenith: ZENITH,
        clouds: SceneClouds {
            cover: 0.0,
            height: 800.0,
            size: 400.0,
            brightness: 0.9,
            drift: [0.0; 2],
        },
        body: SceneBody {
            direction: [0.0, 0.0, -1.0],
            radius: 0.0,
            color: BODY_COLOR,
            hole: 0.0,
            bend: 0.0,
        },
    }
}

/// [`sky`] with a body of `radius` radians towards `direction`.
fn with_body(direction: Vec3, radius: f32, hole: f32, bend: f32) -> SceneSky {
    let mut sky = sky();
    sky.body = SceneBody {
        direction: direction.to_array(),
        radius,
        color: BODY_COLOR,
        hole,
        bend,
    };
    sky
}

/// Nothing but `sky` seen by `camera`.
fn scene(camera: SceneCamera, sky: Option<SceneSky>) -> Scene<'static> {
    Scene {
        clear: clear_color(),
        camera,
        light: crate::SceneLight::default(),
        sky,
        cubes: &[],
        chunks: &[],
        boxes: &[],
        crosshair: None,
    }
}

fn draw(target: &mut Offscreen, scene: &Scene<'_>) -> Vec<u8> {
    target
        .render(scene, None, &mut Metrics::new())
        .expect("render");
    read(target)
}

/// The pixel of a picture [`SIZE`] wide.
fn pixel(rgba: &[u8], at: (u32, u32)) -> [u8; 3] {
    pixel_in(rgba, SIZE, at)
}

fn pixel_in(rgba: &[u8], width: u32, (x, y): (u32, u32)) -> [u8; 3] {
    let i = ((y * width + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

fn bytes(color: [f32; 3]) -> [u8; 3] {
    color.map(linear_to_srgb_byte)
}

fn assert_near(got: [u8; 3], want: [u8; 3], tolerance: u8, what: &str) {
    assert!(
        got.iter()
            .zip(want)
            .all(|(g, w)| g.abs_diff(w) <= tolerance),
        "{what}: got {got:?}, want {want:?} +-{tolerance}"
    );
}

/// The gradient's color where the direction's height is `y`.
fn gradient(y: f32) -> [f32; 3] {
    let k = 1.0 - (1.0 - y.max(0.0)).powi(3);
    std::array::from_fn(|i| HORIZON[i] + (ZENITH[i] - HORIZON[i]) * k)
}

/// The unit direction through pixel (`x`, `y`) of [`origin_camera`].
fn through(x: u32, y: u32) -> Vec3 {
    let half = (origin_camera().fov_y / 2.0).tan();
    let ndc = |at: u32| (at as f32 + 0.5) / SIZE as f32 * 2.0 - 1.0;
    Vec3::new(ndc(x) * half, -ndc(y) * half, -1.0).normalize()
}

#[test]
fn no_sky_and_an_amount_of_zero_give_the_same_bytes() {
    let mut target = offscreen(SIZE, SIZE);
    let cubes = [CubeInstance {
        center: [0.0, 0.0, -4.0],
        size: 1.0,
        color: [0.3; 3],
        textures: [hive_mesh::NO_TEXTURE; 6],
    }];
    let without = Scene {
        cubes: &cubes,
        ..scene(origin_camera(), None)
    };
    let none = draw(&mut target, &without);
    let zero = SceneSky {
        amount: 0.0,
        ..with_body(Vec3::NEG_Z, 0.2, 0.5, 2.0)
    };
    let with = Scene {
        sky: Some(zero),
        ..without
    };
    assert_eq!(draw(&mut target, &with), none);
    let whole = Scene {
        sky: Some(sky()),
        ..without
    };
    assert_ne!(draw(&mut target, &whole), none);
}

#[test]
fn an_amount_mixes_the_sky_over_the_clear_color() {
    let mut target = offscreen(SIZE, SIZE);
    let half = SceneSky {
        amount: 0.5,
        ..sky()
    };
    let rgba = draw(&mut target, &scene(origin_camera(), Some(half)));
    let clear = clear_color();
    let want = std::array::from_fn(|i| f32::midpoint(clear[i], HORIZON[i]));
    assert_near(
        pixel(&rgba, (SIZE / 2, SIZE / 2)),
        bytes(want),
        1,
        "the middle",
    );
}

#[test]
fn what_covers_the_clear_color_stays_as_it_is_with_a_sky_behind() {
    let mut target = offscreen(SIZE, SIZE);
    target.apply_settings(&RenderSettings {
        chunk_borders: true,
        ..RenderSettings::default()
    });
    let cubes = [CubeInstance {
        center: [-1.5, -1.0, -5.0],
        size: 1.0,
        color: [0.3; 3],
        textures: [hive_mesh::NO_TEXTURE; 6],
    }];
    let mesh = block_mesh(&[[1, 0, 0], [1, 1, 0], [2, 1, 0]], [0.6; 3]);
    let chunks = [SceneChunk {
        origin: [-1, -1, -6],
        size: 32,
        version: 1,
        geometry: ChunkGeometry::Mesh(&mesh),
    }];
    let boxes = [SceneBox {
        min: [-1.0, 1.0, -5.0],
        max: [0.0, 2.0, -4.0],
        color: [0.0, 1.0, 0.0],
    }];
    let bare = Scene {
        cubes: &cubes,
        chunks: &chunks,
        boxes: &boxes,
        crosshair: Some([1.0; 3]),
        ..scene(origin_camera(), None)
    };
    let without = draw(&mut target, &bare);
    let with = draw(
        &mut target,
        &Scene {
            sky: Some(sky()),
            ..bare
        },
    );

    let clear = bytes(clear_color());
    let mut covered = 0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let before = pixel(&without, (x, y));
            let after = pixel(&with, (x, y));
            if before == clear {
                assert_ne!(after, clear, "no sky at {x}, {y}");
            } else {
                covered += 1;
                assert_eq!(after, before, "the sky is over {x}, {y}");
            }
        }
    }
    assert!(covered > 100, "{covered} pixels are covered");

    // The crosshair and the borders are among what stayed.
    let middle = (SIZE / 2, SIZE / 2);
    assert_eq!(pixel(&with, middle), [255; 3]);
    target.apply_settings(&RenderSettings {
        chunk_borders: false,
        ..RenderSettings::default()
    });
    let no_borders = draw(
        &mut target,
        &Scene {
            sky: Some(sky()),
            ..bare
        },
    );
    assert_ne!(no_borders, with, "the borders were in the picture");
}

#[test]
fn looking_up_shows_the_zenith_and_level_or_down_the_horizon() {
    let mut target = offscreen(SIZE, SIZE);
    let middle = (SIZE / 2, SIZE / 2);
    for (pitch, want) in [
        (90.0_f32, ZENITH),
        (0.0, HORIZON),
        (-45.0, HORIZON),
        (-90.0, HORIZON),
    ] {
        let camera = SceneCamera {
            rotation: Quat::from_rotation_x(pitch.to_radians()),
            ..origin_camera()
        };
        let rgba = draw(&mut target, &scene(camera, Some(sky())));
        assert_near(pixel(&rgba, middle), bytes(want), 1, &format!("{pitch}"));
    }
}

#[test]
fn the_disc_is_where_the_camera_puts_the_body_and_is_the_color_or_black() {
    let rolled = SceneCamera {
        position: Vec3::new(-7.0, 30.0, 2.0),
        rotation: Quat::from_rotation_y(2.0)
            * Quat::from_rotation_x(0.4)
            * Quat::from_rotation_z(0.7),
        fov_y: 40.0_f32.to_radians(),
    };
    let wide = SceneCamera {
        fov_y: 100.0_f32.to_radians(),
        ..looking_at(Vec3::new(3.0, 5.0, -2.0), Vec3::new(10.0, 9.0, 4.0))
    };
    let cameras = [origin_camera(), wide, rolled];
    // Square and wide: the sky's axes take the aspect.
    for size in [(SIZE, SIZE), (256, 144)] {
        let mut target = offscreen(size.0, size.1);
        for (i, camera) in cameras.into_iter().enumerate() {
            // The body and its radius grow with the view, so that it stays
            // off the middle, inside the picture and as many pixels large.
            let view = (camera.fov_y / 2.0).tan() / (origin_camera().fov_y / 2.0).tan();
            let radius = 0.1 * view;
            let direction = camera.rotation * Vec3::new(0.3 * view, 0.2 * view, -1.0).normalize();
            let side = direction.any_orthonormal_vector();
            // The pixel showing the direction `off` radii from the body's
            // middle, towards each of four sides.
            let around = |off: f32| {
                [side, -side, direction.cross(side), -direction.cross(side)].map(|axis| {
                    let towards = Quat::from_axis_angle(axis, off * radius) * direction;
                    let point = camera.position + towards * 100.0;
                    pixel_of(&camera, size, point.to_array())
                })
            };
            for (hole, inside, want) in [(0.0, 0.8, BODY_COLOR), (1.0, 0.5, [0.0; 3])] {
                let sky = with_body(direction, radius, hole, 0.0);
                let rgba = draw(&mut target, &scene(camera, Some(sky)));
                let what = format!("{size:?}, camera {i}, hole {hole}");
                for at in around(0.0).into_iter().chain(around(inside)) {
                    assert_near(pixel_in(&rgba, size.0, at), bytes(want), 1, &what);
                }
                for at in around(1.6) {
                    let got = pixel_in(&rgba, size.0, at);
                    let far = got.iter().zip(bytes(want)).any(|(g, w)| g.abs_diff(w) > 8);
                    assert!(far, "{what}: {got:?} outside the disc");
                }
            }
        }
    }
}

#[test]
fn a_hole_has_a_ring_and_a_sun_a_glow_that_brighten_the_sky_around() {
    let mut target = offscreen(SIZE, SIZE);
    let radius = 0.1;
    let plain = draw(&mut target, &scene(origin_camera(), Some(sky())));
    // Level with the camera, so that the sky behind is the horizon's color;
    // to the side of the middle by a little over the disc.
    for (hole, off) in [(0.0, 1.2), (1.0, 1.15)] {
        let body = with_body(Vec3::NEG_Z, radius, hole, 0.0);
        let rgba = draw(&mut target, &scene(origin_camera(), Some(body)));
        let point = Quat::from_rotation_y(off * radius) * Vec3::NEG_Z * 100.0;
        let at = pixel_of(&origin_camera(), (SIZE, SIZE), point.to_array());
        // The body's color is mostly red.
        let (with, without) = (pixel(&rgba, at), pixel(&plain, at));
        assert!(with[0] > without[0] + 20, "{hole}: {with:?} {without:?}");
    }
}

#[test]
fn without_bend_the_sky_past_the_glow_is_that_of_no_body() {
    let mut target = offscreen(SIZE, SIZE);
    let plain = draw(&mut target, &scene(origin_camera(), Some(sky())));
    let direction = Vec3::new(0.2, 0.1, -1.0).normalize();
    // 1 degree: at 0.3 rad the glow has fallen by e 20 times, below what an
    // `f32` of the sky's colors holds, and the ring far more.
    let radius = 1.0_f32.to_radians();
    // With bend 1 the fade ends at 8 radii, 0.14 rad, so the far sky is the
    // same too.
    for (hole, bend) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        let body = with_body(direction, radius, hole, bend);
        let rgba = draw(&mut target, &scene(origin_camera(), Some(body)));
        assert_ne!(rgba, plain, "{hole} {bend}: the body is there");
        for y in 0..SIZE {
            for x in 0..SIZE {
                if through(x, y).angle_between(direction) > 0.3 {
                    assert_eq!(
                        pixel(&rgba, (x, y)),
                        pixel(&plain, (x, y)),
                        "{hole} {bend} at {x}, {y}"
                    );
                }
            }
        }
    }
}

#[test]
fn the_bend_shows_the_sky_that_a_point_mass_would() {
    let mut target = offscreen(SIZE, SIZE);
    // A hole, black and with a ring too thin to reach the rows checked, so
    // that they show the bent gradient and nothing else.
    let (radius, bend) = (0.1, 2.0);
    let body = with_body(Vec3::NEG_Z, radius, 1.0, bend);
    let rgba = draw(&mut target, &scene(origin_camera(), Some(body)));
    let einstein = bend * radius;
    let (mut checked, mut moved) = (0, 0);
    for y in 0..SIZE / 2 {
        let at = (SIZE / 2, y);
        // The angle from the body, straight above it.
        let t = through(at.0, at.1).angle_between(Vec3::NEG_Z);
        // Past the ring; the fade starts at 4 Einstein radii, 0.8 rad, which
        // the view does not reach.
        if t < 0.17 {
            continue;
        }
        let source = t - einstein * einstein / t;
        let want = bytes(gradient(source.sin()));
        assert_near(pixel(&rgba, at), want, 1, &format!("row {y}, t {t}"));
        checked += 1;
        if want[0].abs_diff(bytes(gradient(t.sin()))[0]) > 4 {
            moved += 1;
        }
    }
    assert!(
        checked > 40 && moved > 20,
        "{checked} rows, {moved} of them bent"
    );
}

#[test]
fn the_middle_of_the_body_and_the_point_opposite_are_like_their_neighbours() {
    let mut target = offscreen(SIZE, SIZE);
    let middle = SIZE / 2;
    for direction in [Vec3::NEG_Z, Vec3::Z] {
        for radius in [0.0, 5.0_f32.to_radians(), 30.0_f32.to_radians()] {
            for hole in [0.0, 1.0] {
                let body = with_body(direction, radius, hole, 4.0);
                let rgba = draw(&mut target, &scene(origin_camera(), Some(body)));
                let at_middle = pixel(&rgba, (middle, middle));
                for y in middle - 1..=middle + 1 {
                    for x in middle - 1..=middle + 1 {
                        // A pixel that is not a number is black or white.
                        assert_near(
                            pixel(&rgba, (x, y)),
                            at_middle,
                            4,
                            &format!("{direction}, {radius}, {hole}"),
                        );
                    }
                }
                // Black only where the hole's disc is.
                let disc = direction == Vec3::NEG_Z && radius > 0.0 && hole > 0.5;
                assert_eq!(at_middle == [0; 3], disc, "{direction}, {radius}, {hole}");
            }
        }
    }
}

#[test]
fn a_broken_camera_gives_the_picture_of_a_plausible_one() {
    let mut target = offscreen(SIZE, SIZE);
    let body = with_body(Vec3::new(0.1, 0.3, -1.0), 0.1, 0.5, 1.0);
    let broken = SceneCamera {
        position: Vec3::NAN,
        rotation: Quat::from_xyzw(0.0, 0.0, 0.0, 0.0),
        fov_y: f32::NAN,
    };
    let plausible = SceneCamera {
        fov_y: FOV_Y_FALLBACK,
        ..origin_camera()
    };
    let want = draw(&mut target, &scene(plausible, Some(body)));
    assert_eq!(draw(&mut target, &scene(broken, Some(body))), want);
    let clear = draw(&mut target, &scene(plausible, None));
    assert_ne!(want, clear);
}

#[test]
fn a_sky_that_is_not_finite_draws_nothing_and_a_bad_clear_color_is_black() {
    let mut target = offscreen(SIZE, SIZE);
    let none = draw(&mut target, &scene(origin_camera(), None));
    let mut broken = sky();
    broken.zenith[0] = f32::NAN;
    let rgba = draw(&mut target, &scene(origin_camera(), Some(broken)));
    assert_eq!(rgba, none);
    // The sky covers the clear color wholly, whatever it is.
    let want = draw(&mut target, &scene(origin_camera(), Some(sky())));
    let bad_clear = Scene {
        clear: [f32::NAN, f32::INFINITY, 0.0],
        ..scene(origin_camera(), Some(sky()))
    };
    assert_eq!(draw(&mut target, &bad_clear), want);
}

#[test]
fn a_reload_of_the_sky_swaps_it_or_is_refused() {
    let mut target = offscreen(SIZE, SIZE);
    let scene = scene(origin_camera(), Some(sky()));
    let before = draw(&mut target, &scene);
    let reload = |target: &mut Offscreen, source: &str| {
        pollster::block_on(target.reload_shader("sky", source))
    };

    let last = "return vec4<f32>(mix(sky.clear.rgb, color, sky.clear.w), 1.0);";
    assert!(SKY_SOURCE.contains(last), "the shader's text changed");
    for broken in [
        SKY_SOURCE.replace(last, "return 1.0;"),
        SKY_SOURCE.replace("fn fs_main", "fn fragment_main"),
    ] {
        let error = reload(&mut target, &broken).expect_err("refused");
        assert!(matches!(error, ShaderError::Invalid(_)), "{error:?}");
        assert_eq!(draw(&mut target, &scene), before);
    }

    let red = SKY_SOURCE.replace(last, "return vec4<f32>(1.0, 0.0, 0.0, 1.0);");
    reload(&mut target, &red).expect("valid source");
    let after = draw(&mut target, &scene);
    assert_eq!(pixel(&after, (0, 0)), [255, 0, 0]);
    reload(&mut target, SKY_SOURCE).expect("the shipped source");
    assert_eq!(draw(&mut target, &scene), before);
}

/// [`sky`] with a layer of clouds of `cover`.
fn cloudy(cover: f32) -> SceneSky {
    let mut sky = sky();
    sky.clouds.cover = cover;
    sky
}

/// `sky` with its clouds drifted by `drift` cells.
fn drifted(mut sky: SceneSky, drift: [f64; 2]) -> SceneSky {
    sky.clouds.drift = drift;
    sky
}

/// A camera at `position` looking straight up.
fn looking_up(position: Vec3) -> SceneCamera {
    SceneCamera {
        position,
        rotation: Quat::from_rotation_x(90.0_f32.to_radians()),
        ..origin_camera()
    }
}

/// The color of a cloud that fills a pixel looking along a direction of height
/// `y`, in front of `behind`.
fn under_cloud(behind: [f32; 3], y: f32) -> [f32; 3] {
    let amount = 0.95 * (-1.0 / (15.0 * y)).exp();
    let grey = sky().clouds.brightness;
    behind.map(|c| c + (grey - c) * amount)
}

/// How many pixels of two pictures differ by more than `tolerance`.
fn differing(a: &[u8], b: &[u8], tolerance: u8) -> usize {
    a.chunks_exact(4)
        .zip(b.chunks_exact(4))
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > tolerance))
        .count()
}

#[test]
fn with_no_cover_there_is_no_cloud_whatever_the_rest() {
    let mut target = offscreen(SIZE, SIZE);
    let camera = looking_up(Vec3::ZERO);
    let want = draw(&mut target, &scene(camera, Some(sky())));
    let mut other = drifted(cloudy(0.0), [3.3, -7.1]);
    other.clouds.size = 50.0;
    other.clouds.brightness = 0.0;
    other.clouds.height = 30.0;
    assert_eq!(draw(&mut target, &scene(camera, Some(other))), want);
    other.clouds.cover = 0.5;
    assert_ne!(draw(&mut target, &scene(camera, Some(other))), want);
}

#[test]
fn a_full_cover_leaves_no_gap_overhead() {
    let mut target = offscreen(SIZE, SIZE);
    let camera = looking_up(Vec3::ZERO);
    let rgba = draw(&mut target, &scene(camera, Some(cloudy(1.0))));
    for y in 0..SIZE {
        for x in 0..SIZE {
            // Turned up, the camera's forward is the world's height.
            let height = -through(x, y).z;
            let want = bytes(under_cloud(gradient(height), height));
            assert_near(pixel(&rgba, (x, y)), want, 1, &format!("{x}, {y}"));
        }
    }
}

#[test]
fn a_drift_of_a_period_gives_the_same_picture_and_the_wrap_has_no_seam() {
    let mut target = offscreen(SIZE, SIZE);
    let camera = looking_up(Vec3::ZERO);
    let mut draw_at = |drift| {
        draw(
            &mut target,
            &scene(camera, Some(drifted(cloudy(0.5), drift))),
        )
    };
    let want = draw_at([0.0; 2]);
    assert_eq!(draw_at([256.0, -256.0]), want);
    assert_ne!(draw_at([0.7, 0.0]), want);
    // The origin goes from 0 to just under the period, which the shader's
    // lattice must take as the neighbour of 0.
    assert_eq!(differing(&draw_at([1e-4, 1e-4]), &want, 3), 0);
}

#[test]
fn moving_the_camera_is_drifting_the_clouds_the_other_way() {
    let mut target = offscreen(SIZE, SIZE);
    let mut sky = cloudy(0.5);
    sky.clouds.size = 512.0;
    let at_origin = draw(&mut target, &scene(looking_up(Vec3::ZERO), Some(sky)));
    let moved = looking_up(Vec3::new(128.0, 0.0, -256.0));
    let after = draw(&mut target, &scene(moved, Some(sky)));
    assert_ne!(after, at_origin);
    let against = drifted(sky, [-0.25, 0.5]);
    let drift = draw(&mut target, &scene(looking_up(Vec3::ZERO), Some(against)));
    assert_eq!(drift, after);
}

#[test]
fn a_cloud_covers_a_sun_and_not_a_hole() {
    let mut target = offscreen(SIZE, SIZE);
    let camera = looking_up(Vec3::ZERO);
    let middle = SIZE / 2;
    let under = bytes(under_cloud(BODY_COLOR, 1.0));
    // The clouds are on the bent ray. Where the bend is strong, at the middle
    // of the body it comes from the other side of the sky, under the horizon,
    // where the layer is not; where it is weak, from next to the body. The very
    // middle, which the target, of an odd size, has a pixel at, must do as its
    // neighbours: with an Einstein radius (`0.1 * bend`) under a pixel (0.011),
    // a little over one and far over it. A pixel that is not a number is black
    // or white.
    for (hole, bend, want) in [
        (0.0, 0.0, under),
        (0.0, 0.01, under),
        (0.0, 0.05, under),
        (0.0, 0.2, under),
        (0.0, 2.0, bytes(BODY_COLOR)),
        (1.0, 0.0, [0; 3]),
        (1.0, 2.0, [0; 3]),
    ] {
        let mut sky = with_body(Vec3::Y, 0.1, hole, bend);
        sky.clouds.cover = 1.0;
        let rgba = draw(&mut target, &scene(camera, Some(sky)));
        for y in middle - 1..=middle + 1 {
            for x in middle - 1..=middle + 1 {
                let what = format!("hole {hole}, bend {bend} at {x}, {y}");
                assert_near(pixel(&rgba, (x, y)), want, 2, &what);
            }
        }
    }
}

#[test]
fn clouds_seen_edge_on_fade_away() {
    let mut target = offscreen(SIZE, SIZE);
    // The layer is at 800, and its cells are 400 blocks: a quarter of one, 100,
    // is where the fade ends. Under it and over it.
    for side in [-1.0, 1.0] {
        for (off, seen) in [(4.0, false), (100.0, true)] {
            let camera = SceneCamera {
                position: Vec3::new(0.0, 800.0 + side * off, 0.0),
                ..origin_camera()
            };
            let clear = draw(&mut target, &scene(camera, Some(sky())));
            let rgba = draw(&mut target, &scene(camera, Some(cloudy(1.0))));
            let cloudy = differing(&rgba, &clear, 2);
            assert_eq!(cloudy > 500, seen, "{side} {off}: {cloudy} pixels");
            assert!(seen || cloudy == 0, "{side} {off}: {cloudy} pixels");
        }
    }
}

#[test]
fn a_cover_near_none_gives_hardly_any_cloud() {
    let mut target = offscreen(SIZE, SIZE);
    let camera = looking_up(Vec3::ZERO);
    // Small cells, so that the view holds many of them, among which some noise
    // passes the threshold of so little cover.
    let with = |cover: f32| {
        let mut sky = cloudy(cover);
        sky.clouds.size = 50.0;
        sky
    };
    let clear = draw(&mut target, &scene(camera, Some(with(0.0))));
    let little = draw(&mut target, &scene(camera, Some(with(0.01))));
    assert_eq!(differing(&little, &clear, 10), 0);
    let more = draw(&mut target, &scene(camera, Some(with(0.1))));
    assert!(differing(&more, &clear, 10) > 100);
}

#[test]
fn from_above_the_layer_the_clouds_are_below_the_horizon() {
    let mut target = offscreen(SIZE, SIZE);
    // Above the layer, and level with it, where it is seen edge-on.
    for (height, seen) in [(1000.0, true), (800.0, false)] {
        let camera = SceneCamera {
            position: Vec3::new(0.0, height, 0.0),
            ..origin_camera()
        };
        let clear = draw(&mut target, &scene(camera, Some(sky())));
        let rgba = draw(&mut target, &scene(camera, Some(cloudy(1.0))));
        let above = (SIZE * (SIZE / 2) * 4) as usize;
        assert_eq!(rgba[..above], clear[..above], "{height}");
        // The rows well below the horizon, where the fade with the distance is
        // weak.
        let below = (SIZE * (SIZE * 3 / 4) * 4) as usize;
        if seen {
            let pixels = rgba[below..].len() / 4;
            assert_eq!(differing(&rgba[below..], &clear[below..], 8), pixels);
        } else {
            assert_eq!(rgba, clear, "{height}");
        }
    }
}

/// The color of the sRGB channels `rgb`, linear.
fn linear(rgb: [f32; 3]) -> [f32; 3] {
    rgb.map(srgb_to_linear)
}

/// The engine's default colors and clouds, with a black hole of `radius`
/// degrees and bend 2 towards `direction`.
fn default_sky_with_hole(direction: Vec3, radius: f32) -> SceneSky {
    SceneSky {
        amount: 1.0,
        horizon: linear([0.72, 0.84, 0.95]),
        zenith: linear([0.16, 0.36, 0.72]),
        clouds: SceneClouds {
            cover: 0.4,
            height: 800.0,
            size: 400.0,
            brightness: srgb_to_linear(0.95),
            drift: [0.0; 2],
        },
        body: SceneBody {
            direction: direction.to_array(),
            radius: radius.to_radians(),
            color: linear([1.0, 0.85, 0.6]),
            hole: 1.0,
            bend: 2.0,
        },
    }
}

/// The sky against `tests/golden/sky.png`: the gradient, the clouds and a black
/// hole that bends both, as the sandbox's scene `sky` looks at them, with no
/// block. A change of a constant of `sky.wgsl` means a new reference, which the
/// owner accepts.
#[test]
fn sky_golden() {
    const WIDTH: u32 = 320;
    const HEIGHT: u32 = 180;
    let mut target = offscreen(WIDTH, HEIGHT);
    // 25 degrees to the left of -Z, the body 28 up.
    let (heading, elevation) = (25.0_f32.to_radians(), 28.0_f32.to_radians());
    let direction = Quat::from_rotation_y(heading) * Quat::from_rotation_x(elevation) * Vec3::NEG_Z;
    let camera = SceneCamera {
        position: Vec3::new(0.0, 140.0, 200.0),
        rotation: Quat::from_rotation_y(heading) * Quat::from_rotation_x(0.2),
        ..origin_camera()
    };
    let sky = default_sky_with_hole(direction, 4.0);
    let rgba = draw(&mut target, &scene(camera, Some(sky)));
    assert_matches_golden("sky", WIDTH, HEIGHT, &rgba);
}

/// The middle of the `gpu.scene` times of `frames` renders of `scene`, after
/// as many to warm the GPU up.
fn median_scene_time(target: &mut Offscreen, scene: &Scene<'_>, frames: usize) -> f64 {
    let mut metrics = Metrics::new();
    let mut times = Vec::with_capacity(frames);
    // Each render records the time of the one before.
    for frame in 0..=2 * frames {
        target.render(scene, None, &mut metrics).expect("render");
        metrics.end_frame(Instant::now());
        if frame > frames {
            let time = metrics
                .last_frame()
                .find(|&(metric, _)| metric == GPU_SCENE)
                .expect("an adapter with timestamp queries")
                .1;
            times.push(time.as_secs_f64() * 1e3);
        }
    }
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

/// The worst case of the sky: it fills 1920x1080, straight up, so that every
/// pixel computes all the octaves of the clouds, with a black hole of 10
/// degrees and bend 2 in the middle. M19 takes at most 0.5 ms over an empty
/// scene on an RTX 3060.
#[test]
#[ignore = "measures: cargo test -p hive-render --release -- --ignored --nocapture worst_case"]
fn the_worst_case_of_the_sky() {
    let mut target = offscreen(1920, 1080);
    let camera = looking_up(Vec3::new(0.0, 140.0, 200.0));
    let sky = default_sky_with_hole(Vec3::Y, 10.0);
    // In turns, so that a change of the GPU's clock reaches both.
    for run in 1..=3 {
        let empty = median_scene_time(&mut target, &scene(camera, None), 200);
        let full = median_scene_time(&mut target, &scene(camera, Some(sky)), 200);
        println!(
            "run {run}: gpu.scene {empty:.4} ms empty, {full:.4} ms with the sky, \
             {:.4} ms more",
            full - empty
        );
    }
}
