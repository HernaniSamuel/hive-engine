//! The suite every mesher passes (ADR 0014, ADR 0015): add a mesher to
//! `meshers()` and it runs all of it. Tests of one mesher's own rules (what a
//! neighbour hides) come after the shared ones.

// The floats compared here are exact by construction: whole numbers (positions
// of corners) and colors decoded from the same steps.
#![allow(clippy::float_cmp)]
// Clippy exempts `unwrap` only inside `#[test]` functions, not in the helpers
// that build a world for them.
#![allow(clippy::unwrap_used)]

use std::collections::HashSet;
use std::sync::Arc;

use hive_mesh::{
    BinaryGreedyMesher, BlockTable, ChunkMesh, ChunkSnapshot, ChunkView, CullingMesher, Face,
    FaceLook, MeshQuad, Mesher, NO_TEXTURE, NaiveMesher,
};
use hive_world::{
    BlockId, BlockProperties, BlockTextures, ChunkBlocks, ChunkPos, RegistryBuilder, World,
    WorldPos,
};

const STONE_COLOR: [f32; 3] = [0.25, 0.5, 0.75];

/// An untextured block's `color` as a mesh holds it (ADR 0042).
fn drawn(color: [f32; 3]) -> [f32; 3] {
    FaceLook::new(color, NO_TEXTURE).color()
}

/// The corners of `quad`, as floats for the vector arithmetic.
fn positions(quad: MeshQuad) -> [[f32; 3]; 4] {
    quad.corners().map(|corner| corner.map(f32::from))
}

/// Every mesher under test.
fn meshers() -> Vec<Box<dyn Mesher>> {
    vec![
        Box::new(NaiveMesher),
        Box::new(CullingMesher),
        Box::new(BinaryGreedyMesher),
    ]
}

/// A world of three blocks: opaque stone and rock, and non-opaque glass.
struct Fixture {
    world: World,
    table: BlockTable,
    stone: BlockId,
    glass: BlockId,
    rock: BlockId,
}

