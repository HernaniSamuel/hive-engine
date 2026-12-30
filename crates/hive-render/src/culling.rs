//! Frustum culling: which chunks the camera's view can show, so that the
//! others are not drawn.
//!
//! The test is a chunk's box against the planes of the view, taken from the
//! very matrix the shaders use. It never rejects a box the GPU would show
//! anything of; a box near a corner of the view may be kept though nothing of
//! it shows. It knows no camera, only a matrix, so another view (a portal's, a
//! moving structure's) needs only its own matrix.

use glam::{Mat4, Vec3, Vec4};

use crate::settings::FrustumCulling;

/// How much a plane's test forgives, as a part of the sum of the absolute
/// values of the terms it adds: 2^-20, or 16 roundings of an `f32` (2^-24
/// each). The GPU and this test both round, each by a few such roundings. It
/// is under 0.001 blocks near the origin and a few blocks at 1000 km.
const SLACK: f32 = 1.0 / 1_048_576.0;

/// One side of the view: a point `p` is inside when `at · (p, 1) >= 0`.
#[derive(Clone, Copy, Debug)]
struct Plane {
    at: Vec4,
    /// `at` with the absolute values of the two rows added in place of the
    /// values: it keeps the terms that cancel in `at`, whose rounding the
    /// slack has to cover.
    size: Vec4,
}

/// The volume a view-projection matrix shows.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Frustum {
    planes: [Plane; 5],
}

impl Frustum {
    /// The planes of `view_projection`, a matrix into WebGPU's clip space with
    /// reverse-Z: left, right, bottom, top and near. There is no far plane
    /// (ADR 0010). They are not normalized, since only signs matter.
    pub(crate) fn new(view_projection: &Mat4) -> Self {
        let [x, y, z, w] = [0, 1, 2, 3].map(|row| view_projection.row(row));
        let plane = |row: Vec4, sign: f32| Plane {
            at: w + row * sign,
            size: w.abs() + row.abs(),
        };
        Self {
            planes: [
                plane(x, 1.0),
                plane(x, -1.0),
                plane(y, 1.0),
                plane(y, -1.0),
                // Depth at most 1: in reverse-Z, the near plane.
                plane(z, -1.0),
            ],
        }
    }

    /// Whether the view may show something of the chunk whose minimum corner
    /// is `origin` and whose edge is `size` blocks. A matrix or a box that
    /// makes the arithmetic NaN is seen: it is better drawn than missing.
    pub(crate) fn sees_chunk(&self, origin: [i64; 3], size: u32) -> bool {
        let half = size as f32 * 0.5;
        // As `f32`, the way the painters fill their buffers.
        let middle = Vec3::from(origin.map(|c| c as f32)) + half;
        let at_middle = middle.extend(1.0);
        let reach = (middle.abs() + half).extend(1.0);
        !self.planes.iter().any(|plane| {
            // The plane's value at the corner of the box farthest inside.
            let farthest = plane.at.dot(at_middle) + half * plane.at.truncate().abs().element_sum();
            // Written so that a NaN compares false, and draws.
            farthest + SLACK * plane.size.dot(reach) < 0.0
        })
    }
}

/// The culling of one target: the setting, and the frustum of the last frame,
/// which `Frozen` keeps using.
#[derive(Debug, Default)]
pub(crate) struct Culler {
    mode: FrustumCulling,
    /// The frustum of the last frame drawn `On` or `Off`, or the one frozen
    /// since.
    last: Option<Frustum>,
}

impl Culler {
    /// Culls the frames after this call as `mode` says. Leaving `Frozen` lets
    /// go of the frozen view at once: freezing again before a frame is drawn
    /// does not bring it back.
    pub(crate) fn set_mode(&mut self, mode: FrustumCulling) {
        // Only on leaving `Frozen`: the same mode is set again whenever any
        // other render setting changes, which must not forget the last view.
        if self.mode == FrustumCulling::Frozen && mode != FrustumCulling::Frozen {
            self.last = None;
        }
        self.mode = mode;
    }

