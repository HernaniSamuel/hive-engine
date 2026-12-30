//! What the renderer is asked to draw: a camera, some cubes, chunks kept on the
//! GPU (as cubes or as meshes), outlined boxes, a crosshair, a clear color,
//! the light and the sky.
//!
//! Plain data in world space (ADR 0010: right-handed, +Y up, a camera with the
//! identity rotation looks along −Z), and the one function that turns the
//! camera into the matrix the shader uses.

use bytemuck::{Pod, Zeroable};
use glam::camera::rh::proj::directx as proj;
use glam::{Mat4, Quat, Vec3};
use hive_mesh::ChunkMesh;

/// The distance of the near plane, in metres. Everything closer to the camera
/// is clipped. Small enough that a cube one block away from the face shows
/// whole and large enough that the depth buffer keeps its precision
/// (reverse-Z with an infinite far plane has none to lose at the far end).
pub(crate) const NEAR_PLANE: f32 = 0.05;

/// The camera of a [`Scene`]: where it is and which way it looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneCamera {
    /// Where the camera is, in world space. A non-finite one is taken as the
    /// origin.
    pub position: Vec3,
    /// The rotation that takes the camera's own axes (−Z forward, +X right,
    /// +Y up) to the world's. A rotation that is not of unit length is
    /// normalized; a zero or non-finite one is taken as the identity.
    pub rotation: Quat,
    /// The vertical field of view, in radians. Clamped to
    /// [`FOV_Y_RANGE`]; a NaN one is taken as [`FOV_Y_FALLBACK`].
    pub fov_y: f32,
}

/// The vertical fields of view [`view_projection`] accepts, in radians: 1 to
/// 179 degrees. At 0 the picture is a point and at 180 degrees and beyond the
/// projection inverts, so a value outside is clamped rather than left to give
/// a blank frame.
pub const FOV_Y_RANGE: std::ops::RangeInclusive<f32> =
    1.0_f32.to_radians()..=179.0_f32.to_radians();

/// The vertical field of view used in place of a NaN one: 90 degrees, a
/// right angle, which has no reason to be nearer one end of
/// [`FOV_Y_RANGE`] than the other.
pub const FOV_Y_FALLBACK: f32 = std::f32::consts::FRAC_PI_2;

/// One cube to draw: 52 bytes with no padding, the layout of the instance
/// vertex buffer the cube pipeline reads.
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
#[repr(C)]
pub struct CubeInstance {
    /// The middle of the cube, in world space.
    pub center: [f32; 3],
    /// The length of an edge, in metres.
    pub size: f32,
    /// Linear RGB, shown by the faces that have no texture. Cubes are opaque.
    pub color: [f32; 3],
    /// The layer of the texture array each face shows, in the face order +X,
    /// −X, +Y, −Y, +Z, −Z: the same numbers as a mesh's record carries, so
    /// [`NO_TEXTURE`](hive_mesh::NO_TEXTURE), or any layer past the array's
    /// last, shows `color`.
    pub textures: [u32; 6],
}

/// The one directional light of a [`Scene`], on top of the ambient light that
/// reaches every face (`cube.wgsl` and `mesh.wgsl`, which hold its share and
/// the light's).
///
/// The default is the fixed sun the engine had before the light was part of
/// the scene: towards (0.3, 1, 0.5), normalized, at full strength.
///
/// A light with a number that is not finite, in the direction or in the
/// strength, is taken whole as the default one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneLight {
    /// The direction towards the light, in world space. It is normalized; one
    /// shorter than 1e-3 is taken as straight up (+Y).
    pub direction: [f32; 3],
    /// What multiplies the light that depends on the angle: 1 is the full
    /// light, 0 leaves the ambient light alone. Clamped to 0..=1.
    pub strength: f32,
}

impl Default for SceneLight {
    fn default() -> Self {
        Self {
            direction: Vec3::new(0.3, 1.0, 0.5).normalize().to_array(),
            strength: 1.0,
        }
    }
}

