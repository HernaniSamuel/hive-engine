//! The suite every mesher passes (ADR 0014, ADR 0015): add a mesher to
//! `meshers()` and it runs all of it. Tests of one mesher's own rules (what a
//! neighbour hides) come after the shared ones.

// The floats compared here are exact by construction: whole numbers (positions
// of corners) and constants copied through a mesher unchanged (colors).
#![allow(clippy::float_cmp)]
// Clippy exempts `unwrap` only inside `#[test]` functions, not in the helpers
// that build a world for them.
#![allow(clippy::unwrap_used)]

use hive_mesh::{BlockTable, ChunkMesh, ChunkView, Face, Mesher, NaiveMesher};
use hive_world::{BlockId, BlockProperties, ChunkPos, RegistryBuilder, World, WorldPos};

const STONE_COLOR: [f32; 3] = [0.25, 0.5, 0.75];

/// Every mesher under test.
fn meshers() -> Vec<Box<dyn Mesher>> {
    vec![Box::new(NaiveMesher)]
}

/// A world of two blocks: opaque stone and non-opaque glass.
struct Fixture {
    world: World,
    table: BlockTable,
    stone: BlockId,
    glass: BlockId,
}

fn fixture() -> Fixture {
    let mut builder = RegistryBuilder::new();
    let stone = builder
        .register(
            "game:stone",
            BlockProperties {
                color: STONE_COLOR,
                opaque: true,
            },
        )
        .unwrap();
    let glass = builder
        .register(
            "game:glass",
            BlockProperties {
                color: [0.1, 0.2, 0.3],
                opaque: false,
            },
        )
        .unwrap();
    let world = World::new(builder.build());
    let table = BlockTable::new(world.registry());
    Fixture {
        world,
        table,
        stone,
        glass,
    }
}

fn chunk_pos(x: i32, y: i32, z: i32) -> ChunkPos {
    ChunkPos::new(x, y, z).unwrap()
}

/// Meshes the chunk at `pos` with `mesher`.
fn mesh_of(mesher: &dyn Mesher, f: &Fixture, pos: ChunkPos) -> ChunkMesh {
    let view = ChunkView::new(&f.world, &f.table, pos).expect("the chunk exists");
    let mut mesh = ChunkMesh::new();
    mesher.mesh(&view, &mut mesh);
    mesh
}

/// Fills the whole chunk at `pos` with `id`.
fn fill(world: &mut World, pos: ChunkPos, id: BlockId) {
    let origin = pos.origin();
    let mut edits = Vec::new();
    for y in 0..32 {
        for z in 0..32 {
            for x in 0..32 {
                edits.push((WorldPos::new(origin.x + x, origin.y + y, origin.z + z), id));
            }
        }
    }
    world.set_blocks(&edits).unwrap();
}