    /// The frustum to cull this frame with, whose matrix is `view_projection`;
    /// `None` draws everything. `Frozen` gives the frustum of the last frame
    /// drawn `On` or `Off`, or, with none, of its own first frame.
    pub(crate) fn frame(&mut self, view_projection: &Mat4) -> Option<Frustum> {
        let now = || Frustum::new(view_projection);
        match self.mode {
            FrustumCulling::On => Some(*self.last.insert(now())),
            FrustumCulling::Off => {
                // Not culled with, but kept, to be frozen.
                self.last = Some(now());
                None
            }
            FrustumCulling::Frozen => Some(*self.last.get_or_insert_with(now)),
        }
    }
}

/// How many of a painter's chunks with something to draw are drawn in a frame,
/// and how many are not. An empty chunk is in neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChunkCounts {
    pub(crate) drawn: u64,
    pub(crate) culled: u64,
}

impl std::ops::Add for ChunkCounts {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            drawn: self.drawn + other.drawn,
            culled: self.culled + other.culled,
        }
    }
}

impl ChunkCounts {
    /// Whether to draw the chunk at `origin` of edge `size`: it has something
    /// to draw (`drawable`) and `frustum`, if there is one, sees it. Counts it.
    pub(crate) fn decide(
        &mut self,
        frustum: Option<&Frustum>,
        origin: [i64; 3],
        size: u32,
        drawable: bool,
    ) -> bool {
        if !drawable {
            return false;
        }
        let visible = frustum.is_none_or(|frustum| frustum.sees_chunk(origin, size));
        if visible {
            self.drawn += 1;
        } else {
            self.culled += 1;
        }
        visible
    }
}

#[cfg(test)]
mod tests {
    use glam::{Quat, Vec3};
    use hive_mesh::{ChunkMesh, NO_TEXTURE};

    use super::*;
    use crate::test_support::{
        CLEAR_BYTES, block_mesh, clear_color, gauge, offscreen, origin_camera, render_frame,
    };
    use crate::{
        ChunkGeometry, CubeInstance, FOV_Y_RANGE, Offscreen, RENDER_CHUNK_UPLOADS, RENDER_CHUNKS,
        RENDER_CHUNKS_CULLED, RENDER_TRIANGLES, RenderSettings, Scene, SceneCamera, SceneChunk,
        Wireframe, view_projection,
    };

    /// The frustum of the origin camera (looking along −Z, 70 degrees) on a
    /// square target.
    fn ahead() -> Frustum {
        Frustum::new(&view_projection(&origin_camera(), 1.0))
    }

    #[test]
    fn a_box_in_front_is_seen_and_one_behind_is_not() {
        assert!(ahead().sees_chunk([-4, -4, -20], 8));
        assert!(!ahead().sees_chunk([-4, -4, 12], 8));
        // Wholly behind the near plane, though inside the sides' cones
        // extended backwards.
        assert!(!ahead().sees_chunk([-1, -1, 1], 2));
    }

    #[test]
    fn a_box_beside_above_or_below_the_view_is_not_seen() {
        // At z = -10 to -12 the view reaches about 8 blocks to each side.
        for origin in [[30, -1, -12], [-32, -1, -12], [-1, 30, -12], [-1, -32, -12]] {
            assert!(!ahead().sees_chunk(origin, 2), "{origin:?}");
        }
    }

    #[test]
    fn a_box_around_the_camera_is_seen() {
        assert!(ahead().sees_chunk([-16, -16, -16], 32));
    }

    #[test]
    fn a_box_across_an_edge_of_the_view_is_seen() {
        // Each reaches in from outside one side: at z = -12, the edge is 8.4
        // blocks from the axis.
        for origin in [[6, -2, -12], [-10, -2, -12], [-2, 6, -12], [-2, -10, -12]] {
            assert!(ahead().sees_chunk(origin, 4), "{origin:?}");
        }
    }

    #[test]
    fn a_nan_matrix_culls_nothing() {
        let frustum = Frustum::new(&Mat4::NAN);
        for origin in [[0, 0, 0], [0, 0, 100], [-1_000, 5, 7]] {
            assert!(frustum.sees_chunk(origin, 32), "{origin:?}");
        }
    }

    /// A fixed sequence of numbers in 0..1 (a 64-bit linear congruential
    /// generator with Knuth's constants), so that a failure repeats.
    struct Sequence(u64);

