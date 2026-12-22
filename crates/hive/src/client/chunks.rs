//! The world's chunks as the renderer's cubes: [`ChunkCubes`].
//!
//! The renderer keeps each chunk's cubes on the GPU and uploads them only when
//! the chunk's version changes (`hive_render::SceneChunk`). This cache is the
//! other half of that promise: it turns a chunk into its instances once per
//! version, not once per frame, and hands the renderer the same cubes under the
//! same version until the world changes the chunk (ADR 0013).

use std::collections::BTreeMap;

use hive_render::{ChunkGeometry, CubeInstance, SceneChunk};
use hive_world::{BlockId, Chunk, ChunkPos, World};

use crate::CHUNK_SIZE;

/// The color of a block its registry does not know. A chunk only holds ids its
/// world's registry gave, so this is not reachable; it is magenta, not a panic,
/// so that a bug shows in the picture and does not take the window down.
const UNKNOWN_BLOCK_COLOR: [f32; 4] = [1.0, 0.0, 1.0, 1.0];

/// One chunk's cubes and the version of the chunk they were built from.
#[derive(Debug)]
struct Entry {
    version: u64,
    cubes: Vec<CubeInstance>,
}

/// A cache of the cubes of every chunk of a [`World`], one instance per
/// non-air block, each rebuilt only when its chunk's version changed.
///
/// Each frame the app calls [`update`](Self::update) with the world and then
/// [`scene_chunks`](Self::scene_chunks) for the renderer. Chunks are kept in
/// [`ChunkPos`] order, so what the renderer is given does not depend on
/// anything but the world (ADR 0004).
#[derive(Debug, Default)]
pub(super) struct ChunkCubes {
    entries: BTreeMap<ChunkPos, Entry>,
}

impl ChunkCubes {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Brings the cache up to `world`: rebuilds the chunks whose version
    /// differs from the one last seen (or that are new), and drops those the
    /// world no longer has. Returns how many chunks it rebuilt.
    ///
    /// A version is compared for equality, as the renderer does, so the cache
    /// is only right for one world at a time: a different world may reuse a
    /// version for other blocks.
    pub(super) fn update(&mut self, world: &World) -> usize {
        let mut rebuilt = 0;
        for (pos, chunk) in world.chunks() {
            match self.entries.get_mut(&pos) {
                Some(entry) if entry.version == chunk.version() => {}
                Some(entry) => {
                    fill(entry, world, pos, chunk);
                    rebuilt += 1;
                }
                None => {
                    let mut entry = Entry {
                        version: 0,
                        cubes: Vec::new(),
                    };
                    fill(&mut entry, world, pos, chunk);
                    self.entries.insert(pos, entry);
                    rebuilt += 1;
                }
            }
        }
        // Every chunk of the world is cached now: what else is kept is gone
        // from the world. One lookup per entry, a frame; M7 (unloading) may
        // want a cheaper way once there are many chunks.
        self.entries.retain(|pos, _| world.chunk(*pos).is_some());
        rebuilt
    }

    /// The cached chunks as the renderer takes them, in [`ChunkPos`] order.
    ///
    /// One small allocation per call: the slice borrows the cubes, so it cannot
    /// outlive the frame to be reused.
    pub(super) fn scene_chunks(&self) -> Vec<SceneChunk<'_>> {
        self.entries
            .iter()
            .map(|(pos, entry)| {
                let origin = pos.origin();
                SceneChunk {
                    origin: [origin.x, origin.y, origin.z],
                    size: CHUNK_SIZE.unsigned_abs(),
                    version: entry.version,
                    geometry: ChunkGeometry::Cubes(&entry.cubes),
                }
            })
            .collect()
    }
}