/// A chunk with one stone block at `local`, in the chunk at `pos`.
fn one_block(f: &mut Fixture, pos: ChunkPos, local: [i32; 3]) {
    let o = pos.origin();
    f.world
        .set_block(
            WorldPos::new(o.x + local[0], o.y + local[1], o.z + local[2]),
            f.stone,
        )
        .unwrap();
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[test]
fn an_empty_chunk_gives_an_empty_mesh() {
    for mesher in meshers() {
        let mut f = fixture();
        // A chunk exists after its first non-air write; writing air back
        // leaves it, all air.
        let at = WorldPos::new(3, 3, 3);
        f.world.set_block(at, f.stone).unwrap();
        f.world.set_block(at, BlockId::AIR).unwrap();
        let mesh = mesh_of(&*mesher, &f, chunk_pos(0, 0, 0));
        assert!(mesh.is_empty(), "{}", mesher.name());
        assert!(mesh.vertices.is_empty(), "{}", mesher.name());
        assert_eq!(mesh.triangle_count(), 0);
    }
}

#[test]
fn one_block_gives_six_quads_inside_its_cell() {
    for mesher in meshers() {
        let name = mesher.name();
        let mut f = fixture();
        one_block(&mut f, chunk_pos(0, 0, 0), [5, 6, 7]);
        let mesh = mesh_of(&*mesher, &f, chunk_pos(0, 0, 0));
        assert_eq!(mesh.vertices.len(), 24, "{name}");
        assert_eq!(mesh.indices.len(), 36, "{name}");
        assert_eq!(mesh.triangle_count(), 12, "{name}");
        assert_eq!(mesh.quad_count(), 6, "{name}");

        let mut faces = Vec::new();
        for quad in mesh.vertices.chunks(4) {
            let face = Face::ALL[quad[0].face as usize];
            faces.push(face);
            for v in quad {
                assert_eq!(v.face, face.index(), "{name}");
                assert_eq!(
                    v.color,
                    [STONE_COLOR[0], STONE_COLOR[1], STONE_COLOR[2], 1.0],
                    "{name}"
                );
                for (axis, base) in [5.0, 6.0, 7.0].into_iter().enumerate() {
                    assert!(
                        (base..=base + 1.0).contains(&v.position[axis]),
                        "{name}: {:?} is outside the cell",
                        v.position
                    );
                }
            }
            // The quad lies on its face's plane of the cell.
            let [nx, ny, nz] = face.normal();
            let n = [nx as f32, ny as f32, nz as f32];
            for v in quad {
                let from_centre = sub(v.position, [5.5, 6.5, 7.5]);
                assert_eq!(dot(from_centre, n), 0.5, "{name}: {face:?}");
            }
        }
        faces.sort_by_key(|f| f.index());
        assert_eq!(faces, Face::ALL, "{name}: each face exactly once");
    }
}

#[test]
fn every_triangle_is_counter_clockwise_seen_from_outside() {
    for mesher in meshers() {
        let name = mesher.name();
        let mut f = fixture();
        one_block(&mut f, chunk_pos(0, 0, 0), [1, 1, 1]);
        let mesh = mesher_mesh(&*mesher, &f);
        for triangle in mesh.indices.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|i| mesh.vertices[triangle[i] as usize]);
            let [nx, ny, nz] = Face::ALL[a.face as usize].normal();
            let normal = [nx as f32, ny as f32, nz as f32];
            let facing = dot(
                cross(sub(b.position, a.position), sub(c.position, a.position)),
                normal,
            );
            assert!(
                facing > 0.0,
                "{name}: a triangle of face {} is flipped",
                a.face
            );
        }
    }
}

fn mesher_mesh(mesher: &dyn Mesher, f: &Fixture) -> ChunkMesh {
    mesh_of(mesher, f, chunk_pos(0, 0, 0))
}

/// The corners of each face as `cube.wgsl` derives them, written again here
/// from its rule and not from the crate's table: for the positive face of
/// axis `i`, `across` and `up` are axes `i + 1` and `i + 2` (mod 3), the
/// negative face swaps them, and the corners are (−,−) (+,−) (+,+) (−,+).
fn expected_corner(face: Face, corner: usize) -> [f32; 3] {
    let along = face.index() as usize / 2;
    let positive = face.index() & 1 == 0;
    let (across, up) = if positive {
        ((along + 1) % 3, (along + 2) % 3)
    } else {
        ((along + 2) % 3, (along + 1) % 3)
    };
    let (sa, su) = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)][corner];
    let mut p = [0.0; 3];
    p[along] = if positive { 1.0 } else { 0.0 };
    p[across] = sa;
    p[up] = su;
    p
}

#[test]
fn quads_have_their_corners_in_order_and_the_indices_of_the_pattern() {
    for mesher in meshers() {
        let name = mesher.name();
        let mut f = fixture();
        one_block(&mut f, chunk_pos(0, 0, 0), [4, 9, 2]);
        let mesh = mesher_mesh(&*mesher, &f);
        for (q, quad) in mesh.vertices.chunks(4).enumerate() {
            let face = Face::ALL[quad[0].face as usize];
            for (corner, v) in quad.iter().enumerate() {
                let expected = expected_corner(face, corner);
                let local = sub(v.position, [4.0, 9.0, 2.0]);
                assert_eq!(local, expected, "{name}: {face:?} corner {corner}");
            }
            let first = 4 * q as u32;
            let pattern = [0, 1, 2, 0, 2, 3].map(|i| first + i);
            assert_eq!(mesh.indices[6 * q..6 * q + 6], pattern, "{name}: quad {q}");
        }
    }
}