    impl Sequence {
        fn next(&mut self) -> f32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 40) as f32 / (1_u64 << 24) as f32
        }

        fn between(&mut self, low: f32, high: f32) -> f32 {
            low + (high - low) * self.next()
        }
    }

    #[test]
    fn a_box_holding_a_point_inside_the_clip_volume_is_seen() {
        let mut random = Sequence(1);
        let fovs = [*FOV_Y_RANGE.start(), 1.2, *FOV_Y_RANGE.end()];
        let aspects = [0.01, 1.0, 16.0 / 9.0, 100.0];
        let mut inside = 0_u32;
        for far in [0.0, 1.0e6, -1.0e6] {
            for fov_y in fovs {
                for aspect in aspects {
                    for _ in 0..20 {
                        let camera = SceneCamera {
                            position: Vec3::splat(far)
                                + Vec3::from([0; 3].map(|_| random.between(-40.0, 40.0))),
                            rotation: Quat::from_rotation_y(random.between(-3.2, 3.2))
                                * Quat::from_rotation_x(random.between(-1.6, 1.6))
                                * Quat::from_rotation_z(random.between(-3.2, 3.2)),
                            fov_y,
                        };
                        inside += check_points(&camera, aspect, &mut random);
                    }
                }
            }
        }
        // Not vacuous: most of the points made are inside.
        assert!(inside > 20_000, "only {inside} points inside");
    }

    /// Makes points in and on the edges of `camera`'s view, and checks that
    /// the boxes holding those the matrix puts inside the clip volume are
    /// seen. Returns how many were inside.
    fn check_points(camera: &SceneCamera, aspect: f32, random: &mut Sequence) -> u32 {
        let matrix = view_projection(camera, aspect);
        let frustum = Frustum::new(&matrix);
        let tan = (camera.fov_y * 0.5).tan();
        let mut inside = 0;
        for index in 0..60 {
            // A third anywhere in the view; the others on its edges, where
            // rounding decides.
            let mut x = random.between(-1.0, 1.0);
            let mut y = random.between(-1.0, 1.0);
            match index % 3 {
                1 => x = x.signum(),
                2 => y = y.signum(),
                _ => {}
            }
            let distance = 0.05 + 200.0 * random.next() * random.next();
            let local = Vec3::new(x * tan * aspect * distance, y * tan * distance, -distance);
            let point = camera.position + camera.rotation * local;
            // The same arithmetic as a vertex shader's.
            let clip = matrix * point.extend(1.0);
            let shown = clip.x.abs() <= clip.w
                && clip.y.abs() <= clip.w
                && clip.z >= 0.0
                && clip.z <= clip.w;
            if !shown {
                continue;
            }
            inside += 1;
            for size in [1_u32, 8, 32] {
                // The box of the grid that holds the point, and the one that
                // has it on its upper faces.
                let low = point
                    .to_array()
                    .map(|c| (f64::from(c) / f64::from(size)).floor() as i64 * i64::from(size));
                let below = point
                    .to_array()
                    .map(|c| (f64::from(c) / f64::from(size)).ceil() as i64 - 1)
                    .map(|c| c * i64::from(size));
                for origin in [low, below] {
                    assert!(
                        frustum.sees_chunk(origin, size),
                        "{camera:?}, aspect {aspect}: {point} is shown, \
                         its box {origin:?} of {size} is culled"
                    );
                }
            }
        }
        inside
    }

    #[test]
    fn negative_origins_are_culled_and_seen_like_positive_ones() {
        let camera = SceneCamera {
            position: Vec3::splat(-1_000.0),
            ..origin_camera()
        };
        let frustum = Frustum::new(&view_projection(&camera, 1.0));
        assert!(frustum.sees_chunk([-1_016, -1_016, -1_064], 32));
        assert!(!frustum.sees_chunk([-1_016, -1_016, -960], 32));
        assert!(!frustum.sees_chunk([-900, -1_016, -1_064], 32));
    }

    #[test]
    fn a_culler_gives_a_frustum_when_on_and_none_when_off() {
        let matrix = view_projection(&origin_camera(), 1.0);
        let mut culler = Culler::default();
        assert!(culler.frame(&matrix).is_some());
        culler.set_mode(FrustumCulling::Off);
        assert!(culler.frame(&matrix).is_none());
        culler.set_mode(FrustumCulling::On);
        assert!(culler.frame(&matrix).is_some());
    }

    /// Whether the frustum `culler` gives for a frame seen by `camera` sees
    /// the chunk ahead of the origin camera, and the one behind it.
    fn sees_ahead_and_behind(culler: &mut Culler, camera: &SceneCamera) -> (bool, bool) {
        let frustum = culler.frame(&view_projection(camera, 1.0)).unwrap();
        (
            frustum.sees_chunk([-4, -4, -20], 8),
            frustum.sees_chunk([-4, -4, 12], 8),
        )
    }

    /// The origin camera turned half a turn: it looks along +Z.
    fn turned_back() -> SceneCamera {
        SceneCamera {
            rotation: Quat::from_rotation_y(std::f32::consts::PI),
            ..origin_camera()
        }
    }

    #[test]
    fn a_culler_frozen_keeps_the_view_of_the_last_frame_on_or_off() {
        for before in [FrustumCulling::On, FrustumCulling::Off] {
            let mut culler = Culler::default();
            culler.set_mode(before);
            culler.frame(&view_projection(&turned_back(), 1.0));
            // The last frame counts, not the first.
            culler.frame(&view_projection(&origin_camera(), 1.0));
            // The same mode set again, as when another setting changes.
            culler.set_mode(before);
            culler.set_mode(FrustumCulling::Frozen);
            for _ in 0..2 {
                assert_eq!(
                    sees_ahead_and_behind(&mut culler, &turned_back()),
                    (true, false),
                    "after {before:?}"
                );
            }
        }
    }

    #[test]
    fn a_culler_frozen_from_the_start_keeps_the_view_of_its_first_frame() {
        let mut culler = Culler::default();
        culler.set_mode(FrustumCulling::Frozen);
        for camera in [turned_back(), origin_camera()] {
            assert_eq!(sees_ahead_and_behind(&mut culler, &camera), (false, true));
        }
    }

    #[test]
    fn a_culler_that_leaves_frozen_lets_go_of_the_view() {
        for after in [FrustumCulling::On, FrustumCulling::Off] {
            let mut culler = Culler::default();
            culler.frame(&view_projection(&origin_camera(), 1.0));
            culler.set_mode(FrustumCulling::Frozen);
            // Left and frozen again with no frame between.
            culler.set_mode(after);
            culler.set_mode(FrustumCulling::Frozen);
            assert_eq!(
                sees_ahead_and_behind(&mut culler, &turned_back()),
                (false, true),
                "after {after:?}"
            );
        }
    }

    // On the GPU.

    /// The side of the pictures: enough that a block a chunk away covers a few
    /// pixels.
    const SIDE: u32 = 128;

    /// The chunk size of the grid.
    const EDGE: i64 = 32;

    /// The cells of the blocks of each chunk: its eight corners.
    fn corners() -> [[i64; 3]; 8] {
        std::array::from_fn(|i| [0, 1, 2].map(|axis| ((i >> axis) & 1) as i64 * (EDGE - 1)))
    }

    /// The origins of 3×3×3 chunks, the camera of [`turn`] in the middle one.
    fn grid() -> Vec<[i64; 3]> {
        (0..27)
            .map(|i| [i % 3, i / 3 % 3, i / 9].map(|c| (c - 1) * EDGE))
            .collect()
    }

    /// A full turn of directions from inside the middle chunk: twelve ways
    /// round, at five heights, straight up and down included.
    fn turn() -> impl Iterator<Item = SceneCamera> {
        (0..12).flat_map(|yaw| {
            [-90.0_f32, -45.0, 0.0, 45.0, 90.0].map(move |pitch| SceneCamera {
                position: Vec3::new(11.3, 17.9, 14.2),
                rotation: Quat::from_rotation_y((yaw as f32 * 30.0).to_radians())
                    * Quat::from_rotation_x(pitch.to_radians()),
                fov_y: 70.0_f32.to_radians(),
            })
        })
    }

    fn settings(culling: FrustumCulling, wireframe: Wireframe) -> RenderSettings {
        RenderSettings {
            chunk_borders: false,
            wireframe,
            frustum_culling: culling,
            ..RenderSettings::default()
        }
    }

    /// What a frame reports about its chunks.
    #[derive(Debug, PartialEq, Eq)]
    struct Gauges {
        drawn: u64,
        culled: u64,
        triangles: u64,
    }

    fn draw(
        target: &mut Offscreen,
        camera: SceneCamera,
        chunks: &[SceneChunk<'_>],
    ) -> (Vec<u8>, Gauges, u64) {
        let (rgba, metrics) = render_frame(
            target,
            &Scene {
                clear: clear_color(),
                light: crate::SceneLight::default(),
                sky: None,
                camera,
                cubes: &[],
                chunks,
                boxes: &[],
                crosshair: None,
            },
        );
        let gauges = Gauges {
            drawn: gauge(&metrics, RENDER_CHUNKS),
            culled: gauge(&metrics, RENDER_CHUNKS_CULLED),
            triangles: gauge(&metrics, RENDER_TRIANGLES),
        };
        (rgba, gauges, gauge(&metrics, RENDER_CHUNK_UPLOADS))
    }

    /// Draws `chunks`, each with eight blocks (and a twenty-eighth, empty one,
    /// if the caller adds it), from the whole turn with culling on and off,
    /// and checks that the pictures are the same and the gauges add up.
    fn assert_a_full_turn_is_the_same(chunks: &[SceneChunk<'_>], wireframe: Wireframe) {
        let mut on = offscreen(SIDE, SIDE);
        on.apply_settings(&settings(FrustumCulling::On, wireframe));
        let mut off = offscreen(SIDE, SIDE);
        off.apply_settings(&settings(FrustumCulling::Off, wireframe));
        let mut pictured = 0;
        for camera in turn() {
            let (culled_picture, culled, _) = draw(&mut on, camera, chunks);
            let (whole_picture, whole, _) = draw(&mut off, camera, chunks);
            assert!(culled_picture == whole_picture, "{camera:?}");
            assert_eq!(
                whole,
                Gauges {
                    drawn: 27,
                    culled: 0,
                    triangles: 27 * 8 * 12,
                }
            );
            assert!(culled.culled > 0, "{camera:?}: nothing culled");
            assert!(culled.drawn > 0, "{camera:?}: nothing drawn");
            assert_eq!(culled.drawn + culled.culled, 27, "{camera:?}");
            assert_eq!(culled.triangles, culled.drawn * 8 * 12, "{camera:?}");
            pictured += usize::from(culled_picture.chunks_exact(4).any(|p| p != CLEAR_BYTES));
        }
        // The pictures being compared are not empty ones.
        assert!(pictured > 50, "{pictured} pictures show blocks");
    }

    fn mesh_grid(mesh: &ChunkMesh) -> Vec<SceneChunk<'_>> {
        grid()
            .into_iter()
            .map(|origin| SceneChunk {
                origin,
                size: EDGE as u32,
                version: 1,
                geometry: ChunkGeometry::Mesh(mesh),
            })
            .collect()
    }

    #[test]
    fn a_full_turn_around_a_grid_of_meshes_is_the_same_with_culling_on_and_off() {
        let mesh = block_mesh(&corners(), [0.8, 0.4, 0.2]);
        let empty = ChunkMesh::new();
        let mut chunks = mesh_grid(&mesh);
        // An empty chunk is in neither gauge.
        chunks.push(SceneChunk {
            origin: [2 * EDGE, 0, 0],
            size: EDGE as u32,
            version: 1,
            geometry: ChunkGeometry::Mesh(&empty),
        });
        assert_a_full_turn_is_the_same(&chunks, Wireframe::Off);
    }

    #[test]
    fn a_full_turn_around_a_grid_of_meshes_is_the_same_with_the_x_ray() {
        let mesh = block_mesh(&corners(), [0.8, 0.4, 0.2]);
        assert_a_full_turn_is_the_same(&mesh_grid(&mesh), Wireframe::XRay);
    }

    #[test]
    fn a_full_turn_around_a_grid_of_cubes_is_the_same_with_culling_on_and_off() {
        let cubes: Vec<Vec<CubeInstance>> = grid()
            .into_iter()
            .map(|origin| {
                corners()
                    .map(|cell| CubeInstance {
                        center: [0, 1, 2].map(|a| (origin[a] + cell[a]) as f32 + 0.5),
                        size: 1.0,
                        color: [0.2, 0.4, 0.8],
                        textures: [NO_TEXTURE; 6],
                    })
                    .to_vec()
            })
            .collect();
        let mut chunks: Vec<SceneChunk<'_>> = grid()
            .into_iter()
            .zip(&cubes)
            .map(|(origin, cubes)| SceneChunk {
                origin,
                size: EDGE as u32,
                version: 1,
                geometry: ChunkGeometry::Cubes(cubes),
            })
            .collect();
        chunks.push(SceneChunk {
            origin: [2 * EDGE, 0, 0],
            size: EDGE as u32,
            version: 1,
            geometry: ChunkGeometry::Cubes(&[]),
        });
        assert_a_full_turn_is_the_same(&chunks, Wireframe::Off);
    }

    #[test]
    fn a_frozen_view_does_not_draw_a_chunk_turned_to_and_off_does() {
        let mesh = block_mesh(&[[0, 0, 0]], [0.8, 0.4, 0.2]);
        let chunk = |z| SceneChunk {
            origin: [-1, -1, z],
            size: 2,
            version: 1,
            geometry: ChunkGeometry::Mesh(&mesh),
        };
        // One ahead of the origin camera, one behind it.
        let chunks = [chunk(-8), chunk(6)];
        let mut target = offscreen(SIDE, SIDE);
        let (_, gauges, _) = draw(&mut target, origin_camera(), &chunks);
        assert_eq!((gauges.drawn, gauges.culled), (1, 1));

        target.apply_settings(&settings(FrustumCulling::Frozen, Wireframe::Off));
        let (rgba, gauges, _) = draw(&mut target, turned_back(), &chunks);
        // The chunk drawn is still the one ahead, now behind the camera.
        assert_eq!((gauges.drawn, gauges.culled), (1, 1));
        assert!(rgba.chunks_exact(4).all(|p| p == CLEAR_BYTES));

        target.apply_settings(&settings(FrustumCulling::Off, Wireframe::Off));
        let (rgba, gauges, _) = draw(&mut target, turned_back(), &chunks);
        assert_eq!((gauges.drawn, gauges.culled), (2, 0));
        assert!(rgba.chunks_exact(4).any(|p| p != CLEAR_BYTES));
    }

    #[test]
    fn a_chunk_that_changes_out_of_view_is_uploaded_then_and_not_when_seen() {
        let one = block_mesh(&[[0, 0, 0]], [0.8, 0.4, 0.2]);
        let two = block_mesh(&[[0, 0, 0], [2, 0, 0]], [0.8, 0.4, 0.2]);
        let at = |version, mesh| SceneChunk {
            origin: [-1, -1, -8],
            size: EDGE as u32,
            version,
            geometry: ChunkGeometry::Mesh(mesh),
        };
        // Turned half a turn: the chunk, which reaches to z = 24, is wholly
        // behind a camera at z = 30.
        let away = SceneCamera {
            position: Vec3::new(0.0, 0.0, 30.0),
            rotation: Quat::from_rotation_y(std::f32::consts::PI),
            ..origin_camera()
        };
        let mut target = offscreen(SIDE, SIDE);

        let (_, gauges, uploads) = draw(&mut target, away, &[at(1, &one)]);
        assert_eq!((gauges.drawn, gauges.culled, uploads), (0, 1, 1));
        let (_, gauges, uploads) = draw(&mut target, away, &[at(2, &two)]);
        assert_eq!((gauges.drawn, gauges.culled, uploads), (0, 1, 1));

        let (rgba, gauges, uploads) = draw(&mut target, origin_camera(), &[at(2, &two)]);
        assert_eq!((gauges.drawn, gauges.culled, uploads), (1, 0, 0));
        assert_eq!(gauges.triangles, 24);
        assert!(rgba.chunks_exact(4).any(|p| p != CLEAR_BYTES));
    }
}
