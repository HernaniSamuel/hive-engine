//! Both meshers run from bytes, as a Web Worker runs them (ADR 0043), as a
//! WebAssembly module for the gate `mesh-wasm`: `scripts/wasm-mesh-cases.mjs`
//! loads it in Node with every import throwing, so that code a meshing job
//! runs cannot come to call the browser unnoticed.
//!
//! Each case meshes a chunk in place, and again from the bytes of its
//! [`ChunkSnapshot`], sending the mesh back as bytes too.
//!
//! A `cdylib` with plain `extern "C"` exports, as `hive-worldgen`'s
//! `wasm_fingerprint`: no binding tool is needed.

use std::sync::Arc;

use hive_mesh::{
    BinaryGreedyMesher, BlockTable, ChunkMesh, ChunkSnapshot, CullingMesher, Face, Mesher,
};
use hive_world::{
    BlockId, BlockProperties, BlockTextures, CHUNK_SIZE, ChunkBlocks, ChunkPos, LocalPos,
    RegistryBuilder, World,
};

/// The meshers a streamed world uses.
const MESHERS: [&dyn Mesher; 2] = [&CullingMesher, &BinaryGreedyMesher];

/// What a chunk of a case holds.
#[derive(Clone, Copy)]
enum Fill {
    /// No chunk.
    Missing,
    /// Stored as one opaque block.
    Uniform,
    /// Air, two opaque blocks and one that is not, by a fixed formula.
    Mixed,
}

/// The chunk in the middle and its six neighbours, in [`Face::ALL`] order.
const CASES: [(Fill, [Fill; 6]); 5] = {
    use Fill::{Missing, Mixed, Uniform};
    [
        (Mixed, [Mixed; 6]),
        (Mixed, [Missing; 6]),
        (Uniform, [Missing; 6]),
        (Uniform, [Uniform; 6]),
        (Uniform, [Mixed, Missing, Uniform, Mixed, Missing, Uniform]),
    ]
};

/// The snapshot of the middle chunk of the case.
fn snapshot((centre, neighbours): (Fill, [Fill; 6])) -> ChunkSnapshot {
    let mut builder = RegistryBuilder::new();
    let texture = builder.register_texture("test:t").expect("a new name");
    let ids = [
        ("test:plain", true, None),
        ("test:textured", true, Some(BlockTextures::all(texture))),
        ("test:glass", false, None),
    ]
    .map(|(name, opaque, textures)| {
        let properties = BlockProperties {
            color: [0.2, 0.5, 0.8],
            opaque,
            textures,
        };
        builder.register(name, properties).expect("a new name")
    });
    let mut world = World::new(builder.build());

    let origin = ChunkPos::new(0, 0, 0).expect("in range");
    let around = Face::ALL.map(Face::normal);
    let fills = std::iter::once(([0; 3], centre)).chain(around.into_iter().zip(neighbours));
    for ([x, y, z], fill) in fills {
        let pos = ChunkPos::new(x.into(), y.into(), z.into()).expect("in range");
        let mut blocks = ChunkBlocks::new();
        match fill {
            Fill::Missing => continue,
            Fill::Uniform => blocks.fill(ids[0]),
            Fill::Mixed => mix(&mut blocks, ids),
        }
        world
            .replace_chunk(pos, &blocks)
            .expect("the registry's blocks");
    }
    let table = Arc::new(BlockTable::new(world.registry()));
    ChunkSnapshot::new(&world, table, origin).expect("the middle chunk is made")
}

/// Writes blocks that differ from one place to the next.
fn mix(blocks: &mut ChunkBlocks, [plain, textured, glass]: [BlockId; 3]) {
    let choice = [BlockId::AIR, plain, textured, glass, plain];
    let side = CHUNK_SIZE as u8;
    for y in 0..side {
        for z in 0..side {
            for x in 0..side {
                // Any formula whose values make rows and patches to merge.
                let n = usize::from(x / 3) + usize::from(y / 2) * 3 + usize::from(z) * 7;
                let local = LocalPos::new(x, y, z).expect("inside the chunk");
                blocks.set(local, choice[n % choice.len()]);
            }
        }
    }
}

/// The meshes of case `index`: in place, and by way of bytes.
fn meshes(index: u32) -> (ChunkMesh, ChunkMesh) {
    let index = index as usize;
    let mesher = MESHERS[index % MESHERS.len()];
    let snapshot = snapshot(CASES[index / MESHERS.len()]);
    let mut in_place = ChunkMesh::new();
    mesher.mesh(&snapshot.view(), &mut in_place);

    let mut bytes = Vec::new();
    snapshot.encode(&mut bytes);
    let decoded = ChunkSnapshot::decode(&mut bytes.as_slice());
    let mut mesh = ChunkMesh::new();
    mesher.mesh(&decoded.view(), &mut mesh);
    bytes.clear();
    mesh.encode(&mut bytes);
    (in_place, ChunkMesh::decode(&mut bytes.as_slice()))
}

/// The number of cases, one per chunk and mesher; [`case_quads`] and
/// [`case_matches`] take an index below it.
// SAFETY: no other symbol of the module has this name.
#[unsafe(no_mangle)]
pub extern "C" fn case_count() -> u32 {
    (CASES.len() * MESHERS.len()) as u32
}

/// The quads of the case's mesh in place, so that the script can tell that
/// there was something to compare.
///
/// # Panics
///
/// Panics, which traps in WebAssembly, if `index` is not below
/// [`case_count`].
// SAFETY: no other symbol of the module has this name.
#[unsafe(no_mangle)]
pub extern "C" fn case_quads(index: u32) -> u32 {
    meshes(index).0.quad_count() as u32
}

/// 1 if the mesh made by way of bytes is the one made in place, 0 if not.
///
/// # Panics
///
/// Panics, which traps in WebAssembly, if `index` is not below
/// [`case_count`].
// SAFETY: no other symbol of the module has this name.
#[unsafe(no_mangle)]
pub extern "C" fn case_matches(index: u32) -> u32 {
    let (in_place, sent) = meshes(index);
    u32::from(in_place == sent)
}