/// A direction shorter than this has no meaningful way: it is taken as
/// straight up.
const SHORTEST_DIRECTION: f64 = 1e-3;

/// The unit vector along a finite `direction`, straight up (+Y) for one shorter
/// than [`SHORTEST_DIRECTION`].
fn unit_or_up(direction: Vec3) -> Vec3 {
    // In `f64`: the square of a large `f32` is infinite, and such a direction
    // is still one.
    let long = direction.as_dvec3();
    let length = long.length();
    if length < SHORTEST_DIRECTION {
        Vec3::Y
    } else {
        (long / length).as_vec3()
    }
}

impl SceneLight {
    /// The light as the shaders take it: the type's docs applied.
    pub(crate) fn sanitised(self) -> Self {
        let direction = Vec3::from_array(self.direction);
        if !direction.is_finite() || !self.strength.is_finite() {
            return Self::default();
        }
        Self {
            direction: unit_or_up(direction).to_array(),
            strength: self.strength.clamp(0.0, 1.0),
        }
    }
}

/// The largest radius of [`SceneBody`], in radians: 30 degrees.
const MAX_BODY_RADIUS: f32 = 30.0_f32.to_radians();

/// The sky of a [`Scene`], painted behind every block (`sky.wgsl`): a gradient
/// from the horizon to the zenith and a body, which is a sun or a black hole.
///
/// A sky with a number that is not finite, in any field, is taken as `None`;
/// every other number is clamped to the range of its field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneSky {
    /// How much of the sky covers [`Scene::clear`]: 0 leaves the clear color
    /// alone, and then nothing is drawn (as with `None`); 1 leaves the sky
    /// alone. Clamped to 0..=1.
    pub amount: f32,
    /// The color level with the camera, and everywhere below, linear RGB.
    /// Each channel is clamped to 0..=1.
    pub horizon: [f32; 3],
    /// The color straight up, linear RGB. Each channel is clamped to 0..=1.
    pub zenith: [f32; 3],
    /// The layer of clouds, in front of a sun and behind a black hole's disc
    /// and ring.
    pub clouds: SceneClouds,
    /// The sun or black hole.
    pub body: SceneBody,
}

/// The layer of clouds of a [`SceneSky`]: a flat one, at one altitude.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneClouds {
    /// How much of the layer is cloud: 0 none, 1 no gap. Clamped to 0..=1.
    pub cover: f32,
    /// The altitude of the layer in the world, in blocks. Clamped to 0..=4096.
    pub height: f32,
    /// The size of a cell of the pattern, in blocks. Clamped to 50..=2000.
    pub size: f32,
    /// The grey of a cloud, linear. Clamped to 0..=1.
    pub brightness: f32,
    /// How far the wind has moved the pattern, along x and z, in cells
    /// (blocks over `size`). Not clamped: the pattern repeats.
    pub drift: [f64; 2],
}

/// The sun or black hole of a [`SceneSky`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneBody {
    /// The direction towards the body, in world space. It is normalized; one
    /// shorter than 1e-3 is taken as straight up (+Y).
    pub direction: [f32; 3],
    /// The radius of the disc as an angle, in radians; 0 draws no body and
    /// bends nothing. Clamped to 0 to 30 degrees.
    pub radius: f32,
    /// The color of the sun's disc and glow, and of the hole's ring, linear
    /// RGB. Each channel is clamped to 0..=1.
    pub color: [f32; 3],
    /// What the body is: 0 a sun, 1 a black hole, between them a mix. Clamped
    /// to 0..=1.
    pub hole: f32,
    /// How far the sky bends around the body, in radii of the disc: the angle
    /// of the Einstein ring is `bend * radius`. 0 bends nothing. Clamped to
    /// 0..=4.
    pub bend: f32,
}