/// Replaces `entry`'s cubes with those of `chunk` (at `pos` in `world`) and
/// its version with the chunk's. The cubes' allocation is kept, so a chunk
/// that is edited again and again allocates once.
fn fill(entry: &mut Entry, world: &World, pos: ChunkPos, chunk: &Chunk) {
    entry.version = chunk.version();
    let registry = world.registry();
    entry.cubes.clear();
    entry.cubes.extend(
        chunk
            .blocks()
            .filter(|&(_, id)| id != BlockId::AIR)
            .map(|(local, id)| {
                let block = pos.block(local);
                let color = registry.properties(id).map_or(UNKNOWN_BLOCK_COLOR, |p| {
                    [p.color[0], p.color[1], p.color[2], 1.0]
                });
                CubeInstance {
                    // The block's middle: a block spans [x, x + 1). Exact as an
                    // `f32` up to 2^24 (see the plan's out-of-scope line on
                    // rendering far from the origin; ADR 0010).
                    center: [
                        block.x as f32 + 0.5,
                        block.y as f32 + 0.5,
                        block.z as f32 + 0.5,
                    ],
                    size: 1.0,
                    color,
                }
            }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use hive_world::{BlockProperties, RegistryBuilder, WorldPos};

    fn world() -> (World, BlockId, BlockId) {
        let mut builder = RegistryBuilder::new();
        let red = builder
            .register(
                "test:red",
                BlockProperties {
                    color: [1.0, 0.25, 0.5],
                    opaque: true,
                },
            )
            .unwrap();
        let blue = builder
            .register(
                "test:blue",
                BlockProperties {
                    color: [0.0, 0.5, 1.0],
                    opaque: true,
                },
            )
            .unwrap();
        (World::new(builder.build()), red, blue)
    }

    fn at(x: i32, y: i32, z: i32) -> WorldPos {
        WorldPos::new(x, y, z)
    }

    /// The cubes of a chunk the cache handed out.
    fn cubes<'a>(chunk: &SceneChunk<'a>) -> &'a [CubeInstance] {
        match chunk.geometry {
            ChunkGeometry::Cubes(cubes) => cubes,
            ChunkGeometry::Mesh(_) => panic!("this cache makes cubes"),
        }
    }

    #[test]
    fn a_chunk_becomes_one_instance_per_non_air_block_centred_in_its_block() {
        let (mut world, red, blue) = world();
        world
            .set_blocks(&[
                (at(0, 0, 0), red),
                (at(3, 4, 5), blue),
                (at(31, 31, 31), red),
            ])
            .unwrap();
        let mut cache = ChunkCubes::new();
        assert_eq!(cache.update(&world), 1);

        let chunks = cache.scene_chunks();
        assert_eq!(chunks.len(), 1);
        assert_eq!((chunks[0].origin, chunks[0].size), ([0, 0, 0], 32));
        assert_eq!(
            chunks[0].version,
            world
                .chunk(ChunkPos::new(0, 0, 0).unwrap())
                .unwrap()
                .version()
        );
        // Storage order: x fastest, then z, then y.
        assert_eq!(
            cubes(&chunks[0]),
            [
                CubeInstance {
                    center: [0.5, 0.5, 0.5],
                    size: 1.0,
                    color: [1.0, 0.25, 0.5, 1.0],
                },
                CubeInstance {
                    center: [3.5, 4.5, 5.5],
                    size: 1.0,
                    color: [0.0, 0.5, 1.0, 1.0],
                },
                CubeInstance {
                    center: [31.5, 31.5, 31.5],
                    size: 1.0,
                    color: [1.0, 0.25, 0.5, 1.0],
                },
            ]
        );
    }

    #[test]
    fn a_chunk_away_from_the_origin_has_its_blocks_in_world_coordinates() {
        let (mut world, red, _) = world();
        // Negative coordinates: chunk (-1, 0, 1), local (31, 0, 0).
        world.set_block(at(-1, 0, 32), red).unwrap();
        let mut cache = ChunkCubes::new();
        cache.update(&world);
        let chunks = cache.scene_chunks();
        assert_eq!(chunks[0].origin, [-32, 0, 32]);
        assert_eq!(cubes(&chunks[0]).len(), 1);
        assert_eq!(
            cubes(&chunks[0])[0].center.map(f32::to_bits),
            [-0.5, 0.5, 32.5].map(f32::to_bits)
        );
    }

    #[test]
    fn an_unchanged_version_rebuilds_nothing() {
        let (mut world, red, _) = world();
        world.set_block(at(1, 2, 3), red).unwrap();
        let mut cache = ChunkCubes::new();
        assert_eq!(cache.update(&world), 1);
        let before = cubes(&cache.scene_chunks()[0]).as_ptr();
        assert_eq!(cache.update(&world), 0);
        assert_eq!(cache.update(&world), 0);
        let chunks = cache.scene_chunks();
        // The same cubes, in the same place.
        assert_eq!(cubes(&chunks[0]).as_ptr(), before);
        assert_eq!(cubes(&chunks[0]).len(), 1);
    }

    #[test]
    fn a_changed_version_rebuilds_only_the_chunk_that_changed() {
        let (mut world, red, blue) = world();
        world
            .set_blocks(&[(at(1, 2, 3), red), (at(40, 0, 0), red)])
            .unwrap();
        let mut cache = ChunkCubes::new();
        assert_eq!(cache.update(&world), 2);
        let version_of_far = cache.scene_chunks()[1].version;

        world.set_block(at(1, 2, 4), blue).unwrap();
        assert_eq!(cache.update(&world), 1);
        let chunks = cache.scene_chunks();
        assert_eq!(cubes(&chunks[0]).len(), 2);
        assert_eq!(cubes(&chunks[1]).len(), 1);
        assert_eq!(chunks[1].version, version_of_far);
        assert_eq!(
            chunks[0].version,
            world
                .chunk(ChunkPos::new(0, 0, 0).unwrap())
                .unwrap()
                .version()
        );

        // A block turned to air leaves no instance.
        world.set_block(at(1, 2, 3), BlockId::AIR).unwrap();
        assert_eq!(cache.update(&world), 1);
        assert_eq!(cubes(&cache.scene_chunks()[0]).len(), 1);
    }

    #[test]
    fn a_write_that_changes_nothing_rebuilds_nothing() {
        let (mut world, red, _) = world();
        world.set_block(at(1, 2, 3), red).unwrap();
        let mut cache = ChunkCubes::new();
        cache.update(&world);
        // The world does not stamp a chunk that did not change (ADR 0013).
        world.set_block(at(1, 2, 3), red).unwrap();
        assert_eq!(cache.update(&world), 0);
    }

    #[test]
    fn a_chunk_the_world_does_not_have_is_dropped() {
        let (mut world, red, _) = world();
        world
            .set_blocks(&[(at(0, 0, 0), red), (at(64, 0, 0), red)])
            .unwrap();
        let mut cache = ChunkCubes::new();
        assert_eq!(cache.update(&world), 2);
        assert_eq!(cache.scene_chunks().len(), 2);

        // A world cannot drop chunks before M7: another one stands for it.
        let (mut other, red, _) = self::world();
        other.set_block(at(0, 0, 0), red).unwrap();
        cache.update(&other);
        let chunks = cache.scene_chunks();
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].origin, [0, 0, 0]);
    }

    #[test]
    fn chunks_come_in_chunk_position_order() {
        let (mut world, red, _) = world();
        world
            .set_blocks(&[(at(0, 0, 64), red), (at(-1, 0, 0), red), (at(0, 0, 0), red)])
            .unwrap();
        let mut cache = ChunkCubes::new();
        cache.update(&world);
        let origins: Vec<[i32; 3]> = cache.scene_chunks().iter().map(|c| c.origin).collect();
        assert_eq!(origins, [[-32, 0, 0], [0, 0, 0], [0, 0, 64]]);
    }

    #[test]
    fn an_empty_world_has_no_chunks() {
        let (world, _, _) = world();
        let mut cache = ChunkCubes::new();
        assert_eq!(cache.update(&world), 0);
        assert!(cache.scene_chunks().is_empty());
    }
}