#[test]
fn every_index_is_below_the_vertex_count() {
    for mesher in meshers() {
        let name = mesher.name();
        let mut f = fixture();
        fill(&mut f.world, chunk_pos(0, 0, 0), f.stone);
        let mesh = mesher_mesh(&*mesher, &f);
        assert!(!mesh.is_empty(), "{name}");
        assert_eq!(mesh.vertices.len(), 4 * mesh.quad_count(), "{name}");
        let count = mesh.vertices.len() as u32;
        assert!(mesh.indices.iter().all(|&i| i < count), "{name}");
    }
}

#[test]
fn positions_stay_within_the_chunk_even_at_its_far_border() {
    for mesher in meshers() {
        let name = mesher.name();
        // A block in the last cell on every axis: its far faces lie at 32.
        let mut f = fixture();
        one_block(&mut f, chunk_pos(0, 0, 0), [31, 31, 31]);
        let mesh = mesher_mesh(&*mesher, &f);
        assert_eq!(mesh.quad_count(), 6, "{name}");
        for v in &mesh.vertices {
            assert!(
                v.position.iter().all(|c| (31.0..=32.0).contains(c)),
                "{name}: {:?} is outside the last cell",
                v.position
            );
        }
        let highest = mesh
            .vertices
            .iter()
            .flat_map(|v| v.position)
            .fold(0.0_f32, f32::max);
        assert_eq!(highest, 32.0, "{name}");

        // A whole chunk: every corner of every quad is in 0..=32.
        let mut f = fixture();
        fill(&mut f.world, chunk_pos(0, 0, 0), f.stone);
        let mesh = mesher_mesh(&*mesher, &f);
        assert!(
            mesh.vertices
                .iter()
                .all(|v| v.position.iter().all(|c| (0.0..=32.0).contains(c))),
            "{name}: a full chunk has a position outside 0..=32"
        );
    }
}

#[test]
fn a_reused_mesh_is_cleared_first() {
    for mesher in meshers() {
        let name = mesher.name();
        let mut f = fixture();
        one_block(&mut f, chunk_pos(0, 0, 0), [1, 1, 1]);
        one_block(&mut f, chunk_pos(0, 0, 0), [10, 10, 10]);
        one_block(&mut f, chunk_pos(1, 0, 0), [2, 2, 2]);
        let mut mesh = ChunkMesh::new();
        let big = ChunkView::new(&f.world, &f.table, chunk_pos(0, 0, 0)).unwrap();
        mesher.mesh(&big, &mut mesh);
        let small = ChunkView::new(&f.world, &f.table, chunk_pos(1, 0, 0)).unwrap();
        mesher.mesh(&small, &mut mesh);
        assert_eq!(mesh, mesh_of(&*mesher, &f, chunk_pos(1, 0, 0)), "{name}");
        assert_eq!(mesh.quad_count(), 6, "{name}");
    }
}

#[test]
fn positions_are_chunk_local_wherever_the_chunk_is() {
    for mesher in meshers() {
        let name = mesher.name();
        let mut f = fixture();
        let places = [
            chunk_pos(0, 0, 0),
            chunk_pos(-3, 0, 2),
            chunk_pos(ChunkPos::MIN, ChunkPos::MAX, -1),
        ];
        for pos in places {
            one_block(&mut f, pos, [1, 2, 3]);
        }
        let reference = mesh_of(&*mesher, &f, places[0]);
        assert_eq!(reference.quad_count(), 6, "{name}");
        for pos in places {
            assert_eq!(mesh_of(&*mesher, &f, pos), reference, "{name}: {pos:?}");
        }
    }
}

#[test]
fn a_non_opaque_block_is_still_drawn() {
    for mesher in meshers() {
        let name = mesher.name();
        let mut f = fixture();
        f.world.set_block(WorldPos::new(0, 0, 0), f.glass).unwrap();
        let mesh = mesher_mesh(&*mesher, &f);
        assert_eq!(mesh.triangle_count(), 12, "{name}");
        assert_eq!(mesh.vertices[0].color, [0.1, 0.2, 0.3, 1.0], "{name}");
    }
}