/// `color` with each channel in 0..=1. The channels are finite.
fn clamped_color(color: [f32; 3]) -> [f32; 3] {
    color.map(|channel| channel.clamp(0.0, 1.0))
}

impl SceneSky {
    /// The sky as it is painted, the type's docs applied: `None` where nothing
    /// is to be drawn, because a number is not finite or `amount` is 0.
    pub(crate) fn sanitised(self) -> Option<Self> {
        let Self {
            amount,
            horizon,
            zenith,
            clouds,
            body,
        } = self;
        let numbers = [
            amount,
            clouds.cover,
            clouds.height,
            clouds.size,
            clouds.brightness,
            body.radius,
            body.hole,
            body.bend,
        ];
        let vectors = [horizon, zenith, body.direction, body.color];
        let finite = numbers.iter().all(|n| n.is_finite())
            && vectors.iter().flatten().all(|n| n.is_finite())
            && clouds.drift.iter().all(|n| n.is_finite());
        let amount = amount.clamp(0.0, 1.0);
        if !finite || amount <= 0.0 {
            return None;
        }
        Some(Self {
            amount,
            horizon: clamped_color(horizon),
            zenith: clamped_color(zenith),
            clouds: SceneClouds {
                cover: clouds.cover.clamp(0.0, 1.0),
                height: clouds.height.clamp(0.0, 4096.0),
                size: clouds.size.clamp(50.0, 2000.0),
                brightness: clouds.brightness.clamp(0.0, 1.0),
                drift: clouds.drift,
            },
            body: SceneBody {
                direction: unit_or_up(Vec3::from_array(body.direction)).to_array(),
                radius: body.radius.clamp(0.0, MAX_BODY_RADIUS),
                color: clamped_color(body.color),
                hole: body.hole.clamp(0.0, 1.0),
                bend: body.bend.clamp(0.0, 4.0),
            },
        })
    }
}

/// One frame's worth of things to draw.
#[derive(Clone, Copy, Debug)]
pub struct Scene<'a> {
    /// The color the target is cleared to, linear RGB.
    pub clear: [f32; 3],
    /// Where the scene is seen from.
    pub camera: SceneCamera,
    /// The light on the faces of the cubes and the meshes.
    pub light: SceneLight,
    /// The sky, painted where no cube or chunk is, over `clear`; `None` leaves
    /// the clear color and draws nothing. The x-ray edges, the boxes, the
    /// chunks' borders and the crosshair stay over it.
    pub sky: Option<SceneSky>,
    /// The cubes, drawn with a depth test, in any order. Uploaded every frame:
    /// for cubes that change all the time.
    pub cubes: &'a [CubeInstance],
    /// The chunks, drawn after `cubes`: cubes with the cube pipeline, meshes
    /// with the mesh one. Their geometry stays on the GPU between frames (see
    /// [`SceneChunk`]). Origins must be distinct: a repeated one shares one
    /// buffer, drawn once, and uploads on every frame its versions differ.
    /// Chunks the scene lacks are freed whatever else it holds.
    pub chunks: &'a [SceneChunk<'a>],
    /// The boxes whose twelve edges are drawn, hidden where a cube or a chunk
    /// is in front of them. Uploaded every frame.
    pub boxes: &'a [SceneBox],
    /// The color, linear RGB, of a crosshair drawn in the middle of the target
    /// with a dark edge around it, over everything in the scene and under the
    /// debug UI; `None` draws none.
    pub crosshair: Option<[f32; 3]>,
}

/// A box outlined by its twelve edges, 1 px lines, in world space.
///
/// The edges are tested against the depth of what was drawn (they show where
/// they are no farther) and write none. There is no depth bias (WebGPU allows
/// none on lines), so a box around a cube must be a little larger than the
/// cube, or its edges and the cube's faces fight for the same depth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneBox {
    /// The corner with the smallest coordinates.
    pub min: [f32; 3],
    /// The corner with the largest coordinates.
    pub max: [f32; 3],
    /// The color of the edges, linear RGB.
    pub color: [f32; 3],
}