fn fixture() -> Fixture {
    let mut builder = RegistryBuilder::new();
    let stone = builder
        .register(
            "game:stone",
            BlockProperties {
                color: STONE_COLOR,
                opaque: true,
                textures: None,
            },
        )
        .unwrap();
    let glass = builder
        .register(
            "game:glass",
            BlockProperties {
                color: [0.1, 0.2, 0.3],
                opaque: false,
                textures: None,
            },
        )
        .unwrap();
    let rock = builder
        .register(
            "game:rock",
            BlockProperties {
                color: [0.4, 0.5, 0.6],
                opaque: true,
                textures: None,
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
        rock,
    }
}

fn chunk_pos(x: i64, y: i64, z: i64) -> ChunkPos {
    ChunkPos::new(x, y, z).unwrap()
}

/// Meshes the chunk at `pos` with `mesher`, and checks on the way that the
/// greedy mesh of this chunk is its culling mesh, so that every chunk of the
/// suite is one of that check's.
fn mesh_of(mesher: &dyn Mesher, f: &Fixture, pos: ChunkPos) -> ChunkMesh {
    let view = ChunkView::new(&f.world, &f.table, pos).expect("the chunk exists");
    assert_greedy_is_culling(&view);
    assert_survives_bytes(&f.world, &f.table, pos);
    let mut mesh = ChunkMesh::new();
    mesher.mesh(&view, &mut mesh);
    mesh
}

/// Checks that the chunk at `pos`, sent as bytes to whoever meshes it and the
/// mesh sent back, gives the mesh that meshing it in place gives (ADR 0043).
/// Both meshers of a streamed world, so that every chunk of the suite is one of
/// this check's.
fn assert_survives_bytes(world: &World, table: &BlockTable, pos: ChunkPos) {
    let snapshot = ChunkSnapshot::new(world, Arc::new(table.clone()), pos).unwrap();
    let mut bytes = Vec::new();
    snapshot.encode(&mut bytes);
    let mut rest = bytes.as_slice();
    let decoded = ChunkSnapshot::decode(&mut rest);
    assert!(rest.is_empty(), "bytes left over");
    assert_eq!(
        decoded.view().is_buried(),
        snapshot.view().is_buried(),
        "{pos:?}"
    );
    for mesher in [&CullingMesher as &dyn Mesher, &BinaryGreedyMesher] {
        let [mut in_place, mut sent] = [ChunkMesh::new(), ChunkMesh::new()];
        mesher.mesh(&snapshot.view(), &mut in_place);
        mesher.mesh(&decoded.view(), &mut sent);
        let mut bytes = Vec::new();
        sent.encode(&mut bytes);
        let back = ChunkMesh::decode(&mut bytes.as_slice());
        // Not `assert_eq!`: it would print thousands of quads.
        assert!(back == in_place, "{} at {pos:?}", mesher.name());
    }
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
fn one_block(f: &mut Fixture, pos: ChunkPos, local: [i64; 3]) {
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
        assert!(mesh.quads.is_empty(), "{}", mesher.name());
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
        assert_eq!(mesh.quads.len(), 6, "{name}");
        assert_eq!(mesh.triangle_count(), 12, "{name}");
        assert_eq!(mesh.quad_count(), 6, "{name}");

        let mut faces = Vec::new();
        for quad in &mesh.quads {
            let face = quad.face();
            faces.push(face);
            assert_eq!(quad.cell(), [5, 6, 7], "{name}");
            assert_eq!(quad.size(), [1; 3], "{name}");
            assert_eq!(quad.look().color(), drawn(STONE_COLOR), "{name}");
            for position in positions(*quad) {
                for (axis, base) in [5.0, 6.0, 7.0].into_iter().enumerate() {
                    assert!(
                        (base..=base + 1.0).contains(&position[axis]),
                        "{name}: {position:?} is outside the cell"
                    );
                }
            }
            // The quad lies on its face's plane of the cell.
            let [nx, ny, nz] = face.normal();
            let n = [nx as f32, ny as f32, nz as f32];
            for position in positions(*quad) {
                let from_centre = sub(position, [5.5, 6.5, 7.5]);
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
        // The two triangles the renderer draws of each quad.
        for quad in &mesh.quads {
            let [p0, p1, p2, p3] = positions(*quad);
            let [nx, ny, nz] = quad.face().normal();
            let normal = [nx as f32, ny as f32, nz as f32];
            for [a, b, c] in [[p0, p1, p2], [p0, p2, p3]] {
                let facing = dot(cross(sub(b, a), sub(c, a)), normal);
                assert!(
                    facing > 0.0,
                    "{name}: a triangle of {:?} is flipped",
                    quad.face()
                );
            }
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
fn quads_have_their_corners_in_order() {
    for mesher in meshers() {
        let name = mesher.name();
        let mut f = fixture();
        one_block(&mut f, chunk_pos(0, 0, 0), [4, 9, 2]);
        let mesh = mesher_mesh(&*mesher, &f);
        for quad in &mesh.quads {
            let face = quad.face();
            for (corner, position) in positions(*quad).into_iter().enumerate() {
                let expected = expected_corner(face, corner);
                let local = sub(position, [4.0, 9.0, 2.0]);
                assert_eq!(local, expected, "{name}: {face:?} corner {corner}");
            }
        }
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
        for position in mesh.quads.iter().copied().flat_map(positions) {
            assert!(
                position.iter().all(|c| (31.0..=32.0).contains(c)),
                "{name}: {position:?} is outside the last cell"
            );
        }
        let highest = mesh
            .quads
            .iter()
            .copied()
            .flat_map(positions)
            .flatten()
            .fold(0.0_f32, f32::max);
        assert_eq!(highest, 32.0, "{name}");

        // A whole chunk: every corner of every quad is in 0..=32.
        let mut f = fixture();
        fill(&mut f.world, chunk_pos(0, 0, 0), f.stone);
        let mesh = mesher_mesh(&*mesher, &f);
        assert!(
            mesh.quads
                .iter()
                .copied()
                .flat_map(positions)
                .all(|position| position.iter().all(|c| (0.0..=32.0).contains(c))),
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
        let color = mesh.quads[0].look().color();
        assert_eq!(color, drawn([0.1, 0.2, 0.3]), "{name}");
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
        one_block(
            &mut f,
            chunk_pos(2 + i64::from(dx), -1 + i64::from(dy), 5 + i64::from(dz)),
            [0, 0, 0],
        );
    }
    let view = ChunkView::new(&f.world, &f.table, centre).unwrap();
    for face in Face::ALL {
        let [dx, dy, dz] = face.normal();
        let expected = f
            .world
            .chunk(chunk_pos(
                2 + i64::from(dx),
                -1 + i64::from(dy),
                5 + i64::from(dz),
            ))
            .unwrap();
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
fn a_snapshot_meshes_as_its_view_does() {
    for mesher in meshers() {
        let name = mesher.name();
        let mut f = fixture();
        // Blocks against each face of the centre, one of them hidden by a
        // block in the neighbour, and one chunk at the edge of the world.
        let centre = chunk_pos(0, 0, 0);
        fill(&mut f.world, centre, f.stone);
        for face in Face::ALL {
            let [dx, dy, dz] = face.normal();
            one_block(
                &mut f,
                chunk_pos(dx.into(), dy.into(), dz.into()),
                [0, 0, 0],
            );
        }
        let edge = chunk_pos(ChunkPos::MAX, ChunkPos::MIN, 0);
        one_block(&mut f, edge, [31, 0, 0]);

        let table = Arc::new(f.table.clone());
        for pos in [centre, chunk_pos(1, 0, 0), edge] {
            let snapshot = ChunkSnapshot::new(&f.world, Arc::clone(&table), pos).unwrap();
            let mut mesh = ChunkMesh::new();
            mesher.mesh(&snapshot.view(), &mut mesh);
            assert_eq!(mesh, mesh_of(&*mesher, &f, pos), "{name}: {pos:?}");
        }
    }
}

#[test]
fn a_snapshot_does_not_see_later_writes_and_can_cross_threads() {
    fn sendable<T: Send + Sync + 'static>() {}
    sendable::<ChunkSnapshot>();

    let mut f = fixture();
    let centre = chunk_pos(0, 0, 0);
    let table = Arc::new(f.table.clone());
    assert!(ChunkSnapshot::new(&f.world, Arc::clone(&table), centre).is_none());

    // A block against the +x face, and the neighbour chunk across it.
    one_block(&mut f, centre, [31, 0, 0]);
    one_block(&mut f, chunk_pos(1, 0, 0), [5, 5, 5]);
    let snapshot = ChunkSnapshot::new(&f.world, table, centre).unwrap();
    let mut before = ChunkMesh::new();
    CullingMesher.mesh(&snapshot.view(), &mut before);

    // Both the chunk and the neighbour change; the neighbour's new block would
    // hide a face.
    one_block(&mut f, centre, [1, 1, 1]);
    one_block(&mut f, chunk_pos(1, 0, 0), [0, 0, 0]);
    let mut after = ChunkMesh::new();
    CullingMesher.mesh(&snapshot.view(), &mut after);
    assert_eq!(after, before);
    assert_ne!(mesh_of(&CullingMesher, &f, centre), before);
}

#[test]
fn the_block_table_has_each_blocks_opacity_and_color() {
    let f = fixture();
    let t = &f.table;
    assert_eq!(t.len(), 4);
    assert!(!t.is_empty());
    assert!(!t.is_opaque(BlockId::AIR));
    assert!(t.is_opaque(f.stone));
    assert!(!t.is_opaque(f.glass));
    assert_eq!(t.color(f.stone), drawn(STONE_COLOR));
    assert_eq!(t.color(f.glass), drawn([0.1, 0.2, 0.3]));
    for face in Face::ALL {
        assert_eq!(t.texture(f.stone, face), NO_TEXTURE);
        assert_eq!(
            t.look(f.stone, face),
            FaceLook::new(STONE_COLOR, NO_TEXTURE)
        );
    }
}

#[test]
fn an_id_the_table_lacks_is_not_opaque_and_magenta() {
    // An id of a bigger registry names nothing in a table of a smaller one.
    let mut big = RegistryBuilder::new();
    let props = BlockProperties {
        color: [0.0; 3],
        opaque: true,
        textures: None,
    };
    big.register("game:a", props).unwrap();
    let extra = big.register("game:b", props).unwrap();
    let small = RegistryBuilder::new().build();
    let table = BlockTable::new(&small);
    assert_eq!(table.len(), 1);
    assert!(!table.is_opaque(extra));
    assert_eq!(table.color(extra), [1.0, 0.0, 1.0]);
    for face in Face::ALL {
        assert_eq!(table.texture(extra, face), NO_TEXTURE);
    }
}

/// The chunk at the origin, filled with a 3D checkerboard of stone: no two
/// blocks share a face.
fn checkerboard(f: &mut Fixture) {
    let mut edits = Vec::new();
    for y in 0..32 {
        for z in 0..32 {
            for x in 0..32 {
                if (x + y + z) % 2 == 0 {
                    edits.push((WorldPos::new(x, y, z), f.stone));
                }
            }
        }
    }
    f.world.set_blocks(&edits).unwrap();
}

#[test]
fn a_checkerboard_has_nothing_to_cull_or_merge_so_every_mesher_gives_196_608_triangles() {
    for mesher in meshers() {
        let mut f = fixture();
        checkerboard(&mut f);
        let mesh = mesher_mesh(&*mesher, &f);
        assert_eq!(mesh.triangle_count(), 196_608, "{}", mesher.name());
    }
}

#[test]
fn a_full_chunk_with_no_neighbours_keeps_its_six_borders() {
    let mut f = fixture();
    fill(&mut f.world, chunk_pos(0, 0, 0), f.stone);
    let mesh = mesher_mesh(&CullingMesher, &f);
    // 6 borders of 32 x 32 faces, 2 triangles each.
    assert_eq!(mesh.triangle_count(), 12_288);
    assert_eq!(mesh.quad_count(), 6 * 32 * 32);
}

#[test]
fn an_opaque_neighbour_hides_the_border_faces_it_touches() {
    let mut f = fixture();
    fill(&mut f.world, chunk_pos(0, 0, 0), f.stone);
    fill(&mut f.world, chunk_pos(1, 0, 0), f.stone);
    // The +X border (1024 quads) is hidden; the other five stay.
    assert_eq!(mesher_mesh(&CullingMesher, &f).triangle_count(), 10_240);
    // Each of the six neighbours hides its own border.
    for face in Face::ALL {
        let [dx, dy, dz] = face.normal();
        fill(
            &mut f.world,
            chunk_pos(dx.into(), dy.into(), dz.into()),
            f.stone,
        );
    }
    assert_eq!(mesher_mesh(&CullingMesher, &f).triangle_count(), 0);
}

#[test]
fn a_non_opaque_neighbour_hides_nothing() {
    let mut f = fixture();
    fill(&mut f.world, chunk_pos(0, 0, 0), f.stone);
    fill(&mut f.world, chunk_pos(1, 0, 0), f.glass);
    assert_eq!(mesher_mesh(&CullingMesher, &f).triangle_count(), 12_288);
}

#[test]
fn only_the_blocks_that_touch_a_neighbour_are_hidden_by_it() {
    // Two blocks at the +X border. The +X neighbour has a stone block right
    // across from the first (y = 4) and one at y = 5, which is across from
    // nothing; so the first loses its +X face and the second (y = 6) keeps it.
    let mut f = fixture();
    one_block(&mut f, chunk_pos(0, 0, 0), [31, 4, 4]);
    one_block(&mut f, chunk_pos(0, 0, 0), [31, 6, 4]);
    one_block(&mut f, chunk_pos(1, 0, 0), [0, 4, 4]);
    one_block(&mut f, chunk_pos(1, 0, 0), [0, 5, 4]);
    let mesh = mesher_mesh(&CullingMesher, &f);
    assert_eq!(mesh.quad_count(), 5 + 6);
    let mut plus_x: Vec<_> = mesh
        .quads
        .iter()
        .filter(|quad| quad.face() == Face::PosX)
        .map(|quad| quad.cell()[1])
        .collect();
    plus_x.sort_unstable();
    assert_eq!(plus_x, [6]);
}

#[test]
fn two_touching_blocks_give_ten_faces() {
    let mut f = fixture();
    one_block(&mut f, chunk_pos(0, 0, 0), [3, 3, 3]);
    one_block(&mut f, chunk_pos(0, 0, 0), [4, 3, 3]);
    let mesh = mesher_mesh(&CullingMesher, &f);
    assert_eq!(mesh.quad_count(), 10);
    assert_eq!(mesh.triangle_count(), 20);
    assert_eq!(mesher_mesh(&NaiveMesher, &f).quad_count(), 12);
}

#[test]
fn a_non_opaque_block_does_not_hide_the_face_of_its_neighbour() {
    let mut f = fixture();
    one_block(&mut f, chunk_pos(0, 0, 0), [3, 3, 3]);
    f.world.set_block(WorldPos::new(4, 3, 3), f.glass).unwrap();
    // The stone keeps all six faces, since glass hides nothing; the glass
    // loses its -X face, since the stone across it is opaque.
    let mesh = mesher_mesh(&CullingMesher, &f);
    assert_eq!(mesh.quad_count(), 6 + 5);
}

#[test]
fn an_id_the_table_lacks_does_not_hide_a_face() {
    let mut f = fixture();
    one_block(&mut f, chunk_pos(0, 0, 0), [3, 3, 3]);
    one_block(&mut f, chunk_pos(0, 0, 0), [4, 3, 3]);
    one_block(&mut f, chunk_pos(1, 0, 0), [0, 3, 3]);
    one_block(&mut f, chunk_pos(0, 0, 0), [31, 3, 3]);
    // A table of an empty registry knows no id, so none is opaque: not the
    // blocks of this chunk and not the one across its +X border.
    let empty = BlockTable::new(&RegistryBuilder::new().build());
    let view = ChunkView::new(&f.world, &empty, chunk_pos(0, 0, 0)).unwrap();
    let mut mesh = ChunkMesh::new();
    assert_greedy_is_culling(&view);
    assert_survives_bytes(&f.world, &empty, chunk_pos(0, 0, 0));
    CullingMesher.mesh(&view, &mut mesh);
    assert_eq!(mesh.quad_count(), 3 * 6);
    // And it is magenta, like the table says.
    assert!(
        mesh.quads
            .iter()
            .all(|quad| quad.look().color() == [1.0, 0.0, 1.0]
                && quad.look().texture() == NO_TEXTURE)
    );
}

#[test]
fn each_face_carries_its_own_texture_and_an_untextured_block_none() {
    let mut builder = RegistryBuilder::new();
    let layers = ["px", "nx", "py", "ny", "pz", "nz"]
        .map(|face| builder.register_texture(&format!("game:{face}")).unwrap());
    let [pos_x, neg_x, pos_y, neg_y, pos_z, neg_z] = layers;
    let textured = builder
        .register(
            "game:textured",
            BlockProperties {
                color: STONE_COLOR,
                opaque: true,
                textures: Some(BlockTextures {
                    pos_x,
                    neg_x,
                    pos_y,
                    neg_y,
                    pos_z,
                    neg_z,
                }),
            },
        )
        .unwrap();
    let plain = builder
        .register(
            "game:plain",
            BlockProperties {
                color: STONE_COLOR,
                opaque: true,
                textures: None,
            },
        )
        .unwrap();
    let mut world = World::new(builder.build());
    // Apart, so that culling drops none of their faces.
    world
        .set_blocks(&[
            (WorldPos::new(1, 1, 1), textured),
            (WorldPos::new(5, 1, 1), plain),
        ])
        .unwrap();
    let table = BlockTable::new(world.registry());
    let view = ChunkView::new(&world, &table, chunk_pos(0, 0, 0)).unwrap();
    for mesher in meshers() {
        let mut mesh = ChunkMesh::new();
        mesher.mesh(&view, &mut mesh);
        assert_eq!(mesh.quad_count(), 12, "{}", mesher.name());
        for quad in &mesh.quads {
            // The textured block is at x = 1, the plain one at 5.
            let is_textured = quad.cell()[0] < 4;
            let face = quad.face();
            let expected = if is_textured {
                u32::try_from(layers[face.index() as usize].index()).unwrap()
            } else {
                NO_TEXTURE
            };
            let texture = quad.look().texture();
            assert_eq!(texture, expected, "{} {face:?}", mesher.name());
        }
    }
    assert_greedy_is_culling(&view);
    assert_survives_bytes(&world, &table, chunk_pos(0, 0, 0));
    // A table that does not know the ids gives no texture through a mesher.
    let empty = BlockTable::new(&RegistryBuilder::new().build());
    let view = ChunkView::new(&world, &empty, chunk_pos(0, 0, 0)).unwrap();
    assert_greedy_is_culling(&view);
    assert_survives_bytes(&world, &empty, chunk_pos(0, 0, 0));
    for mesher in meshers() {
        let mut mesh = ChunkMesh::new();
        mesher.mesh(&view, &mut mesh);
        assert!(!mesh.is_empty(), "{}", mesher.name());
        assert!(
            mesh.quads
                .iter()
                .all(|quad| quad.look().texture() == NO_TEXTURE)
        );
    }
}

/// A quad's identity: its face and its first corner.
fn quad_keys(mesh: &ChunkMesh) -> Vec<(u32, [u32; 3])> {
    mesh.quads
        .iter()
        .map(|quad| (quad.face().index(), positions(*quad)[0].map(f32::to_bits)))
        .collect()
}

#[test]
fn culling_drops_exactly_the_faces_an_opaque_block_hides_on_noise() {
    let mut f = fixture();
    // Three states from a fixed xorshift: air, stone, glass; in the chunk and
    // in the six neighbours the border faces read.
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state >> 33
    };
    let mut edits = Vec::new();
    let neighbours = Face::ALL.map(|face| {
        let [x, y, z] = face.normal();
        chunk_pos(x.into(), y.into(), z.into())
    });
    for pos in [chunk_pos(0, 0, 0)].into_iter().chain(neighbours) {
        let o = pos.origin();
        for y in 0..32 {
            for z in 0..32 {
                for x in 0..32 {
                    let id = match next() % 4 {
                        0 | 1 => f.stone,
                        2 => f.glass,
                        _ => BlockId::AIR,
                    };
                    edits.push((WorldPos::new(o.x + x, o.y + y, o.z + z), id));
                }
            }
        }
    }
    f.world.set_blocks(&edits).unwrap();

    let naive = mesher_mesh(&NaiveMesher, &f);
    let culled = mesher_mesh(&CullingMesher, &f);
    let naive_keys = quad_keys(&naive);
    let kept: HashSet<_> = quad_keys(&culled).into_iter().collect();
    assert_eq!(kept.len(), culled.quad_count(), "no quad twice");
    assert!(culled.quad_count() < naive.quad_count());
    let all: HashSet<_> = naive_keys.iter().copied().collect();
    assert!(kept.is_subset(&all), "culling invented a face");

    // How many faces each neighbour's blocks hid, in `Face::ALL` order.
    let mut dropped_at_border = [0; 6];
    for (face, corner) in naive_keys.iter().filter(|k| !kept.contains(k)) {
        let face = Face::ALL[*face as usize];
        let normal = face.normal();
        // The cell is the first corner, less the step the positive faces add.
        let cell: Vec<i64> = (0..3)
            .map(|a| f32::from_bits(corner[a]) as i64 - i64::from(normal[a].max(0)))
            .collect();
        let across = WorldPos::new(
            cell[0] + i64::from(normal[0]),
            cell[1] + i64::from(normal[1]),
            cell[2] + i64::from(normal[2]),
        );
        assert!(
            f.table.is_opaque(f.world.block(across)),
            "{face:?} of {cell:?} was dropped with no opaque block across it"
        );
        if across.chunk() != chunk_pos(0, 0, 0) {
            dropped_at_border[face.index() as usize] += 1;
        }
    }
    assert!(
        dropped_at_border.iter().all(|&count| count > 0),
        "a neighbour hid nothing: {dropped_at_border:?}"
    );
    // And the other way round: every kept face has no opaque block across it.
    for (face, corner) in &kept {
        let face = Face::ALL[*face as usize];
        let normal = face.normal();
        let cell: Vec<i64> = (0..3)
            .map(|a| f32::from_bits(corner[a]) as i64 - i64::from(normal[a].max(0)))
            .collect();
        let across = WorldPos::new(
            cell[0] + i64::from(normal[0]),
            cell[1] + i64::from(normal[1]),
            cell[2] + i64::from(normal[2]),
        );
        assert!(
            !f.table.is_opaque(f.world.block(across)),
            "{face:?} of {cell:?} is drawn although an opaque block hides it"
        );
    }
}

/// What a chunk of the tests of single-block chunks holds. Not a uniform chunk
/// of air: a world keeps none.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Missing,
    /// Stone, stored as one block.
    Stone,
    /// Rock, stored as one block.
    Rock,
    /// Glass, stored as one block: uniform and not opaque.
    Glass,
    /// Stone, stored as an array.
    FlatStone,
    /// Stone with one glass block in every border layer.
    Mixed,
    /// Air, stored as an array.
    Air,
}

const KINDS: [Kind; 7] = [
    Kind::Missing,
    Kind::Stone,
    Kind::Rock,
    Kind::Glass,
    Kind::FlatStone,
    Kind::Mixed,
    Kind::Air,
];

/// Makes the chunk at `pos` of `kind`. The world must hold no chunk there.
fn put(f: &mut Fixture, pos: ChunkPos, kind: Kind) {
    let uniform = match kind {
        Kind::Missing => None,
        Kind::Stone => Some(f.stone),
        Kind::Rock => Some(f.rock),
        Kind::Glass => Some(f.glass),
        Kind::FlatStone => {
            fill(&mut f.world, pos, f.stone);
            None
        }
        Kind::Mixed => {
            fill(&mut f.world, pos, f.stone);
            let o = pos.origin();
            // Two corners touch all six layers; the other blocks are at a
            // place of their own in each, so the facing layer differs by face.
            for [x, y, z] in [[0, 0, 0], [31, 31, 31], [0, 5, 9], [9, 0, 5], [5, 9, 31]] {
                let at = WorldPos::new(o.x + x, o.y + y, o.z + z);
                f.world.set_block(at, f.glass).unwrap();
            }
            None
        }
        Kind::Air => {
            one_block(f, pos, [0, 0, 0]);
            f.world.set_block(pos.origin(), BlockId::AIR).unwrap();
            None
        }
    };
    if let Some(id) = uniform {
        let mut blocks = ChunkBlocks::new();
        blocks.fill(id);
        f.world.replace_chunk(pos, &blocks).unwrap();
        assert_eq!(f.world.chunk(pos).unwrap().uniform(), Some(id));
    } else if kind != Kind::Missing {
        assert_eq!(f.world.chunk(pos).unwrap().uniform(), None);
    }
}

/// The position across `face` from the origin.
fn beside(face: Face) -> ChunkPos {
    let [x, y, z] = face.normal();
    chunk_pos(x.into(), y.into(), z.into())
}

/// A world with a chunk of `centre` at the origin and the `neighbours`, in the
/// order of [`Face::ALL`], around it.
fn surrounded(centre: Kind, neighbours: [Kind; 6]) -> Fixture {
    let mut f = fixture();
    put(&mut f, chunk_pos(0, 0, 0), centre);
    for (face, kind) in Face::ALL.into_iter().zip(neighbours) {
        put(&mut f, beside(face), kind);
    }
    f
}

#[test]
fn a_chunk_of_one_block_meshes_as_the_same_blocks_in_an_array() {
    // Every kind on all six sides, then every kind on every side among others.
    let same = KINDS.map(|kind| [kind; 6]);
    let rotated =
        std::array::from_fn::<_, 7, _>(|turn| std::array::from_fn(|i| KINDS[(turn + i) % 7]));
    for neighbours in same.into_iter().chain(rotated) {
        for centre in [Kind::Stone, Kind::Glass] {
            let compact = surrounded(centre, neighbours);
            let mut array = surrounded(centre, neighbours);
            // Another block and back leaves the same blocks in an array.
            let id = if centre == Kind::Stone {
                array.stone
            } else {
                array.glass
            };
            let at = WorldPos::new(1, 1, 1);
            array.world.set_block(at, BlockId::AIR).unwrap();
            array.world.set_block(at, id).unwrap();
            let origin = chunk_pos(0, 0, 0);
            assert_eq!(array.world.chunk(origin).unwrap().uniform(), None);

            for mesher in meshers() {
                let found = mesh_of(&*mesher, &compact, origin);
                let wanted = mesh_of(&*mesher, &array, origin);
                // Not `assert_eq!`: the meshes have hundreds of thousands of
                // quads to print.
                assert!(
                    found == wanted,
                    "{}: {centre:?} beside {neighbours:?}: {} quads, not {}",
                    mesher.name(),
                    found.quad_count(),
                    wanted.quad_count()
                );
            }
        }
    }
}

#[test]
fn an_opaque_chunk_of_one_block_shows_only_the_sides_no_neighbour_covers() {
    let origin = chunk_pos(0, 0, 0);
    let alone = surrounded(Kind::Stone, [Kind::Missing; 6]);
    let mesh = mesh_of(&CullingMesher, &alone, origin);
    assert_eq!(mesh.quad_count(), 6 * 1024);

    let mut neighbours = [Kind::Stone; 6];
    neighbours[Face::PosY.index() as usize] = Kind::Air;
    let ground = surrounded(Kind::Stone, neighbours);
    let mesh = mesh_of(&CullingMesher, &ground, origin);
    assert_eq!(mesh.quad_count(), 1024);
    assert!(mesh.quads.iter().all(|quad| quad.face() == Face::PosY));
}

/// Whether the chunk at the origin is buried, by view and by snapshot.
fn buried(f: &Fixture) -> bool {
    let origin = chunk_pos(0, 0, 0);
    let view = ChunkView::new(&f.world, &f.table, origin).unwrap();
    let snapshot = ChunkSnapshot::new(&f.world, Arc::new(f.table.clone()), origin).unwrap();
    assert_eq!(snapshot.view().is_buried(), view.is_buried());
    view.is_buried()
}

#[test]
fn a_chunk_is_buried_between_six_opaque_chunks_of_one_block() {
    // The seven need not be of the same block.
    for neighbours in [[Kind::Stone; 6], [Kind::Rock; 6]] {
        let f = surrounded(Kind::Stone, neighbours);
        assert!(buried(&f));
        assert!(mesh_of(&CullingMesher, &f, chunk_pos(0, 0, 0)).is_empty());
        // The naive mesher hides nothing.
        let naive = mesh_of(&NaiveMesher, &f, chunk_pos(0, 0, 0));
        assert_eq!(naive.quad_count(), 32_768 * 6);
    }
}

#[test]
fn one_neighbour_missing_mixed_air_or_not_opaque_leaves_a_chunk_not_buried() {
    // `FlatStone` is opaque all through, but `is_buried` reads no block.
    let others = [
        Kind::Missing,
        Kind::Mixed,
        Kind::Air,
        Kind::Glass,
        Kind::FlatStone,
    ];
    for other in others {
        for face in Face::ALL {
            let mut neighbours = [Kind::Stone; 6];
            neighbours[face.index() as usize] = other;
            let f = surrounded(Kind::Stone, neighbours);
            assert!(!buried(&f), "{other:?} across {face:?}");
        }
        if other != Kind::Missing {
            let f = surrounded(other, [Kind::Stone; 6]);
            assert!(!buried(&f), "{other:?} in the middle");
        }
    }
}

#[test]
fn a_chunk_at_the_edge_of_the_world_is_not_buried() {
    let mut f = fixture();
    let edge = chunk_pos(ChunkPos::MAX, 0, 0);
    put(&mut f, edge, Kind::Stone);
    for face in Face::ALL {
        let [x, y, z] = face.normal();
        if face != Face::PosX {
            let pos = chunk_pos(ChunkPos::MAX + i64::from(x), y.into(), z.into());
            put(&mut f, pos, Kind::Stone);
        }
    }
    let view = ChunkView::new(&f.world, &f.table, edge).unwrap();
    assert!(!view.is_buried());
    assert_eq!(mesh_of(&CullingMesher, &f, edge).quad_count(), 1024);
}

/// One block's face of a mesh: the face, the block, the color's bits and the
/// texture.
type UnitFace = (u32, [i64; 3], [u32; 3], u32);

/// `mesh` cut into the faces of single blocks, sorted. Checks on the way that
/// every quad is a rectangle with its corners in the order of a unit one.
fn unit_faces(mesh: &ChunkMesh) -> Vec<UnitFace> {
    let mut faces = Vec::new();
    for quad in &mesh.quads {
        let face = quad.face();
        let corners = positions(*quad);
        let low: [f32; 3] =
            std::array::from_fn(|a| corners.iter().map(|c| c[a]).fold(32.0, f32::min));
        let high: [f32; 3] =
            std::array::from_fn(|a| corners.iter().map(|c| c[a]).fold(0.0, f32::max));
        for (corner, position) in corners.into_iter().enumerate() {
            let unit = expected_corner(face, corner);
            let expected: [f32; 3] = std::array::from_fn(|a| {
                if a == face.axis() || unit[a] == 0.0 {
                    low[a]
                } else {
                    high[a]
                }
            });
            assert_eq!(position, expected, "{face:?} corner {corner}");
        }
        // The blocks under the rectangle: behind its plane along its own axis.
        let range = |a: usize| {
            if a == face.axis() {
                let cell = low[a] as i64 - i64::from(face.is_positive());
                cell..cell + 1
            } else {
                assert!(low[a] < high[a], "a flat quad");
                low[a] as i64..high[a] as i64
            }
        };
        for x in range(0) {
            for y in range(1) {
                for z in range(2) {
                    faces.push((
                        face.index(),
                        [x, y, z],
                        quad.look().color().map(f32::to_bits),
                        quad.look().texture(),
                    ));
                }
            }
        }
    }
    faces.sort_unstable();
    faces
}

/// Cut into unit faces, the greedy mesh of `view` is its culling mesh, each
/// face once.
fn assert_greedy_is_culling(view: &ChunkView<'_>) {
    let [mut culled, mut merged] = [ChunkMesh::new(), ChunkMesh::new()];
    CullingMesher.mesh(view, &mut culled);
    BinaryGreedyMesher.mesh(view, &mut merged);
    let expected = unit_faces(&culled);
    let found = unit_faces(&merged);
    assert!(
        found
            .windows(2)
            .all(|w| (w[0].0, w[0].1) != (w[1].0, w[1].1)),
        "greedy drew a face twice"
    );
    assert_eq!(found.len(), expected.len());
    // Not `assert_eq!`: it would print thousands of faces.
    for (found, expected) in found.iter().zip(&expected) {
        assert_eq!(found, expected);
    }
}

/// Fills the chunk at the origin and its six neighbours with blocks picked by
/// `pick` from the fixture's three and air.
fn fill_around(f: &mut Fixture, mut pick: impl FnMut([i64; 3]) -> BlockId) {
    let neighbours = Face::ALL.map(Face::normal);
    let mut edits = Vec::new();
    for [cx, cy, cz] in std::iter::once([0; 3]).chain(neighbours) {
        let o = chunk_pos(cx.into(), cy.into(), cz.into()).origin();
        for y in 0..32 {
            for z in 0..32 {
                for x in 0..32 {
                    let at = [o.x + x, o.y + y, o.z + z];
                    edits.push((WorldPos::new(at[0], at[1], at[2]), pick(at)));
                }
            }
        }
    }
    f.world.set_blocks(&edits).unwrap();
}

#[test]
fn greedy_is_culling_cut_into_unit_faces_on_noise_and_on_patches() {
    let mut state: u64 = 0x2545_F491_4F6C_DD1D;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state >> 33
    };
    // Noise block by block, which merges little, and in patches of 5 x 3 x 7
    // blocks, whose rectangles cross each other and the chunk's borders.
    for patch in [[1, 1, 1], [5, 3, 7]] {
        let mut f = fixture();
        let ids = [f.stone, f.rock, f.glass, BlockId::AIR];
        let mut picked = std::collections::HashMap::new();
        fill_around(&mut f, |at| {
            let key: [i64; 3] = std::array::from_fn(|a| at[a].div_euclid(patch[a]));
            *picked
                .entry(key)
                .or_insert_with(|| ids[(next() % 4) as usize])
        });
        let mesh = mesh_of(&BinaryGreedyMesher, &f, chunk_pos(0, 0, 0));
        let culled = mesh_of(&CullingMesher, &f, chunk_pos(0, 0, 0));
        assert!(mesh.quad_count() < culled.quad_count(), "{patch:?}");
    }
}

#[test]
fn greedy_is_culling_cut_into_unit_faces_on_chunks_of_one_block() {
    let f = fixture();
    let origin = chunk_pos(0, 0, 0);
    // Stored as one block (a chunk written whole from compact blocks), with no
    // neighbour, with one, and buried.
    for id in [f.stone, f.glass] {
        let mut f = fixture();
        let mut blocks = ChunkBlocks::new();
        blocks.fill(id);
        f.world.replace_chunk(origin, &blocks).unwrap();
        assert_eq!(f.world.chunk(origin).unwrap().uniform(), Some(id));
        mesh_of(&BinaryGreedyMesher, &f, origin);
        one_block(&mut f, chunk_pos(1, 0, 0), [0, 7, 9]);
        mesh_of(&BinaryGreedyMesher, &f, origin);
        for face in Face::ALL {
            let [x, y, z] = face.normal();
            let pos = chunk_pos(x.into(), y.into(), z.into());
            f.world.replace_chunk(pos, &blocks).unwrap();
        }
        mesh_of(&BinaryGreedyMesher, &f, origin);
    }
    // The checkerboard: nothing merges.
    let mut f = f;
    checkerboard(&mut f);
    let mesh = mesh_of(&BinaryGreedyMesher, &f, origin);
    assert_eq!(mesh.quad_count(), 16_384 * 6);
}

#[test]
fn greedy_gives_six_rectangles_for_a_full_chunk() {
    let mut f = fixture();
    fill(&mut f.world, chunk_pos(0, 0, 0), f.stone);
    let mesh = mesh_of(&BinaryGreedyMesher, &f, chunk_pos(0, 0, 0));
    assert_eq!(mesh.quad_count(), 6);
    for position in mesh.quads.iter().copied().flat_map(positions) {
        assert!(position.iter().all(|&c| c == 0.0 || c == 32.0));
    }
}

/// A floor of one block's height, of `near` up to x = 10 and of `far` from
/// there on, in a world of its own.
fn floor_mesh(f: &mut Fixture, near: BlockId, far: BlockId) -> ChunkMesh {
    let mut edits = Vec::new();
    for x in 0..32 {
        for z in 0..32 {
            edits.push((WorldPos::new(x, 0, z), if x < 10 { near } else { far }));
        }
    }
    f.world.set_blocks(&edits).unwrap();
    mesh_of(&BinaryGreedyMesher, f, chunk_pos(0, 0, 0))
}

/// How many quads of each face, in `Face::ALL` order.
fn quads_by_face(mesh: &ChunkMesh) -> [usize; 6] {
    let mut counts = [0; 6];
    for quad in &mesh.quads {
        counts[quad.face().index() as usize] += 1;
    }
    counts
}

#[test]
fn greedy_splits_a_floor_of_two_looks_between_them() {
    let mut f = fixture();
    let (stone, rock) = (f.stone, f.rock);
    let mesh = floor_mesh(&mut f, stone, rock);
    // The sides along x show both looks, the two ends one each.
    assert_eq!(quads_by_face(&mesh), [1, 1, 2, 2, 2, 2]);
    let tops = top_spans(&mesh);
    assert!(tops.contains(&(0.0, 10.0)), "{tops:?}");
    assert!(tops.contains(&(10.0, 32.0)), "{tops:?}");
}

#[test]
fn greedy_merges_two_blocks_only_on_the_faces_where_they_look_the_same() {
    let mut builder = RegistryBuilder::new();
    let [side, top] = ["game:side", "game:top"].map(|name| builder.register_texture(name).unwrap());
    let topped = BlockTextures {
        pos_y: top,
        ..BlockTextures::all(side)
    };
    // `twin` differs from `plain` in id and name alone, `capped` on top too.
    let [plain, twin, capped] = [
        ("game:plain", BlockTextures::all(side)),
        ("game:twin", BlockTextures::all(side)),
        ("game:capped", topped),
    ]
    .map(|(name, textures)| {
        let properties = BlockProperties {
            color: STONE_COLOR,
            opaque: true,
            textures: Some(textures),
        };
        builder.register(name, properties).unwrap()
    });
    let registry = builder.build();
    for (other, quads) in [(twin, [1; 6]), (capped, [1, 1, 2, 1, 1, 1])] {
        let mut f = fixture();
        f.world = World::new(registry.clone());
        f.table = BlockTable::new(&registry);
        let mesh = floor_mesh(&mut f, plain, other);
        assert_eq!(quads_by_face(&mesh), quads);
    }
}

/// The span along x of every top face of `mesh`, sorted.
fn top_spans(mesh: &ChunkMesh) -> Vec<(f32, f32)> {
    let mut tops: Vec<_> = mesh
        .quads
        .iter()
        .filter(|quad| quad.face() == Face::PosY)
        .map(|quad| {
            let x = positions(*quad).map(|position| position[0]);
            let low = x.into_iter().fold(32.0, f32::min);
            (low, x.into_iter().fold(0.0, f32::max))
        })
        .collect();
    tops.sort_by(|a, b| a.0.total_cmp(&b.0));
    tops
}

#[test]
fn greedy_merges_colors_that_round_alike() {
    let mut builder = RegistryBuilder::new();
    // `near` is under half a step from `plain` and `far` over one.
    let [plain, near, far] = [
        ("game:plain", [0.5, 0.5, 0.5]),
        ("game:near", [0.501, 0.5, 0.5]),
        ("game:far", [0.51, 0.5, 0.5]),
    ]
    .map(|(name, color)| {
        let properties = BlockProperties {
            color,
            opaque: true,
            textures: None,
        };
        builder.register(name, properties).unwrap()
    });
    let mut world = World::new(builder.build());
    world
        .set_blocks(&[
            (WorldPos::new(1, 1, 1), plain),
            (WorldPos::new(2, 1, 1), near),
            (WorldPos::new(3, 1, 1), far),
        ])
        .unwrap();
    let table = BlockTable::new(world.registry());
    let view = ChunkView::new(&world, &table, chunk_pos(0, 0, 0)).unwrap();
    assert_greedy_is_culling(&view);
    assert_survives_bytes(&world, &table, chunk_pos(0, 0, 0));
    let mut mesh = ChunkMesh::new();
    BinaryGreedyMesher.mesh(&view, &mut mesh);
    assert_eq!(top_spans(&mesh), [(1.0, 3.0), (3.0, 4.0)]);
}

#[test]
fn greedy_merges_an_unknown_id_with_plain_magenta_and_nothing_else() {
    // Registers the blocks the table and the world share: one that is almost
    // magenta, one magenta with a texture and one plain magenta.
    let shared = |builder: &mut RegistryBuilder| {
        let texture = builder.register_texture("game:t").unwrap();
        [
            ("game:near", [1.0, 0.0, 0.9], None),
            (
                "game:textured",
                [1.0, 0.0, 1.0],
                Some(BlockTextures::all(texture)),
            ),
            ("game:magenta", [1.0, 0.0, 1.0], None),
        ]
        .map(|(name, color, textures)| {
            let properties = BlockProperties {
                color,
                opaque: true,
                textures,
            };
            builder.register(name, properties).unwrap()
        })
    };
    let mut small = RegistryBuilder::new();
    shared(&mut small);
    let table = BlockTable::new(&small.build());
    // The two blocks after the shared ones are unknown to the table.
    let mut big = RegistryBuilder::new();
    let [near, textured, magenta] = shared(&mut big);
    let [first, second] = ["game:first", "game:second"].map(|name| {
        let properties = BlockProperties {
            color: [0.0; 3],
            opaque: true,
            textures: None,
        };
        big.register(name, properties).unwrap()
    });
    let mut world = World::new(big.build());
    let row = [near, textured, first, magenta, second];
    let edits: Vec<_> = (1..)
        .zip(row)
        .map(|(x, id)| (WorldPos::new(x, 1, 1), id))
        .collect();
    world.set_blocks(&edits).unwrap();
    let view = ChunkView::new(&world, &table, chunk_pos(0, 0, 0)).unwrap();
    assert_greedy_is_culling(&view);
    assert_survives_bytes(&world, &table, chunk_pos(0, 0, 0));
    let mut mesh = ChunkMesh::new();
    BinaryGreedyMesher.mesh(&view, &mut mesh);
    // Along x: the two other known blocks apart, then the two unknown ones and
    // plain magenta as one rectangle.
    assert_eq!(top_spans(&mesh), [(1.0, 2.0), (2.0, 3.0), (3.0, 6.0)]);
}

#[test]
fn greedy_keeps_the_faces_inside_a_non_opaque_block() {
    let mut f = fixture();
    fill(&mut f.world, chunk_pos(0, 0, 0), f.glass);
    let mesh = mesh_of(&BinaryGreedyMesher, &f, chunk_pos(0, 0, 0));
    // Every layer of every face shows, each as one rectangle.
    assert_eq!(quads_by_face(&mesh), [32; 6]);
}

#[test]
fn push_quad_is_push_rect_of_one_block() {
    let look = FaceLook::new(STONE_COLOR, 9);
    for face in Face::ALL {
        let [mut quad, mut rect] = [ChunkMesh::new(), ChunkMesh::new()];
        for cell in [[0, 0, 0], [3, 5, 7], [31, 31, 31]] {
            quad.push_quad(cell, face, look);
            rect.push_rect(cell, [1; 3], face, look);
        }
        assert_eq!(quad, rect, "{face:?}");
    }
}

#[test]
fn a_rectangle_has_its_corners_in_the_order_of_each_face() {
    let look = FaceLook::new(STONE_COLOR, 9);
    for face in Face::ALL {
        let cell = [3, 5, 7];
        let mut size = [2, 4, 6];
        size[face.axis()] = 1;
        let mut mesh = ChunkMesh::new();
        mesh.push_rect(cell, size, face, look);
        assert_eq!(mesh.quad_count(), 1, "{face:?}");
        let quad = mesh.quads[0];
        assert_eq!(
            (quad.cell(), quad.size(), quad.face(), quad.look()),
            (cell, size, face, look)
        );
        for (corner, position) in positions(quad).into_iter().enumerate() {
            let unit = expected_corner(face, corner);
            let expected: [f32; 3] =
                std::array::from_fn(|a| f32::from(cell[a]) + unit[a] * f32::from(size[a]));
            assert_eq!(position, expected, "{face:?} corner {corner}");
        }
    }
}
