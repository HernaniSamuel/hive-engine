//! The seams between merged faces, counted on the GPU (ADR 0040): holes of sky
//! where the culling mesh draws ground, in the greedy mesh of the same hills.
//!
//! Merged rectangles meet in T-junctions, through which single pixels show
//! what is behind; the shaders widen every face to close them. The faces of the
//! culling mesh share their corners, so it has no such holes and is the
//! reference. The same views with the widening set to 0 must show holes, or
//! these tests could not fail.

use std::sync::LazyLock;

use glam::{Quat, Vec3};
use hive_diagnostics::Metrics;
use hive_mesh::{BinaryGreedyMesher, BlockTable, ChunkMesh, ChunkView, CullingMesher, Mesher};
use hive_world::{BlockProperties, CHUNK_SIZE, ChunkPos, RegistryBuilder, World, WorldPos};

use crate::shaders::MESH_SOURCE;
use crate::test_support::{offscreen, origin_camera, read};
use crate::{ChunkGeometry, Offscreen, Scene, SceneCamera, SceneChunk};

/// The size of the views, the one ADR 0040 measured its holes at.
const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

/// The hills' edge, in chunks: 192 blocks, wide enough that most of a view is
/// ground and small enough to build and mesh in a debug test.
const CHUNKS: i64 = 6;

/// How far from the origin the far views are, along x and along z, in blocks:
/// 312 chunks, about the 10 km that ADR 0040 holds to.
const FAR: i64 = 9984;

/// The clear color, linear: magenta, which no face of the green hills is.
const SKY: [f32; 3] = [1.0, 0.0, 1.0];
/// [`SKY`] as the target stores it.
const SKY_BYTES: [u8; 4] = [255, 0, 255, 255];

/// The most holes the 20 views may have with the widening, and the fewest they
/// must have without it. Measured on these hills (RTX 3060 and WARP): 2 at the
/// origin and none [`FAR`] out with the widening, 55 to 75 without it. So the
/// upper limit has no spare room: one more hole at the origin, from another
/// adapter or driver (lavapipe was not measured), fails the test.
const MAX_HOLES: usize = 2;
const MIN_HOLES_UNWIDENED: usize = 20;

/// A mesh and the chunk it is of, in chunks from the hills' corner.
struct Chunk {
    at: [i64; 3],
    mesh: ChunkMesh,
}

/// The hills meshed by the culling mesher and by the greedy one.
struct Hills {
    culling: Vec<Chunk>,
    greedy: Vec<Chunk>,
}

/// Built once: the tests read the same meshes.
static HILLS: LazyLock<Hills> = LazyLock::new(build_hills);

