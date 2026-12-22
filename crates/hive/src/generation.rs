//! Terrain generated into the world, a few chunks a tick (ADR 0018): the
//! request a game makes with [`World::generate`](crate::World::generate), and
//! what is left of it to do.
//!
//! Nothing here reads a clock: a tick does the same work on every machine, so
//! the world after a given tick is the same everywhere (ADR 0004).

use std::fmt;

use hive_world::{BlockId, BlockRegistry, ChunkBlocks, ChunkPos};
use hive_worldgen::{Generator, WorldGenDef};

/// The chunks a tick generates (ADR 0018).
const CHUNKS_PER_TICK: usize = 64;

/// The most chunks an area can have: 1 GiB of blocks, at 64 KiB a chunk. It
/// bounds the list of positions a request makes.
const MAX_AREA_CHUNKS: u128 = 16_384;

/// A box of chunks, for [`World::generate`](crate::World::generate).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkArea {
    /// The lowest coordinate on each axis.
    min: ChunkPos,
    /// The highest coordinate on each axis, itself inside the box.
    max: ChunkPos,
}

impl ChunkArea {
    /// The box with `a` and `b` as opposite corners, both inside it. They can
    /// be given in any order, on each axis on its own.
    // No `# Panics`: the `expect` cannot fail.
    #[allow(clippy::missing_panics_doc)]
    pub fn new(a: ChunkPos, b: ChunkPos) -> Self {
        // Each coordinate is one of a valid position's, so it is valid too.
        let corner = |pick: fn(i32, i32) -> i32| {
            ChunkPos::new(pick(a.x(), b.x()), pick(a.y(), b.y()), pick(a.z(), b.z()))
                .expect("coordinates of valid positions")
        };
        Self {
            min: corner(i32::min),
            max: corner(i32::max),
        }
    }

    /// How many chunks the box has. In `u128`: the largest box has 2^81.
    fn chunk_count(self) -> u128 {
        let side = |min: i32, max: i32| u128::from(max.abs_diff(min)) + 1;
        side(self.min.x(), self.max.x())
            * side(self.min.y(), self.max.y())
            * side(self.min.z(), self.max.z())
    }

    /// Every chunk of the box in the order it is generated: by the squared
    /// horizontal distance of its column from the box's centre, then by x, z
    /// and y. A column is therefore done from the bottom up, all of it before
    /// the next.
    ///
    /// The box must be no larger than [`MAX_AREA_CHUNKS`].
    fn ordered_positions(self) -> Vec<ChunkPos> {
        // Twice the distance, so that a centre between two chunks is still an
        // integer. In `i64`, far from overflowing: a side is at most 16 384.
        let from_centre = |c: i32, min: i32, max: i32| 2 * i64::from(c) - i64::from(min + max);
        let mut positions = Vec::new();
        for x in self.min.x()..=self.max.x() {
            for z in self.min.z()..=self.max.z() {
                for y in self.min.y()..=self.max.y() {
                    positions.push(ChunkPos::new(x, y, z).expect("inside valid corners"));
                }
            }
        }
        // No two chunks have the same key, so an unstable sort gives one order.
        positions.sort_unstable_by_key(|p| {
            let dx = from_centre(p.x(), self.min.x(), self.max.x());
            let dz = from_centre(p.z(), self.min.z(), self.max.z());
            (dx * dx + dz * dz, p.x(), p.z(), p.y())
        });
        positions
    }
}

/// Why [`World::generate`](crate::World::generate) refused a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenerateError {
    /// A block of the definition is not one this game declared.
    UnknownBlock(BlockId),
    /// The area has more than 16 384 chunks.
    AreaTooLarge,
}

impl fmt::Display for GenerateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownBlock(id) => {
                write!(f, "block id {} is not one the game declared", id.index())
            }
            Self::AreaTooLarge => write!(
                f,
                "the area has more than {MAX_AREA_CHUNKS} chunks to generate"
            ),
        }
    }
}

impl std::error::Error for GenerateError {}

/// The request in force: what was asked and what is left to generate.
struct Request {
    /// Clamped, so that a repeated request compares equal.
    def: WorldGenDef,
    area: ChunkArea,
    generator: Generator,
    /// The chunks still to generate, in order.
    pending: std::vec::IntoIter<ChunkPos>,
}