/// What a [`SceneChunk`] is drawn from.
#[derive(Clone, Copy, Debug)]
pub enum ChunkGeometry<'a> {
    /// Instanced cubes in world space, like [`Scene::cubes`]: one instance a
    /// block (M3's way of drawing a chunk).
    Cubes(&'a [CubeInstance]),
    /// A mesh from `hive-mesh`, in chunk-local positions: the renderer adds
    /// the chunk's [`origin`](SceneChunk::origin). Its records are uploaded as
    /// they are.
    Mesh(&'a ChunkMesh),
}

/// A chunk the renderer keeps on the GPU between frames.
///
/// The renderer holds one set of buffers per `origin`, and uploads `geometry`
/// only in a frame where `version` differs from the one it stored; a frame
/// whose scene lacks an `origin` frees its buffers, and so does one that
/// carries the other kind of geometry for it. So the caller promises that one
/// `origin` and `version` always mean the same `geometry` (a version never
/// reused for other geometry), and the cost of a chunk that does not change is
/// a draw call, not an upload. A caller that changes a chunk's geometry in
/// place (`remesh every frame`) gives it a new version each time.
///
/// The caller also promises that the geometry lies inside the box of `size`
/// blocks on each side whose minimum corner is `origin`, and that `size`
/// changes only with `version`. A chunk whose box is outside the camera's view
/// is not drawn
/// ([`RenderSettings::frustum_culling`](crate::RenderSettings)), so geometry
/// outside the box disappears with it; nothing checks this.
#[derive(Clone, Copy, Debug)]
pub struct SceneChunk<'a> {
    /// The chunk's minimum corner, in blocks: the key its buffers are kept under.
    pub origin: [i64; 3],
    /// The length of the chunk's edge, in blocks: the box the geometry lies
    /// in, which culling tests and the chunk borders outline.
    pub size: u32,
    /// What the caller says `geometry` is a version of; compared for equality
    /// only (it need not grow).
    pub version: u64,
    /// The chunk's cubes or mesh.
    pub geometry: ChunkGeometry<'a>,
}

/// `fov_y` as the matrix takes it: clamped to [`FOV_Y_RANGE`], and
/// [`FOV_Y_FALLBACK`] for a NaN.
fn sanitised_fov_y(fov_y: f32) -> f32 {
    if fov_y.is_nan() {
        FOV_Y_FALLBACK
    } else {
        fov_y.clamp(*FOV_Y_RANGE.start(), *FOV_Y_RANGE.end())
    }
}

/// The side of a pixel at distance 1 in front of the camera, in blocks, for a
/// target `height` pixels high: the height of the view there,
/// `2 * tan(fov_y / 2)`, shared among the pixels. `fov_y` is sanitised as
/// [`view_projection`] does it, so that both describe the same view. The
/// shaders widen faces by a fraction of it (ADR 0040).
pub(crate) fn pixel_size(fov_y: f32, height: u32) -> f32 {
    2.0 * (sanitised_fov_y(fov_y) / 2.0).tan() / height as f32
}

/// `camera` with every field as the renderer takes it: what its docs say a bad
/// value gives, and the rotation of unit length. The one place that does it,
/// for the matrix and for the sky.
pub(crate) fn sanitised_camera(camera: &SceneCamera) -> SceneCamera {
    let q = camera.rotation;
    let rotation = if q.is_finite() && q.length_squared() > f32::MIN_POSITIVE {
        q.normalize()
    } else {
        Quat::IDENTITY
    };
    let position = if camera.position.is_finite() {
        camera.position
    } else {
        Vec3::ZERO
    };
    SceneCamera {
        position,
        rotation,
        fov_y: sanitised_fov_y(camera.fov_y),
    }
}