#[test]
fn naive_gives_six_faces_a_block_and_ignores_neighbours() {
    let mut f = fixture();
    fill(&mut f.world, chunk_pos(0, 0, 0), f.stone);
    let alone = mesher_mesh(&NaiveMesher, &f);
    assert_eq!(alone.triangle_count(), 393_216);
    assert_eq!(alone.quad_count(), 32_768 * 6);

    fill(&mut f.world, chunk_pos(1, 0, 0), f.stone);
    fill(&mut f.world, chunk_pos(0, 1, 0), f.stone);
    assert_eq!(mesher_mesh(&NaiveMesher, &f), alone);
}

#[test]
fn a_view_is_none_for_a_missing_chunk_and_has_its_neighbours_in_face_order() {
    let mut f = fixture();
    assert!(ChunkView::new(&f.world, &f.table, chunk_pos(0, 0, 0)).is_none());

    let centre = chunk_pos(2, -1, 5);
    one_block(&mut f, centre, [0, 0, 0]);
    let view = ChunkView::new(&f.world, &f.table, centre).unwrap();
    assert!(std::ptr::eq(view.chunk(), f.world.chunk(centre).unwrap()));
    for face in Face::ALL {
        assert!(view.neighbour(face).is_none(), "{face:?} has no chunk yet");
    }

    for face in Face::ALL {
        let [dx, dy, dz] = face.normal();
        one_block(&mut f, chunk_pos(2 + dx, -1 + dy, 5 + dz), [0, 0, 0]);
    }
    let view = ChunkView::new(&f.world, &f.table, centre).unwrap();
    for face in Face::ALL {
        let [dx, dy, dz] = face.normal();
        let expected = f.world.chunk(chunk_pos(2 + dx, -1 + dy, 5 + dz)).unwrap();
        let found = view.neighbour(face).expect("the neighbour exists");
        assert!(std::ptr::eq(found, expected), "{face:?}");
    }
    assert!(std::ptr::eq(view.table(), &raw const f.table));
}

#[test]
fn a_chunk_at_the_edge_of_the_world_has_no_neighbour_beyond_it() {
    let mut f = fixture();
    let edge = chunk_pos(ChunkPos::MAX, ChunkPos::MIN, 0);
    one_block(&mut f, edge, [0, 0, 0]);
    let view = ChunkView::new(&f.world, &f.table, edge).unwrap();
    assert!(view.neighbour(Face::PosX).is_none());
    assert!(view.neighbour(Face::NegY).is_none());
    // The mesh of such a chunk is made like any other.
    assert_eq!(mesh_of(&NaiveMesher, &f, edge).quad_count(), 6);
}

#[test]
fn the_block_table_has_each_blocks_opacity_and_color() {
    let f = fixture();
    let t = &f.table;
    assert_eq!(t.len(), 3);
    assert!(!t.is_empty());
    assert!(!t.is_opaque(BlockId::AIR));
    assert!(t.is_opaque(f.stone));
    assert!(!t.is_opaque(f.glass));
    assert_eq!(
        t.color(f.stone),
        [STONE_COLOR[0], STONE_COLOR[1], STONE_COLOR[2], 1.0]
    );
    assert_eq!(t.color(f.glass), [0.1, 0.2, 0.3, 1.0]);
}

#[test]
fn an_id_the_table_lacks_is_not_opaque_and_magenta() {
    // An id of a bigger registry names nothing in a table of a smaller one.
    let mut big = RegistryBuilder::new();
    let props = BlockProperties {
        color: [0.0; 3],
        opaque: true,
    };
    big.register("game:a", props).unwrap();
    let extra = big.register("game:b", props).unwrap();
    let small = RegistryBuilder::new().build();
    let table = BlockTable::new(&small);
    assert_eq!(table.len(), 1);
    assert!(!table.is_opaque(extra));
    assert_eq!(table.color(extra), [1.0, 0.0, 1.0, 1.0]);
}