/// What a world has been asked to generate, and its progress.
pub(crate) struct Generation {
    request: Option<Request>,
    /// Where each chunk is made before the world takes it, reused.
    blocks: ChunkBlocks,
    /// The chunks generated since the world was made, changed or not.
    total: u64,
}

impl Generation {
    pub(crate) fn new() -> Self {
        Self {
            request: None,
            blocks: ChunkBlocks::new(),
            total: 0,
        }
    }

    /// Makes `def` over `area` the request, unless it already is. `registry`
    /// is that of the world the chunks go into.
    ///
    /// # Errors
    ///
    /// See [`GenerateError`]; the request in force stays.
    pub(crate) fn request(
        &mut self,
        def: &WorldGenDef,
        area: ChunkArea,
        registry: &BlockRegistry,
    ) -> Result<(), GenerateError> {
        let def = def.clamped();
        let terrain = def.terrain;
        if let Some(id) = [terrain.surface, terrain.soil, terrain.rock]
            .into_iter()
            .find(|id| id.index() >= registry.len())
        {
            return Err(GenerateError::UnknownBlock(id));
        }
        if area.chunk_count() > MAX_AREA_CHUNKS {
            return Err(GenerateError::AreaTooLarge);
        }
        let repeated = self
            .request
            .as_ref()
            .is_some_and(|r| r.def == def && r.area == area);
        if !repeated {
            self.request = Some(Request {
                def,
                area,
                generator: Generator::new(&def),
                pending: area.ordered_positions().into_iter(),
            });
        }
        Ok(())
    }

    /// Generates the next chunks of the request into `world`, at most
    /// [`CHUNKS_PER_TICK`].
    pub(crate) fn step(&mut self, world: &mut hive_world::World) {
        let Some(request) = &mut self.request else {
            return;
        };
        for pos in request.pending.by_ref().take(CHUNKS_PER_TICK) {
            request.generator.generate(pos, &mut self.blocks);
            world
                .replace_chunk(pos, &self.blocks)
                .expect("the request's blocks were checked against this registry");
            self.total += 1;
        }
    }

    /// The chunks generated since the world was made.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn total(&self) -> u64 {
        self.total
    }
}

impl fmt::Debug for Generation {
    // Not the blocks (64 KiB) nor the generator, whose stages are opaque.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let request = self.request.as_ref();
        f.debug_struct("Generation")
            .field("area", &request.map(|r| r.area))
            .field("pending", &request.map(|r| r.pending.len()))
            .field("total", &self.total)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use hive_world::{BlockProperties, RegistryBuilder, WorldPos};
    use hive_worldgen::TerrainDef;

    use super::*;
    use crate::{
        Frame, Game, PresentInput, Setup, SetupError, Simulation, TickInput, TickRate, World,
    };

    fn pos(x: i32, y: i32, z: i32) -> ChunkPos {
        ChunkPos::new(x, y, z).expect("in range")
    }

    /// A world with three blocks, and their ids.
    fn world() -> (World, [BlockId; 3]) {
        let mut builder = RegistryBuilder::new();
        let ids = ["test:grass", "test:dirt", "test:stone"].map(|name| {
            let properties = BlockProperties {
                color: [0.5; 3],
                opaque: true,
                textures: None,
            };
            builder.register(name, properties).expect("a new name")
        });
        (World::new(builder.build()), ids)
    }

    /// Flat terrain far above the areas of these tests, so that every chunk
    /// generated is full of rock and so shows in the world.
    fn solid([surface, soil, rock]: [BlockId; 3]) -> WorldGenDef {
        WorldGenDef {
            seed: 1,
            terrain: TerrainDef {
                base_height: 1000.0,
                amplitude: 0.0,
                wavelength: 64.0,
                octaves: 1,
                roughness: 0.5,
                soil_depth: 3,
                surface,
                soil,
                rock,
            },
        }
    }

    /// 1024 chunks, 16 ticks' work, centred between chunks as the sandbox's.
    fn large() -> ChunkArea {
        ChunkArea::new(pos(-8, 0, -8), pos(7, 3, 7))
    }

    /// Every chunk of a world with its version.
    fn versions(world: &World) -> Vec<(ChunkPos, u64)> {
        world
            .inner()
            .chunks()
            .map(|(pos, chunk)| (pos, chunk.version()))
            .collect()
    }