/// The matrix that takes a world-space point to clip space for `camera` and a
/// target of the given `aspect` (width over height).
///
/// A reverse-Z projection with an infinite far plane (ADR 0010), in WebGPU's
/// clip space (depth 0 to 1, +Y up): a point on the near plane has depth 1
/// after the perspective divide, one infinitely far has depth 0. The view
/// matrix is the inverse of the camera's rigid transform, built from the
/// conjugate rotation instead of a general matrix inverse.
///
/// Every field of `camera` is sanitised as its docs say, so a bad camera
/// gives a picture from a plausible viewpoint instead of a NaN matrix and a
/// blank frame. Nothing is logged: this runs every frame, and the picture
/// itself shows that the camera is wrong.
pub fn view_projection(camera: &SceneCamera, aspect: f32) -> Mat4 {
    let SceneCamera {
        position,
        rotation,
        fov_y,
    } = sanitised_camera(camera);
    let inverse = rotation.inverse();
    let view = Mat4::from_rotation_translation(inverse, inverse * -position);
    // glam 0.34 keeps its projections in `camera::rh::proj`, by clip-space
    // convention; `directx` is WebGPU's (the older `Mat4::perspective_*_rh`
    // constructors no longer exist).
    proj::perspective_infinite_reverse(fov_y, aspect, NEAR_PLANE) * view
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOV_Y: f32 = 70.0_f32 * (std::f32::consts::PI / 180.0);

    fn camera() -> SceneCamera {
        SceneCamera {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            fov_y: FOV_Y,
        }
    }

    /// The point after the perspective divide: x and y in −1..1 are inside
    /// the screen, z is the depth.
    fn ndc(matrix: Mat4, point: Vec3) -> Vec3 {
        let clip = matrix * point.extend(1.0);
        clip.truncate() / clip.w
    }

    #[test]
    fn the_default_light_is_the_unit_direction_of_the_old_sun_at_full_strength() {
        let light = SceneLight::default();
        let want = Vec3::new(0.3, 1.0, 0.5) / 1.34_f32.sqrt();
        assert!(Vec3::from_array(light.direction).abs_diff_eq(want, 1e-6));
        assert!((light.strength - 1.0).abs() < f32::EPSILON);
    }

    fn assert_direction(light: SceneLight, want: [f32; 3]) {
        let got = Vec3::from_array(light.direction);
        assert!(got.abs_diff_eq(Vec3::from_array(want), 1e-6), "{light:?}");
    }

    #[test]
    fn a_light_is_normalized_and_clamped_and_a_short_one_points_up() {
        let sanitised = |direction, strength| {
            SceneLight {
                direction,
                strength,
            }
            .sanitised()
        };
        let long = sanitised([0.0, 0.0, -7.0], 0.5);
        assert_direction(long, [0.0, 0.0, -1.0]);
        assert!((long.strength - 0.5).abs() < f32::EPSILON);
        // Too large to be squared in `f32`.
        assert_direction(sanitised([3e30, 0.0, 0.0], 1.0), [1.0, 0.0, 0.0]);
        for short in [[0.0; 3], [5e-4, 0.0, 0.0], [0.0, -9e-4, 0.0]] {
            assert_direction(sanitised(short, 1.0), [0.0, 1.0, 0.0]);
        }
        assert_direction(sanitised([0.0, -2e-3, 0.0], 1.0), [0.0, -1.0, 0.0]);
        assert!((sanitised([0.0, 1.0, 0.0], 3.0).strength - 1.0).abs() < f32::EPSILON);
        assert!(sanitised([0.0, 1.0, 0.0], -1.0).strength.abs() < f32::EPSILON);
    }

    #[test]
    fn a_light_that_is_not_finite_is_the_default_one() {
        for (direction, strength) in [
            ([f32::NAN, 1.0, 0.0], 0.5),
            ([0.0, f32::INFINITY, 0.0], 0.5),
            ([1.0, 0.0, 0.0], f32::NAN),
            ([1.0, 0.0, 0.0], f32::NEG_INFINITY),
        ] {
            let light = SceneLight {
                direction,
                strength,
            };
            assert_eq!(light.sanitised(), SceneLight::default(), "{light:?}");
        }
    }

    fn sky() -> SceneSky {
        SceneSky {
            amount: 0.5,
            horizon: [0.1, 0.2, 0.3],
            zenith: [0.4, 0.5, 0.6],
            clouds: SceneClouds {
                cover: 0.4,
                height: 800.0,
                size: 400.0,
                brightness: 0.9,
                drift: [1e9, -3.5],
            },
            body: SceneBody {
                direction: [0.0, 0.0, -1.0],
                radius: 0.1,
                color: [1.0, 0.8, 0.6],
                hole: 0.5,
                bend: 2.0,
            },
        }
    }

    #[test]
    fn a_sky_within_its_ranges_is_taken_as_it_is() {
        assert_eq!(sky().sanitised(), Some(sky()));
    }

    #[test]
    fn a_sky_with_a_number_that_is_not_finite_or_with_no_amount_is_none() {
        let edits: [fn(&mut SceneSky, f32); 13] = [
            |s, n| s.amount = n,
            |s, n| s.horizon[1] = n,
            |s, n| s.zenith[2] = n,
            |s, n| s.clouds.cover = n,
            |s, n| s.clouds.height = n,
            |s, n| s.clouds.size = n,
            |s, n| s.clouds.brightness = n,
            |s, n| s.clouds.drift[1] = f64::from(n),
            |s, n| s.body.direction[0] = n,
            |s, n| s.body.radius = n,
            |s, n| s.body.color[0] = n,
            |s, n| s.body.hole = n,
            |s, n| s.body.bend = n,
        ];
        for (i, edit) in edits.into_iter().enumerate() {
            for n in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                let mut sky = sky();
                edit(&mut sky, n);
                assert_eq!(sky.sanitised(), None, "field {i}, {n}");
            }
        }
        for amount in [0.0, -0.0, -1.0] {
            let sky = SceneSky { amount, ..sky() };
            assert_eq!(sky.sanitised(), None, "{amount}");
        }
    }

    #[test]
    fn a_skys_numbers_are_clamped_to_their_ranges() {
        let with = |n: f32| {
            let mut sky = sky();
            sky.amount = n.max(1.0);
            sky.horizon = [n; 3];
            sky.zenith = [n; 3];
            sky.clouds.cover = n;
            sky.clouds.height = n;
            sky.clouds.size = n;
            sky.clouds.brightness = n;
            sky.body.radius = n;
            sky.body.color = [n; 3];
            sky.body.hole = n;
            sky.body.bend = n;
            sky.sanitised().expect("finite")
        };
        for (n, unit, height, size, radius, bend) in [
            (-1e9, 0.0, 0.0, 50.0, 0.0, 0.0),
            (1e9, 1.0, 4096.0, 2000.0, 30.0_f32.to_radians(), 4.0),
        ] {
            let got = with(n);
            let want = SceneSky {
                amount: 1.0,
                horizon: [unit; 3],
                zenith: [unit; 3],
                clouds: SceneClouds {
                    cover: unit,
                    height,
                    size,
                    brightness: unit,
                    ..sky().clouds
                },
                body: SceneBody {
                    radius,
                    color: [unit; 3],
                    hole: unit,
                    bend,
                    ..sky().body
                },
            };
            assert_eq!(got, want, "{n}");
        }
    }

    #[test]
    fn a_bodys_direction_is_normalized_and_a_short_one_points_up() {
        for (direction, want) in [
            ([0.0, 0.0, -7.0], [0.0, 0.0, -1.0]),
            ([3e30, 0.0, 0.0], [1.0, 0.0, 0.0]),
            ([5e-4, 0.0, 0.0], [0.0, 1.0, 0.0]),
            ([0.0; 3], [0.0, 1.0, 0.0]),
        ] {
            let mut sky = sky();
            sky.body.direction = direction;
            let got = sky.sanitised().expect("finite").body.direction;
            assert!(
                Vec3::from_array(got).abs_diff_eq(Vec3::from_array(want), 1e-6),
                "{direction:?}: {got:?}"
            );
        }
    }

    #[test]
    fn a_cube_instance_is_52_bytes_with_no_padding() {
        assert_eq!(size_of::<CubeInstance>(), 52);
        assert_eq!(align_of::<CubeInstance>(), 4);
    }

    #[test]
    fn a_point_on_the_near_plane_has_depth_one() {
        let matrix = view_projection(&camera(), 16.0 / 9.0);
        let point = ndc(matrix, Vec3::new(0.0, 0.0, -NEAR_PLANE));
        assert!((point.z - 1.0).abs() < 1e-5, "{point}");
        // On the axis: the middle of the screen.
        assert!(point.x.abs() < 1e-6 && point.y.abs() < 1e-6, "{point}");
    }

    #[test]
    fn a_far_point_has_depth_near_zero_and_depth_falls_with_distance() {
        let matrix = view_projection(&camera(), 1.0);
        let far = ndc(matrix, Vec3::new(0.0, 0.0, -1.0e6)).z;
        let mid = ndc(matrix, Vec3::new(0.0, 0.0, -10.0)).z;
        let near = ndc(matrix, Vec3::new(0.0, 0.0, -1.0)).z;
        assert!(far > 0.0 && far < 1e-6, "{far}");
        assert!(far < mid && mid < near && near < 1.0, "{far} {mid} {near}");
    }

    #[test]
    fn a_point_to_the_right_is_positive_x_and_one_above_is_positive_y() {
        let matrix = view_projection(&camera(), 1.0);
        let right = ndc(matrix, Vec3::new(1.0, 0.0, -5.0));
        let above = ndc(matrix, Vec3::new(0.0, 1.0, -5.0));
        assert!(right.x > 0.0 && right.y.abs() < 1e-6, "{right}");
        assert!(above.y > 0.0 && above.x.abs() < 1e-6, "{above}");
    }

    #[test]
    fn a_point_behind_the_camera_has_a_negative_w() {
        // The GPU clips it; the test only pins that the matrix looks along −Z.
        let clip = view_projection(&camera(), 1.0) * Vec3::new(0.0, 0.0, 5.0).extend(1.0);
        assert!(clip.w < 0.0, "{clip}");
    }

    #[test]
    fn the_vertical_field_of_view_puts_its_edge_at_the_top_of_the_screen() {
        let matrix = view_projection(&camera(), 2.0);
        let edge = Vec3::new(0.0, (FOV_Y / 2.0).tan() * 3.0, -3.0);
        assert!((ndc(matrix, edge).y - 1.0).abs() < 1e-5);
        // A wider target spreads the same width over more pixels: x shrinks.
        let side = ndc(matrix, Vec3::new(1.0, 0.0, -3.0)).x;
        let square = ndc(view_projection(&camera(), 1.0), Vec3::new(1.0, 0.0, -3.0)).x;
        assert!((side * 2.0 - square).abs() < 1e-5, "{side} {square}");
    }

    #[test]
    fn the_view_follows_the_camera_position_and_rotation() {
        // A camera one metre to the right sees the origin to its left.
        let moved = SceneCamera {
            position: Vec3::new(1.0, 0.0, 0.0),
            ..camera()
        };
        assert!(ndc(view_projection(&moved, 1.0), Vec3::new(0.0, 0.0, -5.0)).x < 0.0);

        // Turned a quarter to the left (about +Y), it looks along −X: a point
        // on −X is then straight ahead.
        let turned = SceneCamera {
            rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            ..camera()
        };
        let ahead = ndc(view_projection(&turned, 1.0), Vec3::new(-5.0, 0.0, 0.0));
        assert!(ahead.x.abs() < 1e-5 && ahead.y.abs() < 1e-5, "{ahead}");
        assert!(ahead.z > 0.0 && ahead.z < 1.0, "{ahead}");
    }

    #[test]
    fn a_rotation_that_is_not_a_rotation_is_the_identity() {
        let reference = view_projection(&camera(), 1.0);
        for rotation in [Quat::from_xyzw(0.0, 0.0, 0.0, 0.0), Quat::NAN] {
            let broken = SceneCamera {
                rotation,
                ..camera()
            };
            assert_eq!(view_projection(&broken, 1.0), reference);
        }
        // Not unit length: normalized.
        let scaled = SceneCamera {
            rotation: Quat::from_xyzw(0.0, 0.0, 0.0, 3.0),
            ..camera()
        };
        let a = view_projection(&scaled, 1.0);
        assert!(a.abs_diff_eq(reference, 1e-6));
    }

    #[test]
    fn a_position_that_is_not_finite_is_the_origin() {
        let reference = view_projection(&camera(), 1.0);
        for position in [Vec3::NAN, Vec3::new(f32::INFINITY, 0.0, 0.0)] {
            let broken = SceneCamera {
                position,
                ..camera()
            };
            assert_eq!(view_projection(&broken, 1.0), reference);
        }
    }

    #[test]
    fn a_pixel_at_distance_one_is_the_views_height_shared_among_the_rows() {
        // 90 degrees see a height of 2 at distance 1.
        let right_angle = std::f32::consts::FRAC_PI_2;
        assert!((pixel_size(right_angle, 200) - 0.01).abs() < 1e-7);
        assert!((pixel_size(right_angle, 1) - 2.0).abs() < 1e-6);
        // 2 * tan(35 degrees) / 1080, by hand.
        assert!((pixel_size(FOV_Y, 1080) - 0.001_296_68).abs() < 1e-7);
        // Twice the rows, half the pixel.
        assert!((pixel_size(FOV_Y, 360) * 2.0 - pixel_size(FOV_Y, 180)).abs() < 1e-9);
    }

    #[test]
    fn a_pixels_size_takes_the_field_of_view_the_matrix_takes() {
        let narrowest = pixel_size(*FOV_Y_RANGE.start(), 180);
        let widest = pixel_size(*FOV_Y_RANGE.end(), 180);
        assert!(narrowest > 0.0 && widest.is_finite());
        assert_eq!(pixel_size(0.0, 180).to_bits(), narrowest.to_bits());
        assert_eq!(pixel_size(f32::INFINITY, 180).to_bits(), widest.to_bits());
        let fallback = pixel_size(FOV_Y_FALLBACK, 180);
        assert_eq!(pixel_size(f32::NAN, 180).to_bits(), fallback.to_bits());
    }

    #[test]
    fn a_field_of_view_out_of_range_is_clamped_and_nan_falls_back() {
        let with_fov = |fov_y| view_projection(&SceneCamera { fov_y, ..camera() }, 1.0);
        let narrowest = with_fov(*FOV_Y_RANGE.start());
        let widest = with_fov(*FOV_Y_RANGE.end());
        for fov_y in [0.0, -1.0, f32::NEG_INFINITY] {
            assert_eq!(with_fov(fov_y), narrowest, "{fov_y}");
        }
        for fov_y in [std::f32::consts::PI, 4.0, f32::INFINITY] {
            assert_eq!(with_fov(fov_y), widest, "{fov_y}");
        }
        assert_eq!(with_fov(f32::NAN), with_fov(FOV_Y_FALLBACK));
        // Every one of them is a usable matrix.
        for matrix in [narrowest, widest, with_fov(f32::NAN)] {
            assert!(matrix.is_finite(), "{matrix}");
        }
    }
}