/// A value in 0..1 for the lattice point `(x, z)`: an integer hash (the
/// multipliers are large odd numbers, so neighbours differ), the same on every
/// machine.
fn lattice(x: i64, z: i64) -> f32 {
    let mut h = (x as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add((z as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F));
    h = (h ^ (h >> 31)).wrapping_mul(0xD6E8_FEB8_6659_FD93);
    (h >> 40) as f32 / (1_u64 << 24) as f32
}

/// Value noise in 0..1 with a lattice every `wave` blocks.
fn noise(x: f32, z: f32, wave: f32) -> f32 {
    let (x, z) = (x / wave, z / wave);
    let (x0, z0) = (x.floor(), z.floor());
    let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
    let (tx, tz) = (smooth(x - x0), smooth(z - z0));
    let at = |dx: i64, dz: i64| lattice(x0 as i64 + dx, z0 as i64 + dz);
    let near = at(0, 0) + (at(1, 0) - at(0, 0)) * tx;
    let far = at(0, 1) + (at(1, 1) - at(0, 1)) * tx;
    near + (far - near) * tz
}

/// The height of the column at `(x, z)`, 4 to 36 blocks: waves of 40 blocks
/// with smaller ones of 9 on them, so that there are both wide flats to merge
/// and many steps to meet them.
fn height(x: i64, z: i64) -> i64 {
    let (x, z) = (x as f32, z as f32);
    let relief = 0.75 * noise(x, z, 40.0) + 0.25 * noise(x, z, 9.0);
    4 + (relief * 32.0) as i64
}

fn build_hills() -> Hills {
    let mut builder = RegistryBuilder::new();
    let ground = builder
        .register(
            "test:ground",
            BlockProperties {
                color: [0.2, 0.6, 0.2],
                opaque: true,
                textures: None,
            },
        )
        .expect("a fresh registry takes a valid name");
    let mut world = World::new(builder.build());
    let side = CHUNKS * i64::from(CHUNK_SIZE);
    let mut edits = Vec::new();
    for x in 0..side {
        for z in 0..side {
            edits.extend((0..height(x, z)).map(|y| (WorldPos::new(x, y, z), ground)));
        }
    }
    world
        .set_blocks(&edits)
        .expect("the hills are inside the world");

    let table = BlockTable::new(world.registry());
    let meshes = |mesher: &dyn Mesher| {
        let mut chunks = Vec::new();
        // Two chunks up hold the highest column.
        for x in 0..CHUNKS {
            for y in 0..2 {
                for z in 0..CHUNKS {
                    let pos = ChunkPos::new(x, y, z).expect("near the origin");
                    let Some(view) = ChunkView::new(&world, &table, pos) else {
                        continue;
                    };
                    let mut mesh = ChunkMesh::new();
                    mesher.mesh(&view, &mut mesh);
                    chunks.push(Chunk {
                        at: [x, y, z],
                        mesh,
                    });
                }
            }
        }
        chunks
    };
    Hills {
        culling: meshes(&CullingMesher),
        greedy: meshes(&BinaryGreedyMesher),
    }
}

/// The 20 fixed views, over the middle of the hills and above their tops: a
/// full turn in steps of 18 degrees, from places on a circle, looking down by
/// between 14 and 43 degrees.
fn views() -> impl Iterator<Item = SceneCamera> {
    (0..20_u8).map(|i| {
        let turn = f32::from(i) * std::f32::consts::TAU / 20.0;
        // The golden angle, so that the places do not line up with the turn.
        let place = f32::from(i) * 2.4;
        let middle = (CHUNKS * i64::from(CHUNK_SIZE) / 2) as f32;
        SceneCamera {
            position: Vec3::new(
                middle + 40.0 * place.cos() + 0.37,
                42.0 + 7.0 * f32::from(i % 4) + 0.21,
                middle + 40.0 * place.sin() + 0.73,
            ),
            rotation: Quat::from_rotation_y(turn)
                * Quat::from_rotation_x(-0.25 - 0.125 * f32::from(i % 5)),
            ..origin_camera()
        }
    })
}

/// The pictures of the views of `chunks`, with the hills and the cameras
/// `offset` blocks along x and along z. `version` tells the two sets of meshes
/// apart for the renderer's buffers.
fn pictures(target: &mut Offscreen, chunks: &[Chunk], version: u64, offset: i64) -> Vec<Vec<u8>> {
    let size = i64::from(CHUNK_SIZE);
    let scene_chunks: Vec<_> = chunks
        .iter()
        .map(|chunk| {
            let [x, y, z] = chunk.at.map(|c| c * size);
            SceneChunk {
                origin: [x + offset, y, z + offset],
                size: CHUNK_SIZE as u32,
                version,
                geometry: ChunkGeometry::Mesh(&chunk.mesh),
            }
        })
        .collect();
    let offset = offset as f32;
    views()
        .map(|mut camera| {
            camera.position += Vec3::new(offset, 0.0, offset);
            let scene = Scene {
                clear: SKY,
                light: crate::SceneLight::default(),
                sky: None,
                camera,
                cubes: &[],
                chunks: &scene_chunks,
                boxes: &[],
                crosshair: None,
            };
            target
                .render(&scene, None, &mut Metrics::new())
                .expect("render");
            read(target)
        })
        .collect()
}

/// How many pixels of the 20 views are sky in the greedy mesh and ground in the
/// culling one, both drawn by `target`'s shader. Checks that the views do show
/// ground, and some sky beside it.
fn holes(target: &mut Offscreen, offset: i64) -> usize {
    let culling = pictures(target, &HILLS.culling, 1, offset);
    let greedy = pictures(target, &HILLS.greedy, 2, offset);
    let is_sky = |pixel: &[u8]| pixel == SKY_BYTES;

    let ground = culling
        .iter()
        .flat_map(|picture| picture.chunks_exact(4))
        .filter(|pixel| !is_sky(pixel))
        .count();
    let pixels = (WIDTH * HEIGHT) as usize * culling.len();
    assert!(
        ground > pixels / 2 && ground < pixels,
        "{ground} of {pixels} pixels are ground"
    );

    culling
        .iter()
        .zip(&greedy)
        .flat_map(|(culling, greedy)| culling.chunks_exact(4).zip(greedy.chunks_exact(4)))
        .filter(|(culling, greedy)| !is_sky(culling) && is_sky(greedy))
        .count()
}

/// A target whose mesh shader widens nothing.
fn unwidened() -> Offscreen {
    let widen = "const WIDEN: f32 = 1.0 / 32.0;";
    assert!(MESH_SOURCE.contains(widen), "the constant has moved");
    let source = MESH_SOURCE.replace(widen, "const WIDEN: f32 = 0.0;");
    let mut target = offscreen(WIDTH, HEIGHT);
    pollster::block_on(target.reload_shader("mesh", &source)).expect("the edited shader is valid");
    target
}

#[test]
fn the_greedy_mesh_has_fewer_triangles_than_the_reference() {
    // Without merged rectangles there are no T-junctions to test.
    let triangles =
        |chunks: &[Chunk]| -> usize { chunks.iter().map(|c| c.mesh.triangle_count()).sum() };
    let (culling, greedy) = (triangles(&HILLS.culling), triangles(&HILLS.greedy));
    assert!(greedy * 2 < culling, "{greedy} of {culling}");
}

#[test]
fn widened_faces_leave_next_to_no_holes_between_merged_ones() {
    let found = holes(&mut offscreen(WIDTH, HEIGHT), 0);
    assert!(found <= MAX_HOLES, "{found} holes");
}

#[test]
fn widened_faces_still_leave_next_to_no_holes_far_from_the_origin() {
    let found = holes(&mut offscreen(WIDTH, HEIGHT), FAR);
    assert!(
        found <= MAX_HOLES,
        "{found} holes {FAR} blocks from the origin"
    );
}

#[test]
fn without_the_widening_the_merged_faces_show_holes() {
    let found = holes(&mut unwidened(), 0);
    assert!(found >= MIN_HOLES_UNWIDENED, "only {found} holes");
}