    #[test]
    fn an_area_takes_its_corners_in_any_order() {
        let area = ChunkArea::new(pos(-1, 0, 2), pos(3, 4, 5));
        assert_eq!(area, ChunkArea::new(pos(3, 4, 5), pos(-1, 0, 2)));
        assert_eq!(area, ChunkArea::new(pos(3, 0, 5), pos(-1, 4, 2)));
        assert_eq!(area.chunk_count(), 5 * 5 * 4);
        assert_eq!(area.ordered_positions().len(), 100);
    }

    #[test]
    fn columns_come_by_distance_from_the_centre_then_x_and_z() {
        // Centre at x = 1, z = 0.5: between two columns in z.
        let area = ChunkArea::new(pos(0, 0, 0), pos(2, 1, 1));
        let columns = [(1, 0), (1, 1), (0, 0), (0, 1), (2, 0), (2, 1)];
        let expected: Vec<_> = columns
            .iter()
            .flat_map(|&(x, z)| [pos(x, 0, z), pos(x, 1, z)])
            .collect();
        assert_eq!(area.ordered_positions(), expected);
    }

    #[test]
    fn a_tick_generates_64_chunks_whole_columns_from_the_centre() {
        let (mut world, ids) = world();
        world.generate(&solid(ids), large()).unwrap();
        assert_eq!(world.inner().chunks().count(), 0, "a request only records");

        world.generate_step();
        assert_eq!(world.chunks_generated(), 64);
        assert_eq!(world.inner().chunks().count(), 64);
        let first = &large().ordered_positions()[..64];
        assert!(first.iter().all(|&p| world.inner().chunk(p).is_some()));
        // 16 columns of 4 chunks, the middle ones.
        assert!(first.chunks(4).all(|column| {
            column.iter().map(|p| p.y()).eq(0..4)
                && column.iter().all(|p| p.x() == column[0].x())
                && column.iter().all(|p| p.z() == column[0].z())
        }));
        assert!(first.iter().all(|p| (-3..=2).contains(&p.x())));
        assert!(first.iter().all(|p| (-3..=2).contains(&p.z())));

        for tick in 2..=16 {
            world.generate_step();
            assert_eq!(world.inner().chunks().count(), 64 * tick);
        }
        world.generate_step();
        assert_eq!(world.chunks_generated(), 1024);
    }

    #[test]
    fn repeating_the_request_changes_nothing() {
        let (mut world, ids) = world();
        let area = ChunkArea::new(pos(0, 0, 0), pos(5, 3, 5));
        // 144 chunks: two ticks and a part.
        let mut def = solid(ids);
        // A NaN is clamped to the minimum, so it compares equal to itself.
        def.terrain.amplitude = f32::NAN;
        for total in [64, 128, 144, 144] {
            world.generate(&def, area).unwrap();
            world.generate_step();
            assert_eq!(world.chunks_generated(), total);
        }

        // Done, and still the request: an edit stays.
        let edited = WorldPos::new(1, 1, 1);
        world.set_block(edited, BlockId::AIR).unwrap();
        world.generate(&def, area).unwrap();
        world.generate_step();
        assert_eq!(world.block(edited), BlockId::AIR);
        assert_eq!(world.chunks_generated(), 144);
    }

    #[test]
    fn a_different_request_starts_again_from_the_centre() {
        let (mut world, ids) = world();
        let [_, dirt, stone] = ids;
        world.generate(&solid(ids), large()).unwrap();
        world.generate_step();
        world.generate_step();
        let first = large().ordered_positions();

        let mut other = solid(ids);
        other.terrain.rock = dirt;
        world.generate(&other, large()).unwrap();
        world.generate_step();
        assert!(first[..64].iter().all(|p| world.block(p.origin()) == dirt));
        assert!(
            first[64..128]
                .iter()
                .all(|p| world.block(p.origin()) == stone),
            "the old terrain stays until its turn"
        );
        assert!(world.inner().chunk(first[128]).is_none());

        // Another area is another request too.
        let elsewhere = ChunkArea::new(pos(20, 0, 20), pos(20, 0, 20));
        world.generate(&other, elsewhere).unwrap();
        world.generate_step();
        assert_eq!(world.block(pos(20, 0, 20).origin()), dirt);
        assert_eq!(world.chunks_generated(), 64 * 3 + 1);
    }

    #[test]
    fn a_refused_request_leaves_the_one_in_force() {
        let (mut world, ids) = world();
        world.generate(&solid(ids), large()).unwrap();
        world.generate_step();

        // A fourth block of a larger registry names nothing here.
        let mut other = RegistryBuilder::new();
        let foreign = ["a:a", "a:b", "a:c", "a:d"].map(|name| {
            let properties = BlockProperties {
                color: [0.0; 3],
                opaque: true,
                textures: None,
            };
            other.register(name, properties).expect("a new name")
        })[3];
        for field in 0..3 {
            let mut blocks = ids;
            blocks[field] = foreign;
            assert_eq!(
                world.generate(&solid(blocks), large()),
                Err(GenerateError::UnknownBlock(foreign))
            );
        }

        // 16 384 chunks are allowed, one more row is not.
        let most = ChunkArea::new(pos(0, 0, 0), pos(63, 3, 63));
        let too_many = ChunkArea::new(pos(0, 0, 0), pos(64, 3, 63));
        let (min, max) = (ChunkPos::MIN, ChunkPos::MAX);
        let everything = ChunkArea::new(pos(min, min, min), pos(max, max, max));
        for area in [too_many, everything] {
            assert_eq!(
                world.generate(&solid(ids), area),
                Err(GenerateError::AreaTooLarge)
            );
        }

        world.generate_step();
        assert_eq!(world.inner().chunks().count(), 128);
        assert_eq!(world.generate(&solid(ids), most), Ok(()));
    }

    #[test]
    fn a_chunk_outside_the_area_is_untouched() {
        let (mut world, ids) = world();
        let [grass, ..] = ids;
        // In chunk (8, 0, 0), one past the area's side.
        let outside = WorldPos::new(8 * 32, 5, 0);
        world.set_block(outside, grass).unwrap();
        let version = world.inner().chunk(outside.chunk()).unwrap().version();

        world.generate(&solid(ids), large()).unwrap();
        for _ in 0..16 {
            world.generate_step();
        }
        assert_eq!(world.block(outside), grass);
        assert_eq!(world.block(WorldPos::new(8 * 32, 6, 0)), BlockId::AIR);
        let chunk = world.inner().chunk(outside.chunk()).unwrap();
        assert_eq!(chunk.version(), version);
        assert_eq!(world.inner().chunks().count(), 1024 + 1);
    }

    /// Asks for hills, and for others from the third tick on.
    #[derive(Debug)]
    struct Hills {
        blocks: [BlockId; 3],
    }

    fn hills() -> Hills {
        Hills {
            blocks: [BlockId::AIR; 3],
        }
    }

    impl Game for Hills {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            for (id, name) in self
                .blocks
                .iter_mut()
                .zip(["test:grass", "test:dirt", "test:stone"])
            {
                *id = setup.block(&crate::BlockDef::new(name))?;
            }
            Ok(())
        }

        fn tick(&mut self, input: &TickInput, world: &mut World) {
            let mut def = solid(self.blocks);
            def.seed = u64::from(input.tick.0 >= 2);
            def.terrain.base_height = 40.0;
            def.terrain.amplitude = 30.0;
            def.terrain.octaves = 3;
            let area = ChunkArea::new(pos(-4, 0, -4), pos(3, 2, 3));
            world.generate(&def, area).expect("valid");
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn two_simulations_hold_equal_worlds_after_every_tick() {
        let mut a = Simulation::new(hills(), TickRate::DEFAULT).unwrap();
        let mut b = Simulation::new(hills(), TickRate::DEFAULT).unwrap();
        for step in 0..7 {
            let input = TickInput {
                tick: a.tick(),
                ..TickInput::default()
            };
            a.step(&input);
            b.step(&input);
            if step == 0 {
                // The first tick made the request and `step` generated after
                // it: before the game's tick there was nothing to generate.
                assert_eq!(a.world().chunks_generated(), 64);
            }
            assert_eq!(versions(a.world()), versions(b.world()));
            for (pos, chunk) in a.world().inner().chunks() {
                let other = b.world().inner().chunk(pos).expect("same positions");
                assert!(chunk.blocks().eq(other.blocks()), "{pos:?}");
            }
        }
        // Two ticks of the first request, then the change of tick 2 started
        // again, with 192 chunks to do.
        assert_eq!(a.world().chunks_generated(), 64 * 2 + 192);
    }
}
